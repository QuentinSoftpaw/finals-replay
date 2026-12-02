//! Minimal logger: stderr plus an optional rolling log file.

use std::io::Write;
use std::path::Path;

use parking_lot::Mutex;

struct Logger {
    file: Mutex<Option<std::fs::File>>,
}

static LOGGER: Logger = Logger { file: Mutex::new(None) };

impl log::Log for Logger {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() <= log::Level::Info
    }
    fn log(&self, r: &log::Record) {
        if !self.enabled(r.metadata()) {
            return;
        }
        let line = format!("{} [{}] {}\n", chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f"), r.level(), r.args());
        eprint!("{line}");
        if let Some(f) = self.file.lock().as_mut() {
            let _ = f.write_all(line.as_bytes());
        }
    }
    fn flush(&self) {
        if let Some(f) = self.file.lock().as_mut() {
            let _ = f.flush();
        }
    }
}

/// Initialise logging. If `file` is given, append there (truncated when > 5 MB).
pub fn init(file: Option<&Path>) {
    if let Some(p) = file {
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if std::fs::metadata(p).map(|m| m.len() > 5_000_000).unwrap_or(false) {
            let _ = std::fs::rename(p, p.with_extension("old.log"));
        }
        *LOGGER.file.lock() = std::fs::OpenOptions::new().create(true).append(true).open(p).ok();
    }
    let _ = log::set_logger(&LOGGER);
    log::set_max_level(log::LevelFilter::Info);
}
