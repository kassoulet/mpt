//! Robustness test for untrusted input.
//!
//! Every module in the test corpus is truncated and corrupted in a few
//! deterministic ways, then parsed and briefly rendered. The test fails if
//! the parser or the player panics, or if one case has more than
//! `MAX_LIVE_BYTES` allocated at once. A counting global allocator measures
//! the peak. Past `REFUSE_LIVE_BYTES` it refuses to allocate, which aborts
//! the test after printing the file and mutation that caused it, so a
//! regression cannot exhaust the machine's memory.
//!
//! Set `OPENMODPLUG_ROBUST_CASES` for more mutations per file and
//! `OPENMODPLUG_ROBUST_SEED` to reproduce a run. No libopenmpt is needed.

use std::alloc::{GlobalAlloc, Layout, System};
use std::io::Write;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

const DEFAULT_CASES: usize = 4;
const DEFAULT_SEED: u64 = 0x524f_4255_5354_2121;
/// Peak live heap allowed for one case, including the input copy.
const MAX_LIVE_BYTES: usize = 512 << 20;
/// Total live heap at which allocations start to fail.
const REFUSE_LIVE_BYTES: usize = 2 << 30;
const RENDER_BLOCKS: usize = 4;

struct Counting;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
/// File index and mutation of the running case, for the abort message.
static CURRENT_FILE: AtomicUsize = AtomicUsize::new(usize::MAX);
static CURRENT_CASE: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if LIVE.load(Ordering::Relaxed).saturating_add(layout.size()) > REFUSE_LIVE_BYTES {
            report_refusal(layout.size());
            return std::ptr::null_mut();
        }
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            let live = LIVE.fetch_add(layout.size(), Ordering::Relaxed) + layout.size();
            PEAK.fetch_max(live, Ordering::Relaxed);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Names the failing case on stderr without allocating; the allocation
/// failure aborts the process right after.
fn report_refusal(size: usize) {
    let mut buf = [0u8; 160];
    let mut len = 0;
    let mut push = |bytes: &[u8]| {
        for &b in bytes {
            if len < buf.len() {
                buf[len] = b;
                len += 1;
            }
        }
    };
    let push_number = |push: &mut dyn FnMut(&[u8]), mut n: usize| {
        let mut digits = [0u8; 20];
        let mut i = digits.len();
        loop {
            i -= 1;
            digits[i] = b'0' + (n % 10) as u8;
            n /= 10;
            if n == 0 {
                break;
            }
        }
        push(&digits[i..]);
    };
    push(b"\nrobustness: heap limit exceeded by a ");
    push_number(&mut push, size >> 20);
    push(b" MiB allocation in file #");
    push_number(&mut push, CURRENT_FILE.load(Ordering::Relaxed));
    push(b", mutation ");
    push_number(&mut push, CURRENT_CASE.load(Ordering::Relaxed));
    push(b" (OPENMODPLUG_ROBUST_LIST=1 prints the file numbers)\n");
    let _ = std::io::stderr().write_all(&buf[..len]);
}

#[test]
fn corrupted_modules_neither_panic_nor_exhaust_memory() {
    let cases = env_number("OPENMODPLUG_ROBUST_CASES", DEFAULT_CASES as u64) as usize;
    let mut seed = env_number("OPENMODPLUG_ROBUST_SEED", DEFAULT_SEED) | 1;
    let files = corpus();
    assert!(!files.is_empty(), "test corpus not found");

    // Panics are collected below; keep the default hook from printing each.
    let default_hook = panic::take_hook();
    panic::set_hook(Box::new(|_| {}));

    let mut failures = Vec::new();
    let mut parsed = 0usize;
    if std::env::var_os("OPENMODPLUG_ROBUST_LIST").is_some() {
        for (index, path) in files.iter().enumerate() {
            let _ = writeln!(std::io::stderr(), "#{index} {}", path.display());
        }
    }
    for (index, path) in files.iter().enumerate() {
        CURRENT_FILE.store(index, Ordering::Relaxed);
        let original = std::fs::read(path).expect("read corpus module");
        for case in 0..cases {
            CURRENT_CASE.store(case, Ordering::Relaxed);
            let data = mutate(&original, case, &mut seed);
            let baseline = LIVE.load(Ordering::Relaxed);
            PEAK.store(baseline, Ordering::Relaxed);
            let outcome = panic::catch_unwind(AssertUnwindSafe(|| {
                let Ok(module) = openmodplug_formats::parse_module(&data) else {
                    return false;
                };
                let mut player =
                    openmodplug::Player::new(module, openmodplug::RenderConfig::default());
                let mut buffer = vec![0.0f32; 1024 * 2];
                for _ in 0..RENDER_BLOCKS {
                    player.render(&mut buffer);
                }
                true
            }));
            let peak = PEAK.load(Ordering::Relaxed).saturating_sub(baseline);
            let name = path.file_name().unwrap().to_string_lossy();
            match outcome {
                Ok(ok) => parsed += ok as usize,
                Err(err) => {
                    let msg = err
                        .downcast_ref::<String>()
                        .cloned()
                        .or_else(|| err.downcast_ref::<&str>().map(|s| s.to_string()))
                        .unwrap_or_default();
                    failures.push(format!("{name} case {case}: panic: {msg}"));
                }
            }
            if peak > MAX_LIVE_BYTES {
                failures.push(format!("{name} case {case}: peak heap {} MiB", peak >> 20));
            }
        }
    }
    panic::set_hook(default_hook);

    eprintln!(
        "robustness: {} files x {cases} cases, {parsed} parsed",
        files.len()
    );
    assert!(
        failures.is_empty(),
        "{} corrupted modules failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// Truncates the first case, then flips more header and body bytes in each
/// later case.
fn mutate(original: &[u8], case: usize, seed: &mut u64) -> Vec<u8> {
    let mut data = original.to_vec();
    if data.is_empty() {
        return data;
    }
    if case == 0 {
        let len = next(seed) as usize % data.len();
        data.truncate(len);
        return data;
    }
    for _ in 0..case * 2 {
        // Most structure lives near the start of a module.
        let window = if next(seed).is_multiple_of(4) {
            data.len()
        } else {
            data.len().min(4096)
        };
        let at = next(seed) as usize % window;
        data[at] = next(seed) as u8;
    }
    data
}

fn next(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

fn corpus() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    for dir in [
        "testdata/modules",
        "testdata/rejected",
        "tests/fixtures/reference",
        "tests/fixtures/openmpt-failing",
    ] {
        collect(&root.join(dir), &mut files);
    }
    files.retain(|p| {
        p.extension().is_some_and(|e| {
            let e = e.to_string_lossy().to_ascii_lowercase();
            matches!(e.as_str(), "mod" | "s3m" | "xm" | "it" | "mptm")
        })
    });
    files.sort();
    files
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect(&path, out);
        } else {
            out.push(path);
        }
    }
}

fn env_number(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|v| {
            let v = v.trim();
            match v.strip_prefix("0x") {
                Some(hex) => u64::from_str_radix(hex, 16).ok(),
                None => v.parse().ok(),
            }
        })
        .unwrap_or(default)
}
