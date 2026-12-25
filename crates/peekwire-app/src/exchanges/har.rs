//! Writes recorded exchanges as an HTTP Archive (HAR 1.2), which browsers and other proxies open, and
//! reads such files. What the format has no place for stands in fields that start with `_`.

use std::{
    collections::BTreeMap,
    time::{Duration, UNIX_EPOCH},
};

use anyhow::Context;
use base64::{Engine as _, prelude::BASE64_STANDARD};
use hudsucker::hyper::{
    HeaderMap, Method, StatusCode, Uri,
    body::Bytes,
    header::{CONTENT_TYPE, HeaderName, HeaderValue, LOCATION},
};
use serde_json::{Value, json};

use crate::{
    proxy::{Message, WebSocketMessage, address},
    time::{parse_time, utc_time},
};

use super::{
    body_text::{header_fields, query_fields},
    table::{Exchange, Messages, Outcome},
};

/// What stands for the error of a connection that passed through unread.
const ENCRYPTED: &str = "Encrypted";
/// The same for one that the app closed because of Peekwire's certificate.
const REJECTED: &str = "The app did not accept the certificate";
/// The kinds of WebSocket messages, as the protocol numbers them.
const TEXT: u8 = 1;
const BINARY: u8 = 2;
const CLOSE: u8 = 8;

/// What a file holds.
pub struct Archive {
    pub exchanges: Vec<Exchange>,
    /// What to call the devices, by what identifies them.
    pub device_names: BTreeMap<String, String>,
    /// How many entries could not be read.
    pub unread: usize,
}

pub fn har<'a>(
    exchanges: impl Iterator<Item = &'a Exchange>,
    device_name: impl Fn(&'a str) -> &'a str,
) -> String {
    let entry = |exchange: &'a Exchange| {
        let mut entry = entry(exchange);
        let device = &exchange.device;
        entry["_device"] = json!({ "id": device, "name": device_name(device) });
        entry
    };
    let archive = json!({
        "log": {
            "version": "1.2",
            "creator": { "name": "Peekwire", "version": env!("CARGO_PKG_VERSION") },
            "entries": exchanges.map(entry).collect::<Vec<_>>(),
        }
    });
    archive.to_string()
}

fn entry(exchange: &Exchange) -> Value {
    let (elapsed, response, error) = match &exchange.outcome {
        Outcome::Response {
            status,
            message,
            elapsed,
        } => {
            let reason = status.canonical_reason().unwrap_or_default();
            let millis = elapsed.as_secs_f64() * 1000.;
            (
                millis,
                response(status.as_u16(), reason, Some(message)),
                None,
            )
        }
        // Browsers also write status 0 when there is no response.
        Outcome::Failed(error) => (0., response(0, "", None), Some(error.as_str())),
        Outcome::Pending | Outcome::Paused { .. } => {
            (0., response(0, "", None), Some("No response yet"))
        }
        Outcome::Encrypted => (0., response(0, "", None), Some(ENCRYPTED)),
        Outcome::Rejected => (0., response(0, "", None), Some(REJECTED)),
    };
    let mut entry = json!({
        "startedDateTime": utc_time(exchange.started),
        "time": elapsed,
        "request": request(exchange),
        "response": response,
        "cache": {},
        "timings": { "send": 0, "wait": elapsed, "receive": 0 },
        "comment": exchange.app,
    });
    if let Some(error) = error {
        entry["_error"] = json!(error);
    }
    if exchange.is_mocked {
        entry["_mocked"] = json!(true);
    }
    if let Some(uri) = &exchange.sent_to {
        entry["_sentTo"] = json!(address(uri));
    }
    if !exchange.messages.kept.is_empty() {
        let messages = exchange.messages.kept.iter().map(websocket_message);
        // Named and written as in Chrome.
        entry["_webSocketMessages"] = messages.collect();
    }
    entry
}

fn websocket_message(message: &WebSocketMessage) -> Value {
    let time = message.at.duration_since(UNIX_EPOCH).unwrap_or_default();
    let text = str::from_utf8(&message.data).ok();
    let (kind, data) = match text {
        _ if message.closes => (CLOSE, BASE64_STANDARD.encode(&message.data)),
        Some(text) => (TEXT, text.to_string()),
        None => (BINARY, BASE64_STANDARD.encode(&message.data)),
    };
    json!({
        "type": if message.is_from_app { "send" } else { "receive" },
        "time": time.as_secs_f64(),
        "opcode": kind,
        "data": data,
    })
}

