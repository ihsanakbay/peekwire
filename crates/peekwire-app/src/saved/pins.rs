//! The apps and domains pinned to the top of the sidebar, kept in a file between launches.

use std::{collections::BTreeSet, fs, io, path::PathBuf};

use crate::exchanges::table::Source;

#[derive(Default)]
pub struct Pins {
    /// Where the pins are saved. `None` keeps them only until Peekwire quits.
    path: Option<PathBuf>,
    sources: BTreeSet<Source>,
}

impl Pins {
    pub fn load(path: PathBuf) -> Self {
        let text = fs::read_to_string(&path).unwrap_or_else(|error| {
            if error.kind() != io::ErrorKind::NotFound {
                eprintln!("could not read the pinned apps and domains: {error}");
            }
            String::new()
        });
        Self {
            path: Some(path),
            sources: text.lines().filter_map(parse_line).collect(),
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = &Source> {
        self.sources.iter()
    }

    pub fn contains(&self, source: &Source) -> bool {
        self.sources.contains(source)
    }

    pub fn toggle(&mut self, source: Source) {
        if !self.sources.remove(&source) {
            self.sources.insert(source);
        }
        if let Some(path) = &self.path {
            let text: String = self.sources.iter().filter_map(format_line).collect();
            if let Err(error) = fs::write(path, text) {
                eprintln!("could not save the pinned apps and domains: {error}");
            }
        }
    }
}

fn format_line(source: &Source) -> Option<String> {
    match source {
        Source::All => None,
        Source::Device(udid) => Some(format!("device {udid}\n")),
        Source::App(name) => Some(format!("app {name}\n")),
        Source::Host(name) => Some(format!("domain {name}\n")),
        Source::Path { host, path } => Some(format!("path {host}{path}\n")),
    }
}

fn parse_line(line: &str) -> Option<Source> {
    match line.split_once(' ')? {
        ("device", udid) => Some(Source::Device(udid.to_string())),
        ("app", name) => Some(Source::App(name.to_string())),
        ("domain", name) => Some(Source::Host(name.to_string())),
        ("path", address) => {
            let (host, path) = address.split_at(address.find('/')?);
            Some(Source::Path {
                host: host.to_string(),
                path: path.to_string(),
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_pins() {
        let path = std::env::temp_dir().join(format!("peekwire-pins-{}", std::process::id()));
        let app = Source::App("Safari & web views".into());
        let host = Source::Host("api.example.com".into());
        let folder = Source::Path {
            host: "api.example.com".into(),
            path: "/v1/users".into(),
        };
        let mut pins = Pins::load(path.clone());
        pins.toggle(folder.clone());
        pins.toggle(app.clone());
        pins.toggle(host.clone());
        pins.toggle(app.clone());
        pins.toggle(app.clone());

        let loaded = Pins::load(path.clone());
        fs::remove_file(path).unwrap();

        assert!(loaded.iter().eq([&app, &host, &folder]));
    }
}
