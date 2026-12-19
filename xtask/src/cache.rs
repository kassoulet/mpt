//! Per-song cache for parity report generation.
//!
//! A cache entry is keyed by the module bytes, module name, render settings,
//! libopenmpt version and a fingerprint of the workspace source files. A code
//! change or module change therefore misses the cache and renders again.

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        OnceLock,
    },
};

use crate::Report;

/// Result stored for one song.
#[derive(Debug, Clone)]
pub enum CacheEntry {
    Report(Report),
    Skipped(String),
}

/// Per-song result cache.
pub struct Cache {
    dir: PathBuf,
    context: String,
}

impl Cache {
    /// Creates the cache folder and prepares the shared invalidation context.
    pub fn open(dir: impl Into<PathBuf>, reference_version: &str, sinc: bool) -> io::Result<Self> {
        let dir = dir.into();
        fs::create_dir_all(&dir)?;
        let context = format!(
            "{}|{}|{}|{}",
            source_fingerprint(),
            reference_version,
            if sinc { "sinc8" } else { "linear" },
            if cfg!(debug_assertions) {
                "debug"
            } else {
                "release"
            }
        );
        Ok(Self { dir, context })
    }

    /// Computes the cache key for `path`, or `None` if the module cannot be read.
    pub fn key(&self, path: &Path) -> Option<String> {
        let bytes = fs::read(path).ok()?;
        let name = path.file_name()?.to_string_lossy();
        let mut hasher = Hasher::new();
        hasher.update(self.context.as_bytes());
        hasher.update(&[0]);
        hasher.update(name.as_bytes());
        hasher.update(&[0]);
        hasher.update(&bytes);
        Some(hasher.finish())
    }

    /// Loads an entry when it exists and belongs to `name`.
    pub fn load(&self, key: &str, name: &str) -> Option<CacheEntry> {
        let text = fs::read_to_string(self.entry_path(key)).ok()?;
        let (entry_name, entry) = decode(&text)?;
        (entry_name == name).then_some(entry)
    }

    /// Writes an entry atomically. Errors are returned so the caller can ignore
    /// cache failures without affecting the report.
    pub fn store(&self, key: &str, name: &str, entry: &CacheEntry) -> io::Result<()> {
        static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);
        let path = self.entry_path(key);
        let temp = self.dir.join(format!(
            "{key}.{}.{}.tmp",
            std::process::id(),
            NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
        ));
        fs::write(&temp, encode(name, entry))?;
        if fs::rename(&temp, &path).is_err() {
            // Windows cannot rename over an existing file.
            let _ = fs::remove_file(&path);
            if let Err(err) = fs::rename(&temp, &path) {
                let _ = fs::remove_file(&temp);
                return Err(err);
            }
        }
        Ok(())
    }

    fn entry_path(&self, key: &str) -> PathBuf {
        self.dir.join(format!("{key}.cache"))
    }
}

/// Cache folder under the Cargo target directory, which is not committed.
pub fn default_cache_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("CARGO_TARGET_DIR") {
        return PathBuf::from(dir).join("parity-cache");
    }
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/parity-cache")
}

/// Hash of the workspace source files that affect parity results.
fn source_fingerprint() -> &'static str {
    static FINGERPRINT: OnceLock<String> = OnceLock::new();
    FINGERPRINT.get_or_init(|| {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut files = Vec::new();
        for dir in [
            "openmodplug",
            "openmodplug-core",
            "openmodplug-dsp",
            "openmodplug-formats",
            "xtask",
        ] {
            collect_files(&root.join(dir), &mut files);
        }
        files.push(root.join("Cargo.toml"));
        files.push(root.join("Cargo.lock"));
        files.sort();
        let mut hasher = Hasher::new();
        for file in files {
            if let Ok(relative) = file.strip_prefix(&root) {
                hasher.update(relative.to_string_lossy().as_bytes());
                hasher.update(&[0]);
            }
            if let Ok(bytes) = fs::read(&file) {
                hasher.update(&bytes);
                hasher.update(&[0]);
            }
        }
        hasher.finish()
    })
}

fn collect_files(dir: &Path, files: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_files(&path, files);
        } else if path.is_file() {
            files.push(path);
        }
    }
}

fn encode(name: &str, entry: &CacheEntry) -> String {
    match entry {
        CacheEntry::Report(report) => format!(
            "v1|report|{}|{}|{}|{:08x}|{:08x}|{:08x}|{:08x}|{:08x}|{:08x}|{}|{}",
            encode_hex(name),
            report.frames_ours,
            report.frames_ref,
            report.envelope_corr.to_bits(),
            report.envelope_nrmse.to_bits(),
            report.gain_db.to_bits(),
            report.balance_delta.to_bits(),
            report.waveform_corr.to_bits(),
            report.waveform_nrmse.to_bits(),
            report.waveform_lag,
            u8::from(report.ours_finished),
        ),
        CacheEntry::Skipped(message) => {
            format!("v1|skip|{}|{}", encode_hex(name), encode_hex(message))
        }
    }
}

