//! The `hot-reload` feature's logger. GPUI reports its dx connection and each applied patch
//! through `log`, and the app has no logger otherwise, so this prints GPUI's info lines and
//! everyone's warnings to stdout, which `dx serve` shows as INFO (it marks stderr ERROR).

use log::{Level, LevelFilter, Log, Metadata, Record};

struct Stderr;

impl Log for Stderr {
    fn enabled(&self, metadata: &Metadata) -> bool {
        metadata.level() <= Level::Warn || (metadata.level() <= Level::Info && metadata.target().starts_with("gpui"))
    }

    fn log(&self, record: &Record) {
        if self.enabled(record.metadata()) {
            println!("[{} {}] {}", record.level(), record.target(), record.args());
        }
    }

    fn flush(&self) {}
}

pub fn init() {
    if log::set_logger(&Stderr).is_ok() {
        log::set_max_level(LevelFilter::Info);
    }
}
