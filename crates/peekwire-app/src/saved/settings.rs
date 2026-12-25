//! What the user chose in the settings, kept in a file between launches.

use std::{fs, io, path::Path};

use rune::{ColorScheme, Shortcut};
use serde_json::{Value, json};

use crate::exchanges::table::Limits;

use super::saved_list::replace;

pub const APPEARANCES: [(ColorScheme, &str); 3] = [
    (ColorScheme::System, "System"),
    (ColorScheme::Light, "Light"),
    (ColorScheme::Dark, "Dark"),
];
/// How many requests the user can choose to keep. Much of what the list does takes longer with
/// every one of them.
pub const EXCHANGES: [usize; 4] = [10_000, 25_000, 50_000, 100_000];
/// How many megabytes of bodies the user can choose to keep.
pub const MEGABYTES: [usize; 5] = [100, 250, 500, 1024, 2048];
pub const MEGABYTE: usize = 1024 * 1024;
/// Xcode uses the simpler combinations with R.
const RECORDING_SHORTCUT: &str = "Ctrl+Alt+Cmd+R";

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub appearance: ColorScheme,
    /// Starts and stops recording from any app.
    pub shortcut: Option<Shortcut>,
    /// Where the proxy listens from the next start on.
    pub port: u16,
    /// Where Claude Code connects from the next start on.
    pub claude_port: u16,
    /// Whether Claude Code may look at everything, but not make or switch mocks.
    pub claude_only_reads: bool,
    pub limits: Limits,
    /// Whether Peekwire looks for new versions by itself.
    pub checks_updates: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            appearance: ColorScheme::System,
            shortcut: RECORDING_SHORTCUT.parse().ok(),
            port: 9191,
            claude_port: 9193,
            claude_only_reads: false,
            limits: Limits::default(),
            checks_updates: true,
        }
    }
}

impl Settings {
    /// Reads `path`. What is missing there or makes no sense stays at its default.
    pub fn load(path: &Path) -> Self {
        let saved = fs::read_to_string(path)
            .and_then(|text| Ok(serde_json::from_str::<Value>(&text)?))
            .unwrap_or_else(|error| {
                if error.kind() != io::ErrorKind::NotFound {
                    eprintln!("could not read the settings: {error}");
                }
                Value::Null
            });
        let mut settings = Self::default();
        let appearance = saved["appearance"].as_str();
        if let Some((appearance, _)) = APPEARANCES.iter().find(|it| Some(it.1) == appearance) {
            settings.appearance = *appearance;
        }
        match &saved["shortcut"] {
            // Turned off, unlike in a file from before there was a choice.
            Value::Bool(false) => settings.shortcut = None,
            Value::String(keys) => {
                let shortcut = keys.parse::<Shortcut>().ok();
                let shortcut = shortcut.filter(|it| it.require_modifier().is_ok());
                settings.shortcut = shortcut.or(settings.shortcut);
            }
            _ => {}
        }
        settings.claude_only_reads = saved["claude_only_reads"] == true;
        settings.checks_updates = saved["checks_updates"] != false;
        let port = |name: &str| parse_port(&saved[name].to_string());
        let ports = (
            port("port").unwrap_or(settings.port),
            port("claude_port").unwrap_or(settings.claude_port),
        );
        if ports.0 != ports.1 {
            (settings.port, settings.claude_port) = ports;
        }
        let number = |name: &str| saved[name].as_u64().map(|it| it as usize);
        if let Some(exchanges) = number("requests").filter(|it| EXCHANGES.contains(it)) {
            settings.limits.exchanges = exchanges;
        }
        if let Some(megabytes) = number("body_megabytes").filter(|it| MEGABYTES.contains(it)) {
            settings.limits.bodies = megabytes * MEGABYTE;
        }
        settings
    }

    pub fn save(&self, path: &Path) {
        let appearance = APPEARANCES.iter().find(|it| it.0 == self.appearance);
        let shortcut = match &self.shortcut {
            Some(shortcut) => shortcut.to_string().into(),
            None => Value::Bool(false),
        };
        let settings = json!({
            "appearance": appearance.map(|it| it.1),
            "shortcut": shortcut,
            "port": self.port,
            "claude_port": self.claude_port,
            "claude_only_reads": self.claude_only_reads,
            "requests": self.limits.exchanges,
            "body_megabytes": self.limits.bodies / MEGABYTE,
            "checks_updates": self.checks_updates,
        });
        if let Err(error) = replace(path, &format!("{settings:#}")) {
            eprintln!("could not save the settings: {error}");
        }
    }
}

/// A port that macOS lets every app open.
pub fn parse_port(text: &str) -> Option<u16> {
    text.trim().parse().ok().filter(|port| *port >= 1024)
}

#[cfg(test)]
mod tests {
    use std::{env, process};

    use super::*;

    /// Loads a file with `text` in it.
    fn load(name: &str, text: &str) -> Settings {
        let path = env::temp_dir().join(format!("peekwire-settings-{name}-{}", process::id()));
        fs::write(&path, text).unwrap();
        let settings = Settings::load(&path);
        fs::remove_file(path).unwrap();
        settings
    }

    #[test]
    fn remembers_the_settings() {
        let path = env::temp_dir().join(format!("peekwire-settings-{}", process::id()));
        assert_eq!(Settings::load(&path), Settings::default());
        let settings = Settings {
            appearance: ColorScheme::Dark,
            shortcut: "Ctrl+Cmd+P".parse().ok(),
            port: 8888,
            claude_port: 8889,
            claude_only_reads: true,
            limits: Limits {
                exchanges: 25_000,
                bodies: 2048 * MEGABYTE,
            },
            checks_updates: false,
        };

        settings.save(&path);
        let loaded = Settings::load(&path);
        fs::remove_file(path).unwrap();

        assert_eq!(loaded, settings);
    }

    #[test]
    fn remembers_that_there_is_no_shortcut() {
        let path = env::temp_dir().join(format!("peekwire-no-shortcut-{}", process::id()));
        let settings = Settings {
            shortcut: None,
            ..Settings::default()
        };

        settings.save(&path);
        let loaded = Settings::load(&path);
        fs::remove_file(path).unwrap();

        assert_eq!(loaded.shortcut, None);
        assert!(Settings::default().shortcut.is_some());
        // One without a modifier would take a key away from every app.
        for keys in ["A", "Ctrl+", ""] {
            let file = format!(r#"{{"shortcut": "{keys}"}}"#);
            assert_eq!(load("keys", &file), Settings::default(), "{keys}");
        }
    }

    #[test]
    fn leaves_out_what_makes_no_sense() {
        assert_eq!(load("damaged", "{"), Settings::default());
        let strange = r#"{"appearance": "Pink", "port": 80, "claude_port": "x", "requests": 0,
            "body_megabytes": -1}"#;
        assert_eq!(load("strange", strange), Settings::default());
        // Both cannot listen at the same port.
        assert_eq!(load("same", r#"{"port": 9193}"#), Settings::default());
        assert_eq!(load("other", r#"{"port": 9000}"#).port, 9000);
    }

    #[test]
    fn offers_the_defaults() {
        let limits = Limits::default();
        assert!(EXCHANGES.contains(&limits.exchanges));
        assert!(MEGABYTES.map(|it| it * MEGABYTE).contains(&limits.bodies));
    }
}
