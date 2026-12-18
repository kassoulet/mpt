//! Validation for the published HTML parity report.
//!
//! The report is uploaded to GitHub Pages as a static folder. This check
//! rejects an oversized folder and any missing or malformed Ogg Opus file
//! before that upload can happen.

use std::{
    collections::BTreeSet,
    fmt, fs,
    io::{self, BufReader, Read, Seek, SeekFrom},
    path::{Component, Path, PathBuf},
};

use opus_pure::{OggOpusReader, OggPacket};

/// GitHub Pages limits a published site to 1 GB.
pub const GITHUB_PAGES_SITE_LIMIT_BYTES: u64 = 1024 * 1024 * 1024;

const OPUS_SAMPLE_RATE: u32 = 48_000;
const OPUS_CHANNELS: u8 = 2;

/// Summary of a report that passed validation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportCheck {
    pub total_bytes: u64,
    pub limit_bytes: u64,
    pub audio_files: usize,
    pub audio_bytes: u64,
}

impl ReportCheck {
    pub fn summary(&self) -> String {
        format!(
            "{:.1} MiB / {:.1} MiB limit, {} audio files ({:.1} MiB) valid",
            self.total_bytes as f64 / 1_048_576.0,
            self.limit_bytes as f64 / 1_048_576.0,
            self.audio_files,
            self.audio_bytes as f64 / 1_048_576.0
        )
    }
}

/// All problems found in a report folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportCheckError {
    pub issues: Vec<String>,
}

impl fmt::Display for ReportCheckError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, issue) in self.issues.iter().enumerate() {
            if index != 0 {
                writeln!(f)?;
            }
            write!(f, "{issue}")?;
        }
        Ok(())
    }
}

impl std::error::Error for ReportCheckError {}

/// Validate the report at `path`, which may be the HTML file or its folder.
pub fn check_report(path: &Path) -> Result<ReportCheck, ReportCheckError> {
    check_report_with_limit(path, GITHUB_PAGES_SITE_LIMIT_BYTES)
}

/// Validate a report with an explicit size limit, in bytes.
pub fn check_report_with_limit(
    path: &Path,
    limit_bytes: u64,
) -> Result<ReportCheck, ReportCheckError> {
    let (report_dir, html_path) = report_paths(path);
    let html = match fs::read_to_string(&html_path) {
        Ok(html) => html,
        Err(err) => {
            return Err(ReportCheckError {
                issues: vec![format!("cannot read report {}: {err}", html_path.display())],
            });
        }
    };
    let mut issues = Vec::new();

    let all_files = match collect_files(report_dir) {
        Ok(files) => files,
        Err(err) => {
            return Err(ReportCheckError {
                issues: vec![format!(
                    "cannot scan report folder {}: {err}",
                    report_dir.display()
                )],
            });
        }
    };
    let mut total_bytes = 0u64;
    for file in &all_files {
        match fs::metadata(file) {
            Ok(metadata) => total_bytes += metadata.len(),
            Err(err) => issues.push(format!("cannot read size of {}: {err}", file.display())),
        }
    }
    if total_bytes > limit_bytes {
        issues.push(format!(
            "report size {total_bytes} bytes exceeds the GitHub Pages limit of {limit_bytes} bytes"
        ));
    }

    let references = audio_references(&html);
    let mut checked_audio: BTreeSet<PathBuf> = BTreeSet::new();
    let mut audio_files = 0usize;
    let mut audio_bytes = 0u64;

    for reference in &references {
        let relative = match safe_relative_path(reference) {
            Ok(path) => path,
            Err(reason) => {
                issues.push(format!("invalid audio reference {reference}: {reason}"));
                continue;
            }
        };
        let audio_path = report_dir.join(relative);
        if !audio_path.is_file() {
            issues.push(format!("missing audio file {reference}"));
            continue;
        }
        if checked_audio.insert(audio_path.clone()) {
            match validate_audio(&audio_path) {
                Ok(bytes) => {
                    audio_files += 1;
                    audio_bytes += bytes;
                }
                Err(reason) => issues.push(format!("invalid audio file {reference}: {reason}")),
            }
        }
    }

    // Also validate cached Opus files that the page does not link.
    let audio_root = report_dir.join("audio");
    for file in &all_files {
        if !file.starts_with(&audio_root)
            || file.extension().and_then(|e| e.to_str()) != Some("opus")
        {
            continue;
        }
        if !checked_audio.insert(file.clone()) {
            continue;
        }
        match validate_audio(file) {
            Ok(bytes) => {
                audio_files += 1;
                audio_bytes += bytes;
            }
            Err(reason) => {
                let shown = file.strip_prefix(report_dir).unwrap_or(file);
                issues.push(format!("invalid audio file {}: {reason}", shown.display()));
            }
        }
    }

    if issues.is_empty() {
        Ok(ReportCheck {
            total_bytes,
            limit_bytes,
            audio_files,
            audio_bytes,
        })
    } else {
        Err(ReportCheckError { issues })
    }
}

