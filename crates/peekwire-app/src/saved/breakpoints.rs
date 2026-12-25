//! How breakpoints are saved.

use serde_json::{Value, json};

use crate::proxy::{Breakpoint, StopsAt};

use super::saved_list::{Saved, SavedList};

pub type Breakpoints = SavedList<Breakpoint>;

impl Saved for Breakpoint {
    const NAME: &'static str = "breakpoints";

    fn to_json(&self) -> Value {
        json!({
            "on": self.is_on,
            "method": self.method.as_str(),
            "url": self.url,
            "stops_at": match self.stops_at {
                StopsAt::Request => "request",
                StopsAt::Response => "response",
                StopsAt::Both => "both",
            },
        })
    }

    fn from_json(value: &Value) -> Option<Self> {
        Some(Self {
            is_on: value["on"].as_bool()?,
            method: value["method"].as_str()?.parse().ok()?,
            url: value["url"].as_str()?.to_string(),
            stops_at: match value["stops_at"].as_str()? {
                "request" => StopsAt::Request,
                "response" => StopsAt::Response,
                "both" => StopsAt::Both,
                _ => return None,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use hudsucker::hyper::Method;

    use super::*;

    #[test]
    fn remembers_breakpoints() {
        for stops_at in [StopsAt::Request, StopsAt::Response, StopsAt::Both] {
            let breakpoint = Breakpoint {
                is_on: false,
                method: Method::PATCH,
                url: "*/users/*".into(),
                stops_at,
            };

            assert_eq!(
                Breakpoint::from_json(&breakpoint.to_json()),
                Some(breakpoint)
            );
        }
    }
}
