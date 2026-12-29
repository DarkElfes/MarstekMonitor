//! The log: the last lines for the window, all of them in marstek-monitor.log.

use std::collections::VecDeque;
use std::fs::{self, OpenOptions};
use std::io::{self, Write as _};
use std::path::PathBuf;

use marstek_monitor::monitor::Level;

const MAX_LINES: usize = 300;
const MAX_FILE: u64 = 1024 * 1024;

pub struct Log {
    pub path: PathBuf,
    pub lines: VecDeque<(Level, String)>,
}

impl Log {
    pub fn new(path: PathBuf) -> Self {
        Self { path, lines: VecDeque::new() }
    }

    pub fn add(&mut self, level: Level, message: &str) {
        let name = format!("{level:?}").to_lowercase();
        let now = jiff::Timestamp::now();
        if self.lines.len() >= MAX_LINES {
            self.lines.pop_front();
        }
        let time = now.to_zoned_datetime(jiff::tz::TimeZone::system()).strftime("%H:%M:%S").to_string();
        self.lines.push_back((level, format!("{time} [{name}] {message}")));
        // a log that cannot be written is no reason to stop monitoring
        let _ = self.append(&format!("{now:.3} [{name}] {message}\n"));
    }

    fn append(&self, line: &str) -> io::Result<()> {
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        if fs::metadata(&self.path).is_ok_and(|m| m.len() > MAX_FILE) {
            fs::rename(&self.path, self.path.with_extension("log.1"))?;
        }
        OpenOptions::new().create(true).append(true).open(&self.path)?.write_all(line.as_bytes())
    }
}