fn report_paths(path: &Path) -> (&Path, PathBuf) {
    if path.is_dir() {
        (path, path.join("index.html"))
    } else {
        let dir = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        (dir, path.to_path_buf())
    }
}

fn collect_files(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(current) = pending.pop() {
        for entry in fs::read_dir(&current)? {
            let entry = entry?;
            let file_type = entry.file_type()?;
            if file_type.is_dir() {
                pending.push(entry.path());
            } else if file_type.is_file() {
                files.push(entry.path());
            }
        }
    }
    files.sort();
    Ok(files)
}

/// Collect local audio references from `<source src="...">` and download links.
fn audio_references(html: &str) -> Vec<String> {
    let mut references = BTreeSet::new();
    for attribute in ["src", "href"] {
        let needle = format!("{attribute}=");
        let mut rest = html;
        while let Some(index) = rest.find(&needle) {
            let after = &rest[index + needle.len()..];
            let boundary_ok = rest[..index]
                .chars()
                .next_back()
                .is_none_or(|c| c.is_ascii_whitespace() || c == '<');
            let Some(quote) = after.chars().next() else {
                break;
            };
            if !boundary_ok || (quote != '"' && quote != '\'') {
                rest = after;
                continue;
            }
            let value_start = quote.len_utf8();
            let Some(end) = after[value_start..].find(quote) else {
                break;
            };
            let value = &after[value_start..value_start + end];
            let external = value.contains("://") || value.starts_with("//");
            if !external && (value.starts_with("audio/") || value.ends_with(".opus")) {
                references.insert(value.to_owned());
            }
            rest = &after[value_start + end + quote.len_utf8()..];
        }
    }
    references.into_iter().collect()
}

fn safe_relative_path(reference: &str) -> Result<PathBuf, &'static str> {
    if reference.is_empty() {
        return Err("empty path");
    }
    if reference.contains("://") || reference.starts_with('/') || reference.starts_with('\\') {
        return Err("path must stay inside the report folder");
    }
    let mut clean = PathBuf::new();
    for component in Path::new(reference).components() {
        match component {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            _ => return Err("path must stay inside the report folder"),
        }
    }
    if clean.as_os_str().is_empty() {
        return Err("empty path");
    }
    Ok(clean)
}

/// Check Ogg page framing, including the final end-of-stream page, then parse
/// the Opus identification headers and every audio packet.
fn validate_audio(path: &Path) -> Result<u64, String> {
    let mut file = fs::File::open(path).map_err(|err| format!("cannot open file: {err}"))?;
    let len = file
        .metadata()
        .map_err(|err| format!("cannot read file metadata: {err}"))?
        .len();
    if len == 0 {
        return Err(String::from("empty file"));
    }
    check_ogg_framing(&mut file, len)?;
    file.seek(SeekFrom::Start(0))
        .map_err(|err| format!("cannot rewind file: {err}"))?;

    let mut reader = OggOpusReader::new(BufReader::new(file))
        .map_err(|err| format!("not a valid Ogg Opus stream: {err}"))?;
    let head = reader.head();
    if head.channel_count != OPUS_CHANNELS {
        return Err(format!(
            "expected {OPUS_CHANNELS} channels, found {}",
            head.channel_count
        ));
    }
    if head.input_sample_rate != OPUS_SAMPLE_RATE {
        return Err(format!(
            "expected {OPUS_SAMPLE_RATE} Hz input, found {} Hz",
            head.input_sample_rate
        ));
    }

    let mut packet = OggPacket::default();
    let mut audio_packets = 0usize;
    loop {
        let has_packet = reader
            .read_packet_into(&mut packet)
            .map_err(|err| format!("invalid Ogg Opus packet: {err}"))?;
        if !has_packet {
            break;
        }
        let samples = opus_pure::packet::samples_48k(&packet.data)
            .map_err(|err| format!("invalid Opus packet: {err}"))?;
        if samples == 0 {
            return Err(String::from("Opus packet has zero length"));
        }
        audio_packets += 1;
    }
    if audio_packets == 0 {
        return Err(String::from("Opus stream has no audio packets"));
    }
    Ok(len)
}

