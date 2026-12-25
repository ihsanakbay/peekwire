//! How mocks are saved, and headers read from text.

use hudsucker::hyper::{
    HeaderMap, StatusCode,
    header::{HeaderName, HeaderValue},
};
use serde_json::{Value, json};

use crate::{
    exchanges::body_text::{fields_text, header_fields},
    proxy::{Mock, MockBody},
};

use super::saved_list::{Saved, SavedList};

pub type Mocks = SavedList<Mock>;

impl Saved for Mock {
    const NAME: &'static str = "mocks";

    fn to_json(&self) -> Value {
        let (body, file) = match &self.body {
            MockBody::Text(text) => (text.as_str(), None),
            MockBody::File(path) => ("", Some(path)),
        };
        json!({
            "on": self.is_on,
            "name": self.name,
            "group": self.group,
            "scenarios": self.scenarios,
            "app": self.app,
            "method": self.method.as_str(),
            "url": self.url,
            "status": self.status.as_u16(),
            "headers": fields_text(&header_fields(&self.headers)),
            "body": body,
            "body_file": file,
            "hangs": self.hangs,
        })
    }

    fn from_json(value: &Value) -> Option<Self> {
        let scenarios = value["scenarios"].as_array().into_iter().flatten();
        let body = match value["body_file"].as_str() {
            Some(path) => MockBody::File(path.into()),
            None => MockBody::Text(value["body"].as_str()?.to_string()),
        };
        Some(Self {
            is_on: value["on"].as_bool()?,
            // Older files have no names, groups, scenarios, apps, files and mocks that hang.
            name: value["name"].as_str().unwrap_or_default().to_string(),
            group: value["group"].as_str().unwrap_or_default().to_string(),
            scenarios: scenarios
                .filter_map(|it| it.as_str().map(Into::into))
                .collect(),
            app: value["app"].as_str().map(Into::into),
            method: value["method"].as_str()?.parse().ok()?,
            url: value["url"].as_str()?.to_string(),
            status: StatusCode::from_u16(value["status"].as_u64()?.try_into().ok()?).ok()?,
            headers: parse_headers(value["headers"].as_str()?).ok()?,
            body,
            hangs: value["hangs"] == true,
        })
    }
}

/// Reads one `name: value` per line, or returns the first line that is something else.
pub fn parse_headers(text: &str) -> Result<HeaderMap, &str> {
    let mut headers = HeaderMap::new();
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let (name, value) = parse_header(line).ok_or(line)?;
        headers.append(name, value);
    }
    Ok(headers)
}

fn parse_header(line: &str) -> Option<(HeaderName, HeaderValue)> {
    let (name, value) = line.split_once(':')?;
    Some((
        name.trim().parse().ok()?,
        HeaderValue::from_bytes(value.trim().as_bytes()).ok()?,
    ))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::proxy::SharedMocks;
    use hudsucker::hyper::Method;

    #[test]
    fn remembers_mocks() {
        let path = std::env::temp_dir().join(format!("peekwire-mocks-{}", std::process::id()));
        let mock = Mock {
            is_on: false,
            name: "Signed up".into(),
            group: "Shop".into(),
            scenarios: vec!["New user".into()],
            app: Some("Shop Dev".into()),
            status: StatusCode::CREATED,
            headers: parse_headers("set-cookie: a=1\nset-cookie: b=2").unwrap(),
            body: MockBody::Text("{\n  \"name\": \"Zoë\"\n}".into()),
            ..Mock::new(Method::POST, "https://example.com/users/*")
        };
        let other = Mock {
            body: MockBody::File("/tmp/avatar.png".into()),
            hangs: true,
            ..Mock::new(Method::GET, "https://example.com/avatar")
        };
        let saved = [mock, other];
        Mocks::load(path.clone(), SharedMocks::default()).update(|mocks| *mocks = saved.to_vec());

        let shared = SharedMocks::default();
        Mocks::load(path.clone(), shared.clone());
        fs::remove_file(path).unwrap();

        assert_eq!(*shared.read().unwrap(), saved);
    }

    #[test]
    fn reads_the_mocks_of_older_versions() {
        let old = json!({
            "on": true, "method": "GET", "url": "*", "status": 200, "headers": "", "body": "[]",
        });

        let expected = Mock {
            body: MockBody::Text("[]".into()),
            ..Mock::new(Method::GET, "*")
        };
        assert_eq!(Mock::from_json(&old), Some(expected));
    }

    #[test]
    fn names_the_line_that_is_no_header() {
        assert_eq!(parse_headers("\naccept: */*\nnonsense"), Err("nonsense"));
        assert_eq!(parse_headers("bad name: 1"), Err("bad name: 1"));
        assert_eq!(parse_headers("x: https://a.b").unwrap()["x"], "https://a.b");
    }
}
