//! How slowdowns are saved.

use std::time::Duration;

use serde_json::{Value, json};

use crate::proxy::Slowdown;

use super::saved_list::{Saved, SavedList};

pub type Slowdowns = SavedList<Slowdown>;

impl Saved for Slowdown {
    const NAME: &'static str = "slowdowns";

    fn to_json(&self) -> Value {
        json!({
            "on": self.is_on,
            "url": self.url,
            "delay_ms": self.delay.as_millis() as u64,
            "speed_kbps": self.speed,
            "cuts": self.cuts,
        })
    }

    fn from_json(value: &Value) -> Option<Self> {
        Some(Self {
            is_on: value["on"].as_bool()?,
            url: value["url"].as_str()?.to_string(),
            delay: Duration::from_millis(value["delay_ms"].as_u64()?),
            speed: match &value["speed_kbps"] {
                Value::Null => None,
                speed => Some(speed.as_u64()?.try_into().ok()?),
            },
            cuts: value["cuts"].as_bool()?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_slowdowns() {
        for (speed, cuts) in [(Some(240), false), (None, true)] {
            let slowdown = Slowdown {
                is_on: false,
                url: "*/users/*".into(),
                delay: Duration::from_millis(840),
                speed,
                cuts,
            };

            assert_eq!(Slowdown::from_json(&slowdown.to_json()), Some(slowdown));
        }
    }
}
