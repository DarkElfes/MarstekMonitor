//! The settings file, %APPDATA%\marstek-monitor\settings.json. Its format is the one of the Electron version (0.1),
//! so an existing setup keeps working.

use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{fs, io};

use serde_json::{Value, json};

use crate::protocol::{DEFAULT_PORT, LocalPort};

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub host: Option<Ipv4Addr>,
    pub port: u16,
    pub poll_sec: u32,
    pub timeout_sec: f64,
    pub reserve_soc: u32,
    pub local_port: LocalPort,
    pub demo: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            host: None,
            port: DEFAULT_PORT,
            poll_sec: 15,
            timeout_sec: 4.,
            reserve_soc: 10,
            local_port: LocalPort::Auto,
            demo: false,
        }
    }
}

// What the user types or the file holds: out-of-range numbers are clamped, nonsense becomes the default.

fn clamp(text: &str, min: u32, max: u32, default: u32) -> u32 {
    text.trim()
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite())
        .map_or(default, |n| n.clamp(min.into(), max.into()) as u32)
}

pub fn parse_port(text: &str) -> u16 {
    clamp(text, 1, 65535, DEFAULT_PORT.into()) as u16
}

pub fn parse_poll(text: &str) -> u32 {
    clamp(text, 3, 3600, Settings::default().poll_sec)
}

pub fn parse_reserve(text: &str) -> u32 {
    clamp(text, 0, 90, Settings::default().reserve_soc)
}

pub fn parse_timeout(text: &str) -> f64 {
    let seconds = text.trim().replace(',', ".").parse::<f64>().ok().filter(|n| n.is_finite() && *n != 0.);
    seconds.map_or(Settings::default().timeout_sec, |n| n.clamp(0.5, 30.))
}

pub fn parse_local_port(text: &str) -> LocalPort {
    match text.trim() {
        "" => LocalPort::Auto,
        text if text.eq_ignore_ascii_case("auto") => LocalPort::Auto,
        text => LocalPort::Fixed(clamp(text, 0, 65535, 0) as u16),
    }
}

impl Settings {
    pub fn timeout(&self) -> Duration {
        Duration::from_secs_f64(self.timeout_sec)
    }

    pub fn local_port_text(&self) -> String {
        match self.local_port {
            LocalPort::Auto => "auto".into(),
            LocalPort::Fixed(port) => port.to_string(),
        }
    }

    fn from_json(value: &Value) -> Self {
        let default = Self::default();
        let text = |key: &str| match &value[key] {
            Value::String(s) => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        };
        Self {
            host: text("host").and_then(|s| s.trim().parse().ok()),
            port: text("port").map_or(default.port, |s| parse_port(&s)),
            poll_sec: text("pollSec").map_or(default.poll_sec, |s| parse_poll(&s)),
            timeout_sec: text("timeoutSec").map_or(default.timeout_sec, |s| parse_timeout(&s)),
            reserve_soc: text("reserveSoc").map_or(default.reserve_soc, |s| parse_reserve(&s)),
            local_port: text("localPort").map_or(default.local_port, |s| parse_local_port(&s)),
            demo: value["demo"] == true,
        }
    }

    fn to_json(&self) -> Value {
        json!({
            "host": self.host.map(|ip| ip.to_string()).unwrap_or_default(),
            "port": self.port,
            "pollSec": self.poll_sec,
            "timeoutSec": self.timeout_sec,
            "reserveSoc": self.reserve_soc,
            "localPort": match self.local_port {
                LocalPort::Auto => json!("auto"),
                LocalPort::Fixed(port) => json!(port),
            },
            "demo": self.demo,
        })
    }

    pub fn load(path: &Path) -> Self {
        let value = fs::read(path).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok());
        value.map_or_else(Self::default, |value| Self::from_json(&value))
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        // written aside first, so a crash half-way cannot lose the settings
        let temp = path.with_extension("json.tmp");
        fs::write(&temp, serde_json::to_string_pretty(&self.to_json())?)?;
        fs::rename(temp, path)
    }
}

/// Where the settings and the log live; `MARSTEK_USERDATA` moves them, for tests.
pub fn data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("MARSTEK_USERDATA") {
        return dir.into();
    }
    PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("marstek-monitor")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_electron_file_and_round_trips() {
        let old = json!({
            "host": "192.168.1.50", "port": 30000, "pollSec": 10, "timeoutSec": 4, "reserveSoc": 12,
            "localPort": "auto", "lang": "uk", "demo": false
        });
        let settings = Settings::from_json(&old);
        let expected = Settings {
            host: Some(Ipv4Addr::new(192, 168, 1, 50)),
            poll_sec: 10,
            reserve_soc: 12,
            ..Settings::default()
        };
        assert_eq!(settings, expected);
        let changed = Settings { local_port: LocalPort::Fixed(0), timeout_sec: 0.5, ..expected };
        assert_eq!(Settings::from_json(&changed.to_json()), changed);
    }

    #[test]
    fn input_is_clamped() {
        assert_eq!((parse_poll("1"), parse_poll("x"), parse_poll("99999")), (3, 15, 3600));
        assert_eq!((parse_timeout("0,1"), parse_timeout(""), parse_timeout("2.5")), (0.5, 4., 2.5));
        assert_eq!((parse_port("0"), parse_port("70000"), parse_port("")), (1, 65535, 30000));
        assert_eq!((parse_local_port("AUTO"), parse_local_port("0")), (LocalPort::Auto, LocalPort::Fixed(0)));
        assert_eq!(Settings::from_json(&json!("garbage")), Settings::default());
    }
}
