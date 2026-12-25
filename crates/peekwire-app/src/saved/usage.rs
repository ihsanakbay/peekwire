//! On how many days Peekwire was used, to ask for a star once it has proved useful.

use std::{fs, path::PathBuf};

use serde_json::{Value, json};

use super::saved_list::replace;

/// Less than this may only be a try.
const DAYS_BEFORE_ASKING: u64 = 5;

#[derive(Default)]
pub struct Usage {
    days: u64,
    /// The last of them, such as `2025-12-23`.
    last_day: String,
    /// Whether the user has already answered. They are only asked once.
    has_answered: bool,
    /// `None` keeps it only until Peekwire quits.
    file: Option<PathBuf>,
}

impl Usage {
    pub fn load(file: PathBuf) -> Self {
        let saved = fs::read_to_string(&file)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .unwrap_or_default();
        Self {
            days: saved["days"].as_u64().unwrap_or_default(),
            last_day: saved["last_day"].as_str().unwrap_or_default().to_string(),
            has_answered: saved["asked_for_star"] == true,
            file: Some(file),
        }
    }

    /// Counts `today` unless it already has.
    pub fn count(&mut self, today: String) {
        if self.last_day != today {
            self.days += 1;
            self.last_day = today;
            self.save();
        }
    }

    pub fn asks_for_star(&self) -> bool {
        self.days >= DAYS_BEFORE_ASKING && !self.has_answered
    }

    pub fn answer(&mut self) {
        self.has_answered = true;
        self.save();
    }

    fn save(&self) {
        let Some(file) = &self.file else {
            return;
        };
        let usage = json!({
            "days": self.days,
            "last_day": self.last_day,
            "asked_for_star": self.has_answered,
        });
        if let Err(error) = replace(file, &format!("{usage:#}")) {
            eprintln!("could not save on how many days Peekwire was used: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{env, process};

    use super::*;

    #[test]
    fn asks_once_after_some_days() {
        let file = env::temp_dir().join(format!("peekwire-usage-{}", process::id()));
        let mut usage = Usage::load(file.clone());
        for day in 1..DAYS_BEFORE_ASKING {
            // More than once on the same day.
            usage.count(format!("2025-12-{day:02}"));
            usage.count(format!("2025-12-{day:02}"));
        }
        assert!(!usage.asks_for_star());

        let mut usage = Usage::load(file.clone());
        usage.count("2026-01-01".to_string());
        assert!(usage.asks_for_star());

        usage.answer();
        let mut usage = Usage::load(file.clone());
        fs::remove_file(&file).unwrap();
        usage.count("2026-01-02".to_string());
        fs::remove_file(file).unwrap();
        assert!(!usage.asks_for_star());
    }
}
