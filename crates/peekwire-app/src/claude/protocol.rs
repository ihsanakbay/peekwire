//! What the Model Context Protocol asks of a server that only has tools. It keeps no sessions, so
//! it answers clients of the 2026-07-28 version and those from before it, which still say hello.

use hudsucker::hyper::{HeaderMap, StatusCode};
use serde_json::{Value, json};

const VERSION: &str = "2026-07-28";
/// The versions that begin with `initialize`, latest first.
const OLD_VERSIONS: [&str; 3] = ["2025-11-25", "2025-06-18", "2025-03-26"];
const VERSION_FIELD: &str = "io.modelcontextprotocol/protocolVersion";
const CAPABILITIES_FIELD: &str = "io.modelcontextprotocol/clientCapabilities";
const SERVER_FIELD: &str = "io.modelcontextprotocol/serverInfo";
/// How long clients may keep the list of tools, in milliseconds. It never changes while Peekwire
/// runs.
const KEPT_FOR: u32 = 3_600_000;

const PARSE_ERROR: i32 = -32700;
const INVALID_REQUEST: i32 = -32600;
const UNKNOWN_METHOD: i32 = -32601;
pub const INVALID_PARAMS: i32 = -32602;
const HEADER_MISMATCH: i32 = -32020;
const UNSUPPORTED_VERSION: i32 = -32022;

/// What to do with a message.
pub enum Step {
    Reply(StatusCode, Value),
    /// The message was a notification, which gets no answer.
    Accept,
    /// Run a tool and pass its outcome to [`tool_result`].
    Call {
        id: Value,
        name: String,
        arguments: Value,
    },
}

/// What went wrong with a request, as JSON-RPC numbers it.
struct Refusal {
    status: StatusCode,
    code: i32,
    message: String,
    data: Option<Value>,
}

impl Refusal {
    fn new(status: StatusCode, code: i32, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
            data: None,
        }
    }
}

pub fn read(headers: &HeaderMap, body: &[u8], tools: Value, instructions: &str) -> Step {
    let bad = StatusCode::BAD_REQUEST;
    let Ok(message) = serde_json::from_slice::<Value>(body) else {
        return Step::Reply(bad, error(&Value::Null, PARSE_ERROR, "Not JSON", None));
    };
    let Some(method) = message["method"].as_str() else {
        let error = error(&Value::Null, INVALID_REQUEST, "Not a request", None);
        return Step::Reply(bad, error);
    };
    let id = &message["id"];
    if id.is_null() {
        return Step::Accept;
    }
    let params = &message["params"];
    let is_new = match check_version(headers, method, params) {
        Ok(is_new) => is_new,
        Err(it) => return Step::Reply(it.status, error(id, it.code, &it.message, it.data)),
    };
    let result = match method {
        "initialize" => {
            let asked = params["protocolVersion"].as_str().unwrap_or_default();
            let version = OLD_VERSIONS.iter().find(|it| **it == asked);
            json!({
                "protocolVersion": version.unwrap_or(&OLD_VERSIONS[0]),
                "capabilities": { "tools": {} },
                "serverInfo": server_info(),
                "instructions": instructions,
            })
        }
        "server/discover" => json!({
            "resultType": "complete",
            "supportedVersions": [VERSION],
            "capabilities": { "tools": {} },
            "_meta": { SERVER_FIELD: server_info() },
            "instructions": instructions,
            "ttlMs": KEPT_FOR,
            "cacheScope": "public",
        }),
        "ping" => json!({}),
        "tools/list" if is_new => json!({
            "resultType": "complete",
            "tools": tools,
            "ttlMs": KEPT_FOR,
            "cacheScope": "public",
        }),
        "tools/list" => json!({ "tools": tools }),
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or_default();
            let mut all = tools.as_array().into_iter().flatten();
            if !all.any(|it| it["name"] == name) {
                let message = format!("There is no tool {name}");
                return Step::Reply(bad, error(id, INVALID_PARAMS, &message, None));
            }
            return Step::Call {
                id: id.clone(),
                name: name.to_string(),
                arguments: params["arguments"].clone(),
            };
        }
        _ => {
            let message = format!("There is no method {method}");
            let error = error(id, UNKNOWN_METHOD, &message, None);
            return Step::Reply(StatusCode::NOT_FOUND, error);
        }
    };
    Step::Reply(StatusCode::OK, reply(id, result))
}

/// The answer to the call `id`. Claude reads what went wrong and can try again.
pub fn tool_result(id: &Value, outcome: Result<String, String>) -> Value {
    let is_error = outcome.is_err();
    let text = outcome.unwrap_or_else(|error| error);
    // Clients from before 2026-07-28 leave out the field that they do not know.
    let result = json!({
        "resultType": "complete",
        "content": [{ "type": "text", "text": text }],
        "isError": is_error,
    });
    reply(id, result)
}

