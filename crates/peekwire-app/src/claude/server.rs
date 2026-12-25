//! The server that Claude Code connects to.

use std::{
    convert::Infallible,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener},
    os::unix::fs::OpenOptionsExt,
    path::Path,
    pin::pin,
    sync::Arc,
    thread,
};

use anyhow::Context as _;
use http_body_util::{BodyExt, Limited};
use hudsucker::{
    Body,
    futures::future::{BoxFuture, Either, select},
    hyper::{
        Method, Request, Response, StatusCode,
        body::Incoming,
        header::{ALLOW, AUTHORIZATION, CONTENT_TYPE, HeaderValue, ORIGIN},
        server::conn::http1,
        service::service_fn,
    },
    hyper_util::rt::TokioIo,
};
use serde_json::Value;
use tokio::{runtime, sync::oneshot};

use super::{
    protocol::{Step, read, tool_result},
    tools::{INSTRUCTIONS, list},
};

/// The path that MCP clients ask for.
const PATH: &str = "/mcp";
/// A mock with its body is the largest thing that Claude sends.
const MAX_REQUEST: usize = 4 * 1024 * 1024;

/// Runs the tool with this name and these arguments.
pub type Call = dyn Fn(String, Value) -> BoxFuture<'static, Result<String, String>> + Send + Sync;

/// Answers until it is dropped.
pub struct Server {
    addr: SocketAddr,
    token: String,
    _stop: oneshot::Sender<()>,
}

impl Server {
    /// Only takes requests with the token in `token_file`, which it makes if there is none.
    pub fn start(port: u16, token_file: &Path, call: Arc<Call>) -> anyhow::Result<Self> {
        let token = read_token(token_file).context("could not make a token")?;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
        listener.set_nonblocking(true)?;
        let addr = listener.local_addr()?;
        let runtime = runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let (stop, stopped) = oneshot::channel::<()>();
        let expected: Arc<str> = format!("Bearer {token}").into();
        thread::spawn(move || {
            runtime.block_on(async {
                let accepting = pin!(accept(listener, expected, call));
                // Dropping the runtime afterwards closes the open connections.
                if let Either::Left((Err(error), _)) = select(accepting, stopped).await {
                    eprintln!("Claude Code cannot connect any more: {error}");
                }
            });
        });
        Ok(Self {
            addr,
            token,
            _stop: stop,
        })
    }

    /// What the user runs once to let Claude Code know about the server.
    pub fn setup_command(&self) -> String {
        format!(
            "claude mcp add --transport http --scope user peekwire http://{}{PATH} --header \
             \"Authorization: Bearer {}\"",
            self.addr, self.token
        )
    }
}

/// Stays the same between starts, because Claude Code remembers it.
fn read_token(file: &Path) -> anyhow::Result<String> {
    if let Ok(token) = fs::read_to_string(file)
        && !token.trim().is_empty()
    {
        return Ok(token.trim().to_string());
    }
    let mut random = [0; 24];
    File::open("/dev/urandom")?.read_exact(&mut random)?;
    let token: String = random.iter().map(|it| format!("{it:02x}")).collect();
    // For nobody else to read.
    let mut options = OpenOptions::new();
    let options = options.write(true).create(true).truncate(true).mode(0o600);
    options.open(file)?.write_all(token.as_bytes())?;
    Ok(token)
}

async fn accept(listener: TcpListener, expected: Arc<str>, call: Arc<Call>) -> anyhow::Result<()> {
    let listener = tokio::net::TcpListener::from_std(listener)?;
    loop {
        let (stream, _) = listener.accept().await?;
        let (expected, call) = (expected.clone(), call.clone());
        let service = service_fn(move |request| {
            let (expected, call) = (expected.clone(), call.clone());
            async move { Ok::<_, Infallible>(answer(request, &expected, &*call).await) }
        });
        // Fails when the client goes away, which is none of our business.
        let connection = http1::Builder::new().serve_connection(TokioIo::new(stream), service);
        tokio::spawn(async move { drop(connection.await) });
    }
}

