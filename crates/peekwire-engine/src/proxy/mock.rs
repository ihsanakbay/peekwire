//! Answers that the proxy gives in place of the server.

use std::{
    fs, io,
    path::PathBuf,
    sync::{Arc, RwLock},
};

use hudsucker::{
    Body,
    hyper::{
        HeaderMap, Method, Response, StatusCode, Uri,
        body::Bytes,
        header::{CONTENT_ENCODING, CONTENT_LENGTH, HeaderName, TRANSFER_ENCODING},
    },
};
use tokio::task::spawn_blocking;

use super::address;

/// The mocks that the proxy and the window share. The first one that fits a request answers it.
pub type SharedMocks = Arc<RwLock<Vec<Mock>>>;

#[derive(Clone, Debug, PartialEq)]
pub struct Mock {
    pub is_on: bool,
    /// What the user calls it. Empty while it has no name.
    pub name: String,
    /// The mocks that the user keeps together, such as those of a project. Empty for none.
    pub group: String,
    /// The scenarios of its group that it is on in.
    pub scenarios: Vec<String>,
    /// The only app that it answers. `None` stands for all of them.
    pub app: Option<String>,
    pub method: Method,
    /// The address it answers. `*` stands for any text, and without a `?` any query fits.
    pub url: String,
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: MockBody,
    /// Whether it never answers, so that the request times out.
    pub hangs: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum MockBody {
    Text(String),
    /// Read again for every request, so that changes to the file count right away.
    File(PathBuf),
}

impl MockBody {
    pub fn read(&self) -> io::Result<Bytes> {
        match self {
            Self::Text(text) => Ok(text.clone().into()),
            Self::File(path) => fs::read(path).map(Bytes::from),
        }
    }
}

impl Mock {
    /// One that is on and answers every app with an empty body.
    pub fn new(method: Method, url: impl Into<String>) -> Self {
        Self {
            is_on: true,
            name: String::new(),
            group: String::new(),
            scenarios: Vec::new(),
            app: None,
            method,
            url: url.into(),
            status: StatusCode::OK,
            headers: HeaderMap::new(),
            body: MockBody::Text(String::new()),
            hangs: false,
        }
    }

    /// Headers that describe how a body was sent. They would be wrong for an edited one.
    pub const TRANSFER_HEADERS: [HeaderName; 3] =
        [CONTENT_ENCODING, CONTENT_LENGTH, TRANSFER_ENCODING];

    pub fn answers(&self, app: &str, method: &Method, uri: &Uri) -> bool {
        self.is_on && self.fits(app, method, uri)
    }

    /// Whether it is for this request, even while it is switched off.
    pub fn fits(&self, app: &str, method: &Method, uri: &Uri) -> bool {
        self.app.as_ref().is_none_or(|it| it == app)
            && self.method == method
            && fits_address(&self.url, uri)
    }

    /// Its name, or its address while it has none.
    pub fn title(&self) -> &str {
        if self.name.is_empty() {
            &self.url
        } else {
            &self.name
        }
    }

    /// The response and its body.
    pub async fn response(&self) -> io::Result<(Response<Body>, Bytes)> {
        let body = self.body.clone();
        let body = spawn_blocking(move || body.read()).await??;
        let mut response = Response::new(Body::from(body.clone()));
        *response.status_mut() = self.status;
        *response.headers_mut() = self.headers.clone();
        for name in Self::TRANSFER_HEADERS {
            response.headers_mut().remove(name);
        }
        Ok((response, body))
    }
}

/// Whether `pattern` stands for the address. Without a `?` in it any query fits.
pub fn fits_address(pattern: &str, uri: &Uri) -> bool {
    let address = address(uri);
    let address = match address.split_once('?') {
        Some((path, _)) if !pattern.contains('?') => path,
        _ => &address,
    };
    fits(pattern, address)
}

/// Whether `text` is `pattern` with every `*` replaced by some text.
fn fits(pattern: &str, text: &str) -> bool {
    let mut parts = pattern.split('*');
    let start = parts.next().unwrap_or_default();
    let Some(mut rest) = text.strip_prefix(start) else {
        return false;
    };
    let Some(end) = parts.next_back() else {
        return rest.is_empty();
    };
    for part in parts {
        let Some(index) = rest.find(part) else {
            return false;
        };
        rest = &rest[index + part.len()..];
    }
    rest.ends_with(end)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answers(url: &str, request: &'static str) -> bool {
        Mock::new(Method::GET, url).answers("Shop", &Method::GET, &Uri::from_static(request))
    }

    #[test]
    fn answers_only_its_app() {
        let mock = Mock {
            app: Some("Shop".into()),
            ..Mock::new(Method::GET, "*")
        };
        let uri = Uri::from_static("https://example.com/users");

        assert!(mock.answers("Shop", &Method::GET, &uri));
        assert!(!mock.answers("Bank", &Method::GET, &uri));
    }

    #[test]
    fn compares_the_query_only_when_it_has_one() {
        let request = "https://example.com:443/users?page=2";

        assert!(answers("https://example.com/users", request));
        assert!(answers("https://example.com/users?page=2", request));
        assert!(!answers("https://example.com/users?page=3", request));
        assert!(!answers("https://example.com/user", request));
    }

    #[test]
    fn fills_in_stars() {
        let request = "https://example.com/users/7/posts?page=2";

        assert!(answers("https://example.com/*", request));
        assert!(answers("*/users/*/posts", request));
        assert!(answers("*?page=*", request));
        assert!(!answers("*/users/*/likes", request));
        // The end must not reuse what a star already passed.
        assert!(!answers(
            "https://example.com/users/7/posts*/posts",
            request
        ));
    }
}
