//! The servers on this Mac that Peekwire stands in for.

use hudsucker::hyper::Uri;
use serde_json::{Value, json};

use super::saved_list::{Saved, SavedList};

/// A server that apps reach without the proxy, because it runs on the Mac itself. Peekwire takes
/// its place at a port of its own and passes everything on.
#[derive(Clone, Debug, PartialEq)]
pub struct LocalServer {
    pub is_on: bool,
    /// Where the app finds Peekwire in place of the server.
    pub port: u16,
    pub server: Uri,
}

pub type LocalServers = SavedList<LocalServer>;

impl Saved for LocalServer {
    const NAME: &'static str = "local servers";

    fn to_json(&self) -> Value {
        json!({
            "on": self.is_on,
            "port": self.port,
            "server": self.server.to_string(),
        })
    }

    fn from_json(value: &Value) -> Option<Self> {
        Some(Self {
            is_on: value["on"].as_bool()?,
            port: value["port"].as_u64()?.try_into().ok()?,
            server: value["server"].as_str()?.parse().ok()?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_local_servers() {
        let server = LocalServer {
            is_on: false,
            port: 9300,
            server: Uri::from_static("http://localhost:3000"),
        };

        assert_eq!(LocalServer::from_json(&server.to_json()), Some(server));
    }
}