fn request(exchange: &Exchange) -> Value {
    let message = &exchange.request;
    let query = query_fields(exchange.uri.query().unwrap_or_default());
    let mut request = json!({
        "method": exchange.method.as_str(),
        "url": exchange.url(),
        "httpVersion": "unknown",
        "cookies": [],
        "headers": pairs(header_fields(&message.headers)),
        "queryString": pairs(query),
        "headersSize": -1,
        "bodySize": body_size(message),
    });
    if message.body.as_ref().is_some_and(|body| !body.is_empty()) {
        request["postData"] = content(message);
    }
    request
}

fn response(status: u16, reason: &str, message: Option<&Message>) -> Value {
    let redirect = message.and_then(|it| it.headers.get(LOCATION));
    let mut content = message.map_or_else(|| json!({ "mimeType": "" }), content);
    content["size"] = json!(message.map_or(0, |it| body_size(it).max(0)));
    json!({
        "status": status,
        "statusText": reason,
        "httpVersion": "unknown",
        "cookies": [],
        "headers": pairs(message.map(|it| header_fields(&it.headers)).unwrap_or_default()),
        "content": content,
        "redirectURL": redirect.map(|it| String::from_utf8_lossy(it.as_bytes())).unwrap_or_default(),
        "headersSize": -1,
        "bodySize": message.map_or(-1, body_size),
    })
}

/// The body with its type. Bytes that are not text are written as base64.
fn content(message: &Message) -> Value {
    let mime_type = message.headers.get(CONTENT_TYPE);
    let mime_type = mime_type.map(|it| String::from_utf8_lossy(it.as_bytes()));
    let mut content = json!({ "mimeType": mime_type.unwrap_or_default() });
    match &message.body {
        None => content["comment"] = json!("The body was not recorded"),
        Some(body) => match std::str::from_utf8(body) {
            Ok(text) => content["text"] = json!(text),
            Err(_) => {
                content["text"] = json!(BASE64_STANDARD.encode(body));
                content["encoding"] = json!("base64");
            }
        },
    }
    content
}

/// The size of the body, or -1 when it is unknown, as the format asks for.
fn body_size(message: &Message) -> i64 {
    message.body.as_ref().map_or(-1, |body| body.len() as i64)
}

fn pairs(fields: Vec<(String, String)>) -> Vec<Value> {
    fields
        .into_iter()
        .map(|(name, value)| json!({ "name": name, "value": value }))
        .collect()
}

/// Reads a file that [`har`] or another tool wrote.
pub fn read_har(file: &[u8]) -> anyhow::Result<Archive> {
    let archive: Value = serde_json::from_slice(file).context("it is not a HAR file")?;
    let log = &archive["log"];
    let entries = log["entries"].as_array().context("it is not a HAR file")?;
    // Other tools do not know the app.
    let tool = log["creator"]["name"].as_str().unwrap_or("Unknown");
    let exchanges: Vec<_> = entries
        .iter()
        .filter_map(|it| read_entry(it, tool))
        .collect();
    let device_names = entries.iter().filter_map(|it| {
        let device = &it["_device"];
        Some((
            device["id"].as_str()?.to_string(),
            device["name"].as_str()?.to_string(),
        ))
    });
    Ok(Archive {
        unread: entries.len() - exchanges.len(),
        device_names: device_names.collect(),
        exchanges,
    })
}