fn decode(text: &str) -> Option<(String, CacheEntry)> {
    let text = text.strip_suffix('\n').unwrap_or(text);
    let fields: Vec<&str> = text.split('|').collect();
    if fields.first() != Some(&"v1") {
        return None;
    }
    match fields.get(1) {
        Some(&"report") if fields.len() == 13 => {
            let name = decode_hex(fields[2])?;
            let report = Report {
                name: name.clone(),
                frames_ours: fields[3].parse().ok()?,
                frames_ref: fields[4].parse().ok()?,
                envelope_corr: decode_f32(fields[5])?,
                envelope_nrmse: decode_f32(fields[6])?,
                gain_db: decode_f32(fields[7])?,
                balance_delta: decode_f32(fields[8])?,
                waveform_corr: decode_f32(fields[9])?,
                waveform_nrmse: decode_f32(fields[10])?,
                waveform_lag: fields[11].parse().ok()?,
                ours_finished: match fields[12] {
                    "0" => false,
                    "1" => true,
                    _ => return None,
                },
            };
            Some((name, CacheEntry::Report(report)))
        }
        Some(&"skip") if fields.len() == 4 => {
            let name = decode_hex(fields[2])?;
            let message = decode_hex(fields[3])?;
            Some((name, CacheEntry::Skipped(message)))
        }
        _ => None,
    }
}

fn decode_f32(text: &str) -> Option<f32> {
    Some(f32::from_bits(u32::from_str_radix(text, 16).ok()?))
}

fn encode_hex(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 2);
    for byte in text.as_bytes() {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn decode_hex(text: &str) -> Option<String> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.as_chunks::<2>().0 {
        let high = hex_digit(pair[0])?;
        let low = hex_digit(pair[1])?;
        out.push((high << 4) | low);
    }
    String::from_utf8(out).ok()
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Stable 128-bit hash used only for cache keys.
struct Hasher {
    a: u64,
    b: u64,
}

impl Hasher {
    fn new() -> Self {
        Self {
            a: 0xcbf2_9ce4_8422_2325,
            b: 0x8422_2325_cbf2_9ce4,
        }
    }

    fn update(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.a ^= byte as u64;
            self.a = self.a.wrapping_mul(0x0000_0100_0000_01b3);
            self.b ^= (byte as u64).wrapping_add(0x9e37_79b9_7f4a_7c15);
            self.b = self.b.rotate_left(7).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }

    fn finish(&self) -> String {
        let mixed = self.b ^ self.a.rotate_left(17);
        format!("{:016x}{:016x}", self.a, mixed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report() -> Report {
        Report {
            name: String::from("song.it"),
            frames_ours: 48_000,
            frames_ref: 47_900,
            envelope_corr: 0.99,
            envelope_nrmse: 0.02,
            gain_db: -0.05,
            balance_delta: 0.001,
            waveform_corr: 0.98,
            waveform_nrmse: 0.01,
            waveform_lag: -2,
            ours_finished: true,
        }
    }

    #[test]
    fn cache_roundtrip_keeps_report_fields() {
        let entry = CacheEntry::Report(report());
        let (name, decoded) = decode(&encode("song.it", &entry)).unwrap();
        assert_eq!(name, "song.it");
        let CacheEntry::Report(decoded) = decoded else {
            panic!("expected report entry");
        };
        assert_eq!(decoded.name, "song.it");
        assert_eq!(decoded.frames_ours, 48_000);
        assert_eq!(decoded.frames_ref, 47_900);
        assert_eq!(decoded.envelope_corr.to_bits(), 0.99f32.to_bits());
        assert_eq!(decoded.envelope_nrmse.to_bits(), 0.02f32.to_bits());
        assert_eq!(decoded.gain_db.to_bits(), (-0.05f32).to_bits());
        assert_eq!(decoded.balance_delta.to_bits(), 0.001f32.to_bits());
        assert_eq!(decoded.waveform_corr.to_bits(), 0.98f32.to_bits());
        assert_eq!(decoded.waveform_nrmse.to_bits(), 0.01f32.to_bits());
        assert_eq!(decoded.waveform_lag, -2);
        assert!(decoded.ours_finished);
    }

    #[test]
    fn cache_roundtrip_keeps_skip_message() {
        let entry = CacheEntry::Skipped(String::from("parse: Unsupported"));
        let (name, decoded) = decode(&encode("bad.xm", &entry)).unwrap();
        assert_eq!(name, "bad.xm");
        let CacheEntry::Skipped(message) = decoded else {
            panic!("expected skip entry");
        };
        assert_eq!(message, "parse: Unsupported");
    }

    #[test]
    fn cache_key_changes_with_module_bytes() {
        let dir =
            std::env::temp_dir().join(format!("openmodplug-cache-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let first = dir.join("song.it");
        fs::write(&first, b"first").unwrap();
        let cache = Cache::open(dir.join("cache"), "0.6.9", false).unwrap();
        let first_key = cache.key(&first).unwrap();
        fs::write(&first, b"second").unwrap();
        let second_key = cache.key(&first).unwrap();
        assert_ne!(first_key, second_key);

        cache
            .store(
                &first_key,
                "song.it",
                &CacheEntry::Skipped(String::from("x")),
            )
            .unwrap();
        assert!(cache.load(&first_key, "song.it").is_some());
        assert!(cache.load(&first_key, "other.it").is_none());
        let _ = fs::remove_dir_all(&dir);
    }
}