fn check_ogg_framing(file: &mut fs::File, len: u64) -> Result<(), String> {
    let mut offset = 0u64;
    let mut first_page = true;
    let mut saw_eos = false;
    while offset < len {
        if len - offset < 27 {
            return Err(String::from("truncated Ogg page header"));
        }
        let mut header = [0u8; 27];
        file.read_exact(&mut header)
            .map_err(|err| format!("cannot read Ogg page header: {err}"))?;
        if &header[..4] != b"OggS" {
            return Err(String::from("missing Ogg capture pattern"));
        }
        if header[4] != 0 {
            return Err(format!("unsupported Ogg stream version {}", header[4]));
        }
        let flags = header[5];
        if flags & !0x07 != 0 {
            return Err(format!("unsupported Ogg page flags {flags:#x}"));
        }
        if first_page {
            if flags & 0x02 == 0 {
                return Err(String::from(
                    "first Ogg page has no beginning-of-stream flag",
                ));
            }
        } else if flags & 0x02 != 0 {
            return Err(String::from("unexpected beginning-of-stream page"));
        }
        if saw_eos {
            return Err(String::from("data appears after the end-of-stream page"));
        }
        let segment_count = header[26] as usize;
        if len - offset - 27 < segment_count as u64 {
            return Err(String::from("truncated Ogg segment table"));
        }
        let mut segments = [0u8; 255];
        file.read_exact(&mut segments[..segment_count])
            .map_err(|err| format!("cannot read Ogg segment table: {err}"))?;
        let payload: u64 = segments[..segment_count].iter().map(|&v| v as u64).sum();
        let page_size = 27u64 + segment_count as u64 + payload;
        if offset + page_size > len {
            return Err(String::from("truncated Ogg page payload"));
        }
        offset += page_size;
        file.seek(SeekFrom::Start(offset))
            .map_err(|err| format!("cannot seek in Ogg file: {err}"))?;
        first_page = false;
        if flags & 0x04 != 0 {
            saw_eos = true;
        }
    }
    if !saw_eos {
        return Err(String::from("last Ogg page has no end-of-stream flag"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use opus_pure::{Application, OggOpusWriter, OpusEncoder, OpusHead, MAX_PACKET_BYTES};
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT_DIR: AtomicUsize = AtomicUsize::new(0);

    struct TempReport {
        dir: PathBuf,
    }

    impl TempReport {
        fn new(name: &str) -> Self {
            let sequence = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "openmodplug-report-check-{}-{sequence}-{name}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(dir.join("audio")).unwrap();
            Self { dir }
        }

        fn html_path(&self) -> PathBuf {
            self.dir.join("index.html")
        }

        fn write_html(&self, audio: &[&str]) {
            let mut body = String::from("<!doctype html><html><body>");
            for reference in audio {
                body.push_str(&format!(
                    "<audio><source src=\"{reference}\" type=\"audio/ogg; codecs=opus\"></audio>\
                     <a href=\"{reference}\" download>download</a>"
                ));
            }
            body.push_str("</body></html>");
            fs::write(self.html_path(), body).unwrap();
        }
    }

    impl Drop for TempReport {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    fn valid_opus() -> Vec<u8> {
        let mut encoder = OpusEncoder::new(48_000, 2, Application::Audio).unwrap();
        let head = OpusHead::for_encoder(&encoder, 48_000);
        let mut writer = OggOpusWriter::new(Vec::new(), head).unwrap();
        let block = vec![0.0f32; 960 * 2];
        let mut packet = vec![0u8; MAX_PACKET_BYTES];
        let len = encoder.encode(&block, 960, &mut packet).unwrap();
        writer.write_packet(&packet[..len]).unwrap();
        writer.finish().unwrap()
    }

    #[test]
    fn valid_report_passes() {
        let report = TempReport::new("valid");
        let audio = report.dir.join("audio");
        fs::write(audio.join("song-it-ours.opus"), valid_opus()).unwrap();
        fs::write(audio.join("song-it-libopenmpt.opus"), valid_opus()).unwrap();
        report.write_html(&["audio/song-it-ours.opus", "audio/song-it-libopenmpt.opus"]);

        let checked = check_report(&report.html_path()).unwrap();
        assert_eq!(checked.audio_files, 2);
        assert_eq!(checked.audio_bytes, (valid_opus().len() * 2) as u64);
        assert_eq!(checked.limit_bytes, GITHUB_PAGES_SITE_LIMIT_BYTES);
        assert!(check_report(&report.dir).is_ok());
    }

    #[test]
    fn external_audio_link_is_ignored() {
        let report = TempReport::new("external");
        fs::write(report.dir.join("audio/song.opus"), valid_opus()).unwrap();
        fs::write(
            report.html_path(),
            r#"<!doctype html><a href="https://example.com/other.opus">other</a><audio src="audio/song.opus"></audio>"#,
        )
        .unwrap();

        let checked = check_report(&report.html_path()).unwrap();
        assert_eq!(checked.audio_files, 1);
    }

    #[test]
    fn missing_index_in_report_folder_is_rejected() {
        let report = TempReport::new("no-index");
        let error = check_report(&report.dir).unwrap_err();
        assert!(error.to_string().contains("index.html"));
    }

    #[test]
    fn missing_audio_file_is_rejected() {
        let report = TempReport::new("missing");
        report.write_html(&["audio/missing.opus"]);

        let error = check_report(&report.html_path()).unwrap_err();
        assert!(error.to_string().contains("missing audio file"));
        assert!(error.to_string().contains("audio/missing.opus"));
    }

    #[test]
    fn invalid_audio_file_is_rejected() {
        let report = TempReport::new("invalid");
        fs::write(report.dir.join("audio/bad.opus"), b"not an opus file").unwrap();
        report.write_html(&["audio/bad.opus"]);

        let error = check_report(&report.html_path()).unwrap_err();
        assert!(error.to_string().contains("invalid audio file"));
        assert!(error.to_string().contains("audio/bad.opus"));
    }

    #[test]
    fn truncated_audio_file_is_rejected() {
        let report = TempReport::new("truncated");
        let mut bytes = valid_opus();
        bytes.truncate(bytes.len() - 12);
        fs::write(report.dir.join("audio/truncated.opus"), bytes).unwrap();
        report.write_html(&["audio/truncated.opus"]);

        let error = check_report(&report.html_path()).unwrap_err();
        assert!(error.to_string().contains("invalid audio file"));
    }

    #[test]
    fn stray_invalid_audio_file_is_rejected() {
        let report = TempReport::new("stray");
        fs::write(report.dir.join("audio/stray.opus"), b"broken").unwrap();
        fs::write(report.dir.join("audio/valid.opus"), valid_opus()).unwrap();
        report.write_html(&["audio/valid.opus"]);

        let error = check_report(&report.html_path()).unwrap_err();
        assert!(error.to_string().contains("audio/stray.opus"));
    }

    #[test]
    fn oversized_report_is_rejected() {
        let report = TempReport::new("oversized");
        fs::write(report.dir.join("audio/song.opus"), valid_opus()).unwrap();
        report.write_html(&["audio/song.opus"]);

        let checked = check_report(&report.html_path()).unwrap();
        let error =
            check_report_with_limit(&report.html_path(), checked.total_bytes - 1).unwrap_err();
        assert!(error.to_string().contains("exceeds the GitHub Pages limit"));
        assert!(check_report_with_limit(&report.html_path(), checked.total_bytes).is_ok());
    }

    #[test]
    fn path_escaping_reference_is_rejected() {
        let report = TempReport::new("escape");
        report.write_html(&["audio/../../outside.opus"]);

        let error = check_report(&report.html_path()).unwrap_err();
        assert!(error
            .to_string()
            .contains("must stay inside the report folder"));
    }
}