/// Whether the client speaks the version without `initialize`, which puts its version into every
/// request.
fn check_version(headers: &HeaderMap, method: &str, params: &Value) -> Result<bool, Refusal> {
    let bad = StatusCode::BAD_REQUEST;
    let header = |name: &str| headers.get(name).and_then(|it| it.to_str().ok());
    let in_header = header("mcp-protocol-version");
    let Some(version) = params["_meta"][VERSION_FIELD].as_str() else {
        let is_old = in_header.is_none_or(|it| OLD_VERSIONS.contains(&it));
        if is_old && method != "server/discover" {
            return Ok(false);
        }
        let message = format!("_meta has no {VERSION_FIELD}");
        return Err(Refusal::new(bad, INVALID_PARAMS, message));
    };
    let mismatch = |name: &str| {
        let message = format!("The header {name} is not what the request says");
        Err(Refusal::new(bad, HEADER_MISMATCH, message))
    };
    if in_header != Some(version) {
        return mismatch("MCP-Protocol-Version");
    }
    if version != VERSION {
        return Err(Refusal {
            data: Some(json!({ "supported": [VERSION], "requested": version })),
            ..Refusal::new(bad, UNSUPPORTED_VERSION, "Unsupported protocol version")
        });
    }
    if !params["_meta"][CAPABILITIES_FIELD].is_object() {
        let message = format!("_meta has no {CAPABILITIES_FIELD}");
        return Err(Refusal::new(bad, INVALID_PARAMS, message));
    }
    if header("mcp-method") != Some(method) {
        return mismatch("Mcp-Method");
    }
    if method == "tools/call" && header("mcp-name") != params["name"].as_str() {
        return mismatch("Mcp-Name");
    }
    Ok(true)
}

fn server_info() -> Value {
    json!({ "name": "peekwire", "version": env!("CARGO_PKG_VERSION") })
}

fn reply(id: &Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn error(id: &Value, code: i32, message: &str, data: Option<Value>) -> Value {
    let mut error = json!({ "code": code, "message": message });
    if let Some(data) = data {
        error["data"] = data;
    }
    json!({ "jsonrpc": "2.0", "id": id, "error": error })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_message(headers: &[(&'static str, &str)], message: &Value) -> Step {
        let headers = headers
            .iter()
            .map(|(name, value)| (name.parse().unwrap(), value.parse().unwrap()));
        let tools = json!([{ "name": "list_mocks" }]);
        read(
            &headers.collect(),
            message.to_string().as_bytes(),
            tools,
            "Hello",
        )
    }

    fn answer(headers: &[(&'static str, &str)], message: Value) -> (u16, Value) {
        match read_message(headers, &message) {
            Step::Reply(status, value) => (status.as_u16(), value),
            _ => panic!("expected an answer to {message}"),
        }
    }

    fn new_request(method: &str, version: &str) -> Value {
        json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": {
            "name": "list_mocks",
            "_meta": { VERSION_FIELD: version, CAPABILITIES_FIELD: {} },
        }})
    }

    #[test]
    fn answers_clients_that_say_hello() {
        let hello = json!({ "jsonrpc": "2.0", "id": 0, "method": "initialize",
            "params": { "protocolVersion": "2025-06-18" } });
        let (status, answered) = answer(&[], hello);
        assert_eq!(status, 200);
        assert_eq!(answered["result"]["protocolVersion"], "2025-06-18");

        let ready = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
        assert!(matches!(read_message(&[], &ready), Step::Accept));

        let headers = [("mcp-protocol-version", "2025-06-18")];
        let list = json!({ "jsonrpc": "2.0", "id": "a", "method": "tools/list" });
        let (_, answered) = answer(&headers, list);
        assert_eq!(answered["id"], "a");
        assert_eq!(answered["result"]["tools"][0]["name"], "list_mocks");

        let call = json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": { "name": "list_mocks", "arguments": {} } });
        assert!(
            matches!(read_message(&headers, &call), Step::Call { name, .. } if name == "list_mocks")
        );
    }

    #[test]
    fn answers_clients_without_a_hello() {
        let headers = [
            ("mcp-protocol-version", VERSION),
            ("mcp-method", "server/discover"),
        ];
        let (status, answered) = answer(&headers, new_request("server/discover", VERSION));
        assert_eq!(status, 200);
        assert_eq!(answered["result"]["supportedVersions"], json!([VERSION]));

        let headers = [
            ("mcp-protocol-version", VERSION),
            ("mcp-method", "tools/call"),
            ("mcp-name", "list_mocks"),
        ];
        let call = new_request("tools/call", VERSION);
        assert!(matches!(read_message(&headers, &call), Step::Call { .. }));
    }

    #[test]
    fn refuses_what_does_not_fit() {
        let code = |headers: &[_], message| {
            let (status, answered) = answer(headers, message);
            (status, answered["error"]["code"].as_i64().unwrap())
        };
        let version = ("mcp-protocol-version", VERSION);
        let list = ("mcp-method", "tools/list");
        let request = |method| new_request(method, VERSION);

        assert_eq!(code(&[list], request("tools/list")), (400, -32020));
        assert_eq!(code(&[version], request("tools/list")), (400, -32020));
        let unnamed = [version, ("mcp-method", "tools/call")];
        assert_eq!(code(&unnamed, request("tools/call")), (400, -32020));
        let future = [("mcp-protocol-version", "2030-01-01"), list];
        assert_eq!(
            code(&future, new_request("tools/list", "2030-01-01")),
            (400, -32022)
        );
        let bare = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" });
        assert_eq!(code(&[version, list], bare), (400, -32602));
        let other = json!({ "jsonrpc": "2.0", "id": 1, "method": "resources/list" });
        assert_eq!(code(&[], other), (404, -32601));
        let tool = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": { "name": "delete_all" } });
        assert_eq!(code(&[], tool), (400, -32602));
    }
}
