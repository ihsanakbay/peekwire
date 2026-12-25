//! How reroutes are saved.

use serde_json::{Value, json};

use crate::proxy::Reroute;

use super::saved_list::{Saved, SavedList};

pub type Reroutes = SavedList<Reroute>;

impl Saved for Reroute {
    const NAME: &'static str = "reroutes";

    fn to_json(&self) -> Value {
        json!({ "on": self.is_on, "from": self.from, "to": self.to })
    }

    fn from_json(value: &Value) -> Option<Self> {
        Some(Self {
            is_on: value["on"].as_bool()?,
            from: value["from"].as_str()?.to_string(),
            to: value["to"].as_str()?.to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_reroutes() {
        let reroute = Reroute {
            is_on: false,
            from: "https://example.com".into(),
            to: "http://localhost:3000".into(),
        };

        assert_eq!(Reroute::from_json(&reroute.to_json()), Some(reroute));
    }
}