async fn answer(request: Request<Incoming>, expected: &str, call: &Call) -> Response<Body> {
    let (parts, body) = request.into_parts();
    // Read even if the request is turned down: closing the connection while the body still arrives
    // can cost the client the answer.
    let body = Limited::new(body, MAX_REQUEST).collect().await;
    // Only web pages have one, and none of them has any business here.
    if parts.headers.contains_key(ORIGIN) {
        return empty(StatusCode::FORBIDDEN);
    }
    let token = parts.headers.get(AUTHORIZATION);
    if token.map(HeaderValue::as_bytes) != Some(expected.as_bytes()) {
        return empty(StatusCode::UNAUTHORIZED);
    }
    if parts.uri.path() != PATH {
        return empty(StatusCode::NOT_FOUND);
    }
    if parts.method != Method::POST {
        let mut response = empty(StatusCode::METHOD_NOT_ALLOWED);
        let allowed = HeaderValue::from_static("POST");
        response.headers_mut().insert(ALLOW, allowed);
        return response;
    }
    let Ok(body) = body else {
        return empty(StatusCode::PAYLOAD_TOO_LARGE);
    };
    let step = read(&parts.headers, &body.to_bytes(), list(), INSTRUCTIONS);
    let (status, reply) = match step {
        Step::Accept => return empty(StatusCode::ACCEPTED),
        Step::Reply(status, reply) => (status, reply),
        Step::Call {
            id,
            name,
            arguments,
        } => {
            let outcome = call(name, arguments).await;
            (StatusCode::OK, tool_result(&id, outcome))
        }
    };
    let mut response = Response::new(Body::from(reply.to_string()));
    *response.status_mut() = status;
    let json = HeaderValue::from_static("application/json");
    response.headers_mut().insert(CONTENT_TYPE, json);
    response
}

fn empty(status: StatusCode) -> Response<Body> {
    let mut response = Response::new(Body::empty());
    *response.status_mut() = status;
    response
}

#[cfg(test)]
mod tests {
    use std::{
        env, net::TcpStream, os::unix::fs::PermissionsExt, path::PathBuf, process, time::Duration,
    };

    use super::*;

    fn token_file(name: &str) -> PathBuf {
        env::temp_dir().join(format!("peekwire-claude-{name}-{}", process::id()))
    }

    fn start(name: &str) -> Server {
        let file = token_file(name);
        let call: Arc<Call> =
            Arc::new(|name, _| Box::pin(async move { Ok(format!("ran {name}")) }));
        let server = Server::start(0, &file, call).unwrap();
        fs::remove_file(file).unwrap();
        server
    }

    fn send(server: &Server, method: &str, headers: &str, body: &str) -> String {
        let mut stream = TcpStream::connect(server.addr).unwrap();
        write!(
            stream,
            "{method} /mcp HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n{headers}\
             Content-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response
    }

    #[test]
    fn runs_tools_only_for_who_knows_the_token() {
        let server = start("token");
        let call =
            r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"list_mocks"}}"#;
        let token = format!("Authorization: Bearer {}\r\n", server.token);

        let response = send(&server, "POST", &token, call);
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        assert!(response.contains("ran list_mocks"), "{response}");
        assert!(response.contains(r#""id":7"#), "{response}");

        for (method, headers, status) in [
            ("POST", String::new(), 401),
            ("POST", "Authorization: Bearer wrong\r\n".into(), 401),
            (
                "POST",
                format!("{token}Origin: https://example.com\r\n"),
                403,
            ),
            ("GET", token.clone(), 405),
        ] {
            let response = send(&server, method, &headers, call);
            assert!(
                response.starts_with(&format!("HTTP/1.1 {status}")),
                "{response}"
            );
            assert!(!response.contains("ran"), "{response}");
        }
        assert!(server.setup_command().contains(&server.token));
    }

    #[test]
    fn keeps_its_token_to_the_user() {
        let file = token_file("kept");

        let token = read_token(&file).unwrap();

        assert_eq!(token.len(), 48);
        assert_eq!(read_token(&file).unwrap(), token);
        let mode = fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        fs::remove_file(file).unwrap();
    }

    #[test]
    fn lets_go_of_its_port_when_it_is_dropped() {
        let server = start("dropped");
        let addr = server.addr;

        drop(server);

        let is_free = (0..100).any(|_| {
            thread::sleep(Duration::from_millis(10));
            TcpListener::bind(addr).is_ok()
        });
        assert!(is_free);
    }
}
