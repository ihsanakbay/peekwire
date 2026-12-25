//! Requests that go to another server than the app meant, such as staging instead of production.

use std::sync::{Arc, RwLock};

use hudsucker::hyper::{
    HeaderMap, Uri,
    header::{HOST, HeaderValue},
};

use super::address;

/// The reroutes that the proxy and the window share. The first one that fits a request counts.
pub type SharedReroutes = Arc<RwLock<Vec<Reroute>>>;

#[derive(Clone, Debug, PartialEq)]
pub struct Reroute {
    pub is_on: bool,
    /// The start of the addresses that go elsewhere, such as `https://api.example.com/v1`.
    pub from: String,
    /// What takes its place.
    pub to: String,
}

impl Reroute {
    /// Where a request to `uri` goes instead. `None` leaves it alone.
    pub fn target(&self, uri: &Uri) -> Option<Uri> {
        let address = address(uri);
        let rest = address.strip_prefix(self.from.trim_end_matches('/'))?;
        // `/v1` must not catch `/v10`, nor `example.com` `example.com.tr`.
        let ends_there = rest.is_empty() || rest.starts_with(['/', '?']);
        let target = format!("{}{rest}", self.to.trim_end_matches('/'));
        ends_there.then(|| target.parse().ok()).flatten()
    }

    /// Where the first one of `list` that is on and fits sends a request to `uri`.
    pub fn first_target(list: &[Self], uri: &Uri) -> Option<Uri> {
        list.iter()
            .filter(|it| it.is_on)
            .find_map(|it| it.target(uri))
    }
}

/// Names the server of `uri`, because it can refuse requests that name another one.
pub fn set_host(headers: &mut HeaderMap, uri: &Uri) {
    let host = uri.authority().map(|it| HeaderValue::from_str(it.as_str()));
    if let Some(Ok(host)) = host {
        headers.insert(HOST, host);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(from: &str, to: &str, uri: &'static str) -> Option<String> {
        let reroute = Reroute {
            is_on: true,
            from: from.into(),
            to: to.into(),
        };
        let target = reroute.target(&Uri::from_static(uri));
        target.map(|it| address(&it))
    }

    #[test]
    fn replaces_the_start_of_an_address() {
        let staging = "https://staging.example.com/";
        let to_staging = |uri| target("https://example.com", staging, uri);

        assert_eq!(
            to_staging("https://example.com:443/v1/users?page=2").unwrap(),
            "https://staging.example.com/v1/users?page=2"
        );
        assert_eq!(to_staging("https://example.com.tr/v1/users"), None);
        assert_eq!(to_staging("http://example.com/v1/users"), None);
        let local = target(
            "https://example.com/v1/",
            "http://localhost:3000/api",
            "https://example.com/v1/users",
        );
        assert_eq!(local.unwrap(), "http://localhost:3000/api/users");
        let other = target("https://example.com/v1", staging, "https://example.com/v10");
        assert_eq!(other, None);
    }

    #[test]
    fn takes_the_first_one_that_is_on() {
        let reroute = |is_on, to: &str| Reroute {
            is_on,
            from: "https://example.com".into(),
            to: to.into(),
        };
        let list = [
            reroute(false, "https://off.example.com"),
            reroute(true, "https://staging.example.com"),
            reroute(true, "https://other.example.com"),
        ];

        let target = Reroute::first_target(&list, &Uri::from_static("https://example.com/users"));

        assert_eq!(target.unwrap().host(), Some("staging.example.com"));
    }
}
