//! Turns a recorded request into a command that sends it again.

use hudsucker::hyper::{
    Method,
    header::{ACCEPT_ENCODING, CONTENT_ENCODING, CONTENT_LENGTH, HOST, TRANSFER_ENCODING},
};

use super::table::Exchange;

pub fn curl_command(exchange: &Exchange) -> String {
    let url = exchange.url();
    let mut parts = vec![format!("curl {}", quoted(&url))];
    if url.contains(['[', ']', '{', '}']) {
        // Otherwise curl takes the brackets for a pattern that stands for several addresses.
        parts.push("--globoff".to_string());
    }
    let message = &exchange.request;
    let has_body = message.body.as_ref().is_none_or(|body| !body.is_empty());

    if exchange.method == Method::HEAD {
        parts.push("--head".to_string());
    } else if exchange.method != Method::GET || has_body {
        let method = exchange.method.as_str();
        let is_word = method.bytes().all(|it| it.is_ascii_alphanumeric());
        parts.push(match is_word {
            true => format!("-X {method}"),
            false => format!("-X {}", quoted(method)),
        });
    }
    for (name, value) in &message.headers {
        // curl writes these itself, and the recorded body is no longer compressed.
        if [HOST, CONTENT_LENGTH, CONTENT_ENCODING, TRANSFER_ENCODING].contains(name) {
            continue;
        }
        if name == ACCEPT_ENCODING {
            parts.push("--compressed".to_string());
            continue;
        }
        let value = String::from_utf8_lossy(value.as_bytes());
        parts.push(format!("-H {}", quoted(&format!("{name}: {value}"))));
    }
    if has_body {
        let text = message
            .body
            .as_ref()
            .and_then(|body| std::str::from_utf8(body).ok());
        parts.push(match text {
            Some(text) => format!("--data-raw {}", quoted(text)),
            // A command cannot hold these bytes, so it names a file to put them in.
            None => "--data-binary @body.bin".to_string(),
        });
    }
    parts.join(" \\\n  ")
}

/// `text` as one shell word.
fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use hudsucker::hyper::{HeaderMap, Uri, body::Bytes, header::HeaderValue};

    use super::*;
    use crate::{exchanges::table::Outcome, proxy::Message};

    fn exchange(method: Method, headers: HeaderMap, body: &'static [u8]) -> Exchange {
        Exchange {
            id: 0,
            app: "Shop".to_string(),
            device: "A-1".to_string(),
            started: SystemTime::now(),
            method,
            uri: Uri::from_static("https://example.com:443/users?page=2"),
            request: Message {
                headers,
                body: Some(Bytes::from_static(body)),
                is_arriving: false,
            },
            is_mocked: false,
            sent_to: None,
            messages: Default::default(),
            outcome: Outcome::Pending,
        }
    }

    #[test]
    fn repeats_a_plain_request() {
        let exchange = exchange(Method::GET, HeaderMap::new(), b"");

        assert_eq!(
            curl_command(&exchange),
            "curl 'https://example.com/users?page=2'"
        );
    }

    #[test]
    fn protects_what_curl_and_the_shell_would_read_differently() {
        let method = Method::from_bytes(b"A|B").unwrap();
        let mut exchange = exchange(method, HeaderMap::new(), b"");
        exchange.uri = Uri::from_static("https://example.com/users?ids[]=1");

        assert_eq!(
            curl_command(&exchange),
            "curl 'https://example.com/users?ids[]=1' \\\n  --globoff \\\n  -X 'A|B'"
        );
    }

    #[test]
    fn repeats_headers_and_body() {
        let mut headers = HeaderMap::new();
        headers.insert(HOST, HeaderValue::from_static("example.com"));
        headers.insert(ACCEPT_ENCODING, HeaderValue::from_static("gzip"));
        headers.insert(CONTENT_LENGTH, HeaderValue::from_static("15"));
        headers.insert("x-token", HeaderValue::from_static("a b"));
        let exchange = exchange(Method::POST, headers, br#"{"name":"O'Hara"}"#);

        assert_eq!(
            curl_command(&exchange),
            [
                "curl 'https://example.com/users?page=2'",
                "-X POST",
                "--compressed",
                "-H 'x-token: a b'",
                r#"--data-raw '{"name":"O'\''Hara"}'"#,
            ]
            .join(" \\\n  ")
        );
    }
}