/// The table gives it its id.
fn read_entry(entry: &Value, tool: &str) -> Option<Exchange> {
    let (request, response) = (&entry["request"], &entry["response"]);
    let method: Method = request["method"].as_str()?.parse().ok()?;
    let uri: Uri = request["url"].as_str()?.parse().ok()?;
    // Browsers also write `about:blank` and the like.
    uri.scheme().and(uri.host())?;
    let error = entry["_error"].as_str();
    let status = response["status"].as_u64().unwrap_or_default();
    let status = u16::try_from(status).ok().map(StatusCode::from_u16);
    let outcome = match status {
        Some(Ok(status)) => {
            let seconds = entry["time"].as_f64().unwrap_or_default() / 1000.;
            Outcome::Response {
                status,
                message: read_message(response, &response["content"]),
                elapsed: Duration::try_from_secs_f64(seconds).unwrap_or_default(),
            }
        }
        _ if method == Method::CONNECT && error == Some(ENCRYPTED) => Outcome::Encrypted,
        _ if method == Method::CONNECT && error == Some(REJECTED) => Outcome::Rejected,
        _ => Outcome::Failed(error.unwrap_or("No response").to_string()),
    };
    let messages = entry["_webSocketMessages"].as_array();
    Some(Exchange {
        id: 0,
        app: entry["comment"].as_str().unwrap_or(tool).to_string(),
        device: entry["_device"]["id"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        started: parse_time(entry["startedDateTime"].as_str()?)?,
        method,
        uri,
        request: read_message(request, &request["postData"]),
        is_mocked: entry["_mocked"] == true,
        sent_to: entry["_sentTo"].as_str().and_then(|it| it.parse().ok()),
        outcome,
        messages: Messages {
            dropped: 0,
            kept: messages
                .into_iter()
                .flatten()
                .filter_map(read_websocket_message)
                .collect(),
        },
    })
}

/// Reads the headers of a request or a response and the body in its `content`.
fn read_message(message: &Value, content: &Value) -> Message {
    let headers = message["headers"].as_array().into_iter().flatten();
    let headers: HeaderMap = headers
        .filter_map(|it| {
            // Leaves out names such as `:path`, which only stand for the first line in HTTP/2.
            let name = it["name"].as_str()?.parse::<HeaderName>().ok()?;
            let value = HeaderValue::from_bytes(it["value"].as_str()?.as_bytes()).ok()?;
            Some((name, value))
        })
        .collect();
    let body = match content["text"].as_str() {
        Some(text) => read_bytes(text, content["encoding"] == "base64"),
        None => (message["bodySize"] == 0).then(Bytes::new),
    };
    Message {
        headers,
        body,
        is_arriving: false,
    }
}

fn read_websocket_message(message: &Value) -> Option<WebSocketMessage> {
    let kind = message["opcode"].as_u64()?;
    let millis = (message["time"].as_f64()? * 1000.).round() as u64;
    Some(WebSocketMessage {
        is_from_app: message["type"] == "send",
        closes: kind == u64::from(CLOSE),
        data: read_bytes(message["data"].as_str()?, kind != u64::from(TEXT))?,
        at: UNIX_EPOCH.checked_add(Duration::from_millis(millis))?,
    })
}

fn read_bytes(text: &str, is_base64: bool) -> Option<Bytes> {
    if is_base64 {
        BASE64_STANDARD.decode(text).ok().map(Bytes::from)
    } else {
        Some(Bytes::copy_from_slice(text.as_bytes()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(content_type: &'static str, body: &'static [u8]) -> Message {
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
        Message {
            headers,
            body: Some(Bytes::from_static(body)),
            is_arriving: false,
        }
    }

    fn exchange(outcome: Outcome) -> Exchange {
        Exchange {
            id: 0,
            app: "Shop".to_string(),
            device: "A-1".to_string(),
            started: UNIX_EPOCH + Duration::from_millis(1_766_480_592_042),
            method: Method::POST,
            uri: Uri::from_static("https://example.com:443/users?name=O+Hara"),
            request: message("application/json", b"{}"),
            is_mocked: false,
            sent_to: None,
            messages: Default::default(),
            outcome,
        }
    }

    fn entry_of(outcome: Outcome) -> Value {
        let text = har([&exchange(outcome)].into_iter(), |_| "iPhone 17");
        let mut archive: Value = serde_json::from_str(&text).unwrap();
        archive["log"]["entries"][0].take()
    }

    #[test]
    fn writes_requests_and_responses() {
        let entry = entry_of(Outcome::Response {
            status: StatusCode::CREATED,
            message: message("image/png", &[0xff, 0xd8]),
            elapsed: Duration::from_millis(42),
        });

        assert_eq!(entry["startedDateTime"], "2025-12-23T09:03:12.042Z");
        assert_eq!(entry["time"], 42.);
        let request = &entry["request"];
        assert_eq!(request["url"], "https://example.com/users?name=O+Hara");
        assert_eq!(request["queryString"][0]["value"], "O Hara");
        assert_eq!(request["postData"]["text"], "{}");
        let response = &entry["response"];
        assert_eq!(response["status"], 201);
        assert_eq!(response["headers"][0]["value"], "image/png");
        assert_eq!(response["content"]["text"], "/9g=");
        assert_eq!(response["content"]["encoding"], "base64");
        assert_eq!(response["content"]["size"], 2);
    }

    #[test]
    fn writes_failures_without_a_response() {
        let entry = entry_of(Outcome::Failed("connection refused".into()));

        assert_eq!(entry["response"]["status"], 0);
        assert_eq!(entry["_error"], "connection refused");
    }

    #[test]
    fn reads_what_it_wrote() {
        let response = || Outcome::Response {
            status: StatusCode::SWITCHING_PROTOCOLS,
            message: message("image/png", &[0xff, 0xd8]),
            elapsed: Duration::from_millis(42),
        };
        let websocket_message = |is_from_app, closes, data: &'static [u8]| WebSocketMessage {
            is_from_app,
            closes,
            data: Bytes::from_static(data),
            at: UNIX_EPOCH + Duration::from_millis(1_766_480_592_043),
        };
        let mut mocked = exchange(response());
        mocked.is_mocked = true;
        mocked.request.body = None;
        mocked.messages.kept = vec![
            websocket_message(true, false, b"hello"),
            websocket_message(false, false, &[0xff]),
            websocket_message(false, true, &[3, 232]),
        ];
        let mut encrypted = exchange(Outcome::Encrypted);
        encrypted.method = Method::CONNECT;
        let mut failed = exchange(Outcome::Failed("connection refused".into()));
        failed.sent_to = Some(Uri::from_static("https://staging.example.com/users"));
        let written = [mocked, encrypted, failed];

        let text = har(written.iter(), |_| "iPhone 17");
        let archive = read_har(text.as_bytes()).unwrap();

        assert_eq!(archive.unread, 0);
        assert_eq!(archive.device_names["A-1"], "iPhone 17");
        // Writing them again leaves nothing out that the first file has.
        assert_eq!(har(archive.exchanges.iter(), |_| "iPhone 17"), text);
        let [mocked, encrypted, failed] = &archive.exchanges[..] else {
            panic!("{} exchanges", archive.exchanges.len());
        };
        assert_eq!(mocked.app, "Shop");
        assert_eq!(mocked.started, written[0].started);
        assert_eq!(mocked.elapsed(), Some(Duration::from_millis(42)));
        assert_eq!(mocked.size(), Some(2));
        assert!(mocked.is_mocked && mocked.request.body.is_none());
        let kept = &mocked.messages.kept;
        assert_eq!(kept[0].data, "hello");
        assert_eq!(kept[0].at, written[0].messages.kept[0].at);
        assert!(kept[0].is_from_app && kept[2].closes && kept[2].data[..] == [3, 232]);
        assert!(encrypted.is_encrypted());
        assert!(matches!(&failed.outcome, Outcome::Failed(error) if error == "connection refused"));
        assert_eq!(failed.sent_to, written[2].sent_to);
    }

    #[test]
    fn keeps_that_a_certificate_was_rejected() {
        let mut rejected = exchange(Outcome::Rejected);
        rejected.method = Method::CONNECT;

        let text = har([&rejected].into_iter(), |_| "iPhone 17");
        let archive = read_har(text.as_bytes()).unwrap();

        assert!(matches!(archive.exchanges[0].outcome, Outcome::Rejected));
    }

    #[test]
    fn reads_the_files_of_other_tools() {
        let entry = json!({
            "startedDateTime": "2025-12-23T12:03:12.042+03:00",
            "time": -1,
            "request": {
                "method": "GET",
                "url": "https://example.com/users",
                "headers": [
                    { "name": ":path", "value": "/users" },
                    { "name": "Accept", "value": "*/*" },
                ],
                "bodySize": 0,
            },
            "response": { "status": 204, "headers": [], "content": { "size": 0 }, "bodySize": 0 },
        });
        let mut wrong = entry.clone();
        wrong["request"]["url"] = json!("about:blank");
        let archive = json!({
            "log": { "creator": { "name": "WebInspector" }, "entries": [entry, wrong] },
        });

        let archive = read_har(archive.to_string().as_bytes()).unwrap();

        assert_eq!(archive.unread, 1);
        let exchange = &archive.exchanges[0];
        assert_eq!(exchange.app, "WebInspector");
        assert_eq!(exchange.request.headers.len(), 1);
        assert_eq!(exchange.request.body.as_deref(), Some(&b""[..]));
        assert_eq!(exchange.size(), Some(0));
        for text in ["", "{}", "[1]"] {
            assert!(read_har(text.as_bytes()).is_err());
        }
    }
}
