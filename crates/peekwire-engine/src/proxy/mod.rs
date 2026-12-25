//! The intercepting proxy. Knows nothing about the UI: it only reports what it sees as [`Event`]s.

mod breakpoint;
pub mod ca;
mod handler;
mod mock;
mod recording;
mod reroute;
mod slowdown;
mod this_mac;
mod websocket;

use std::{
    net::{Ipv4Addr, SocketAddr, TcpListener},
    path::{Path, PathBuf},
    thread,
    time::Duration,
};

use anyhow::Context;
use hudsucker::{
    Proxy,
    hyper::{HeaderMap, Method, StatusCode, Uri, body::Bytes, header::CONTENT_TYPE},
    hyper_util::{
        client::legacy::{Client as HttpClient, connect::HttpConnector},
        rt::TokioExecutor,
    },
    rustls::crypto::aws_lc_rs,
};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use tokio::{
    runtime::{Handle, Runtime},
    sync::mpsc::{self, UnboundedReceiver},
    task::JoinHandle,
};

pub use breakpoint::{
    Breakpoint, Decision, EditedRequest, EditedResponse, Paused, SharedBreakpoints, StopsAt,
};
pub use mock::{Mock, MockBody, SharedMocks};
pub use reroute::{Reroute, SharedReroutes};
pub use slowdown::{SharedSlowdowns, Slowdown};

pub use handler::{HOST_ADDRESS, PAC_PATH};
pub use this_mac::{THIS_MAC, ThisMac};
pub use websocket::WebSocketMessage;

use ca::SharedAuthority;
use handler::CaptureHandler;
use recording::Recorded;

#[derive(Clone, Debug)]
pub struct Message {
    pub headers: HeaderMap,
    /// The decompressed body, or `None` while it arrives and when it is not recorded.
    pub body: Option<Bytes>,
    /// Whether an event of its own brings the body once all of it has arrived.
    pub is_arriving: bool,
}

impl Message {
    pub fn is_image(&self) -> bool {
        self.headers
            .get(CONTENT_TYPE)
            .is_some_and(|it| it.as_bytes().starts_with(b"image/"))
    }

    pub fn is_json(&self) -> bool {
        self.headers
            .get(CONTENT_TYPE)
            .and_then(|it| it.to_str().ok())
            .is_some_and(|it| it.contains("json"))
    }
}

/// Who sends requests.
#[derive(Clone, Debug, PartialEq)]
pub struct Client {
    pub app: String,
    /// What identifies the simulator that the app runs in, or [`THIS_MAC`].
    pub device: String,
    /// Whether that is an Android emulator.
    pub is_emulator: bool,
}

#[derive(Debug)]
pub enum Event {
    Request {
        id: u64,
        client: Client,
        method: Method,
        uri: Uri,
        message: Message,
    },
    /// An app on this Mac opened a connection that passes through unread.
    Encrypted {
        id: u64,
        client: Client,
        /// The server.
        uri: Uri,
    },
    /// An app closed a connection right after it saw Peekwire's certificate, most likely because it
    /// does not accept it.
    Rejected {
        id: u64,
        client: Client,
        /// The server.
        uri: Uri,
    },
    /// The request's body, or why it broke off.
    RequestBody {
        id: u64,
        body: Recorded,
    },
    /// A breakpoint holds back the request or its response.
    Paused {
        id: u64,
        paused: Paused,
    },
    /// The user edited the request at a breakpoint.
    Changed {
        id: u64,
        request: EditedRequest,
    },
    /// A mock answers the request. The response follows.
    Mocked {
        id: u64,
    },
    /// The request goes to another address than the one it was for.
    Rerouted {
        id: u64,
        uri: Uri,
    },
    Response {
        id: u64,
        status: StatusCode,
        message: Message,
        elapsed: Duration,
    },
    ResponseBody {
        id: u64,
        body: Option<Bytes>,
        elapsed: Duration,
    },
    Failed {
        id: u64,
        error: String,
    },
    /// A message passed through the WebSocket that the response opened.
    WebSocketMessage {
        id: u64,
        message: WebSocketMessage,
    },
}

pub struct RunningProxy {
    pub addr: SocketAddr,
    /// The root certificate that devices have to trust.
    pub ca_cert: PathBuf,
    pub events: UnboundedReceiver<Event>,
    /// The mocks that answer requests. Changes apply from the next request on.
    pub mocks: SharedMocks,
    /// The breakpoints that hold back requests and responses. Changes apply right away.
    pub breakpoints: SharedBreakpoints,
    /// The slowdowns that hold up requests. Changes apply from the next request on.
    pub slowdowns: SharedSlowdowns,
    /// The reroutes that send requests to other servers. Changes apply from the next request on.
    pub reroutes: SharedReroutes,
    pub this_mac: ThisMac,
    pub entrances: Entrances,
}

/// Opens further addresses of the proxy, each for a client that is known beforehand.
#[derive(Clone)]
pub struct Entrances {
    runtime: Handle,
    ca: SharedAuthority,
    connector: HttpsConnector<HttpConnector>,
    handler: CaptureHandler,
}

impl Entrances {
    /// Whatever connects to the entrance counts as `client`.
    pub fn open(&self, client: Client) -> anyhow::Result<Entrance> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        Ok(Entrance {
            addr: listener.local_addr()?,
            task: self.serve(listener, self.handler.for_client(client))?,
        })
    }

    /// Stands in for `server` at `port` of this Mac. The system leaves the proxy out when an app
    /// talks to a server on the Mac itself, so the app has to be told this address instead.
    pub fn stand_in(&self, port: u16, server: Uri) -> anyhow::Result<Entrance> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
        Ok(Entrance {
            addr: listener.local_addr()?,
            task: self.serve(listener, self.handler.for_server(server))?,
        })
    }

    fn serve(
        &self,
        listener: TcpListener,
        handler: CaptureHandler,
    ) -> anyhow::Result<JoinHandle<()>> {
        let _guard = self.runtime.enter();
        listener.set_nonblocking(true)?;
        let proxy = Proxy::builder()
            .with_listener(tokio::net::TcpListener::from_std(listener)?)
            .with_ca(self.ca.clone())
            .with_http_connector(self.connector.clone())
            .with_http_handler(handler)
            .build()?;
        Ok(self.runtime.spawn(async {
            if let Err(error) = proxy.start().await {
                eprintln!("proxy stopped: {error}");
            }
        }))
    }
}

/// Dropping it closes the entrance. Connections that are already open go on.
pub struct Entrance {
    pub addr: SocketAddr,
    task: JoinHandle<()>,
}

impl Drop for Entrance {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// The address without the port when it is the scheme's default, as apps write it.
pub fn address(uri: &Uri) -> String {
    let scheme = uri.scheme_str().unwrap_or("http");
    let port = match (scheme, uri.port_u16()) {
        (_, None) | ("http", Some(80)) | ("https", Some(443)) => String::new(),
        (_, Some(port)) => format!(":{port}"),
    };
    let host = uri.host().unwrap_or_default();
    let path = uri.path_and_query().map_or("", |it| it.as_str());
    format!("{scheme}://{host}{port}{path}")
}

/// Starts the proxy on its own thread and runs it until the process exits.
///
/// `identify_client` names the app at the other end of a connection. Connections it returns
/// `None` for pass through unread.
pub fn start(
    addr: SocketAddr,
    data_dir: &Path,
    identify_client: fn(SocketAddr) -> Option<Client>,
) -> anyhow::Result<RunningProxy> {
    let ca = SharedAuthority::load(data_dir).context("could not load the root certificate")?;
    // Servers with a certificate that the user or a company added to the keychain work too.
    let connector = || {
        let builder = HttpsConnectorBuilder::new()
            .with_provider_and_native_roots(aws_lc_rs::default_provider())
            .context("could not read the certificates that the Mac trusts")?;
        anyhow::Ok(builder.https_or_http().enable_http1())
    };
    // A WebSocket starts as an HTTP/1.1 request, which a connection that speaks HTTP/2 cannot send.
    let websocket_connector = connector()?.build();
    let connector = connector()?.enable_http2().build();

    let listener =
        TcpListener::bind(addr).with_context(|| format!("could not listen on {addr}"))?;
    let addr = listener.local_addr()?;

    let (sender, events) = mpsc::unbounded_channel();
    let mocks = SharedMocks::default();
    let breakpoints = SharedBreakpoints::default();
    let this_mac = ThisMac::default();
    let handler = CaptureHandler::new(
        addr,
        sender,
        mocks.clone(),
        breakpoints.clone(),
        this_mac.clone(),
        HttpClient::builder(TokioExecutor::new())
            .http1_title_case_headers(true)
            .http1_preserve_header_case(true)
            .build(websocket_connector),
        identify_client,
    );
    let slowdowns = handler.slowdowns.clone();
    let reroutes = handler.reroutes.clone();
    let runtime = Runtime::new()?;
    let entrances = Entrances {
        runtime: runtime.handle().clone(),
        ca,
        connector,
        handler: handler.clone(),
    };
    let task = entrances.serve(listener, handler)?;
    thread::Builder::new()
        .name("proxy".into())
        .spawn(move || runtime.block_on(task))?;

    Ok(RunningProxy {
        addr,
        ca_cert: data_dir.join(ca::CERT_FILE),
        events,
        mocks,
        breakpoints,
        slowdowns,
        reroutes,
        this_mac,
        entrances,
    })
}

#[cfg(test)]
mod tests {
    use std::{
        env, fs,
        io::{self, Read, Write},
        iter,
        net::TcpStream,
        process,
        sync::{
            atomic::Ordering,
            mpsc::{Receiver, channel},
        },
        time::Instant,
    };

    use hudsucker::{
        hyper::header::{HeaderName, HeaderValue},
        rustls::{
            ClientConfig, ClientConnection, RootCertStore, Stream,
            pki_types::{CertificateDer, pem::PemObject},
        },
    };

    use super::*;

    /// Answers a single connection with `response` and returns the address to reach it on.
    fn serve_once(response: &'static str) -> SocketAddr {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.read(&mut [0; 4096]).unwrap();
            stream.write_all(response.as_bytes()).unwrap();
        });
        addr
    }

    fn start_proxy(name: &str) -> RunningProxy {
        start_proxy_for(name, |_| {
            Some(Client {
                app: "Shop".into(),
                device: "A-1".into(),
                is_emulator: false,
            })
        })
    }

    fn start_proxy_for(
        name: &str,
        identify_client: fn(SocketAddr) -> Option<Client>,
    ) -> RunningProxy {
        let dir = env::temp_dir().join(format!("peekwire-{name}-{}", process::id()));
        let proxy = start(([127, 0, 0, 1], 0).into(), &dir, identify_client).unwrap();
        fs::remove_dir_all(dir).unwrap();
        proxy
    }

    fn get(proxy: SocketAddr, url: &str) -> String {
        let mut stream = TcpStream::connect(proxy).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        write!(
            stream,
            "GET {url} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response
    }

    #[test]
    fn forwards_and_reports_an_exchange() {
        let upstream =
            serve_once("HTTP/1.1 201 Created\r\nContent-Length: 11\r\n\r\n{\"ok\":true}");
        let mut proxy = start_proxy("exchange");

        let response = get(proxy.addr, &format!("http://{upstream}/users?page=2"));

        assert!(response.starts_with("HTTP/1.1 201 Created"), "{response}");
        assert!(response.ends_with("{\"ok\":true}"), "{response}");
        let Some(Event::Request {
            id,
            client,
            method,
            uri,
            ..
        }) = proxy.events.blocking_recv()
        else {
            panic!("expected a request");
        };
        assert_eq!(client.app, "Shop");
        assert_eq!(method, Method::GET);
        assert_eq!(uri.path_and_query().unwrap(), "/users?page=2");
        let Some(Event::Response {
            id: response_id,
            status,
            message,
            ..
        }) = proxy.events.blocking_recv()
        else {
            panic!("expected a response");
        };
        assert_eq!(response_id, id);
        assert_eq!(status, StatusCode::CREATED);
        assert!(message.is_arriving);
        assert_eq!(next_body(&mut proxy).unwrap(), "{\"ok\":true}");
    }

    #[test]
    fn reaches_this_mac_from_an_emulator() {
        let upstream = serve_once("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
        let dir = env::temp_dir().join(format!("peekwire-emulator-{}", process::id()));
        let android = |_| {
            Some(Client {
                app: "Android".into(),
                device: "Pixel_9".into(),
                is_emulator: true,
            })
        };
        let mut proxy = start(([127, 0, 0, 1], 0).into(), &dir, android).unwrap();
        fs::remove_dir_all(dir).unwrap();

        let url = format!("http://10.0.2.2:{}/users", upstream.port());
        let response = get(proxy.addr, &url);

        assert!(response.ends_with("ok"), "{response}");
        let Some(Event::Request { uri, .. }) = proxy.events.blocking_recv() else {
            panic!("expected a request");
        };
        assert_eq!(uri.to_string(), url);
    }

    #[test]
    fn tells_clients_apart_by_their_entrance() {
        let mut proxy = start_proxy("entrances");
        let open = |device: &str| {
            let client = Client {
                app: "Android".into(),
                device: device.into(),
                is_emulator: true,
            };
            proxy.entrances.open(client).unwrap()
        };
        let (first, second) = (open("Pixel_9"), open("Pixel_Tablet"));

        for (addr, device) in [
            (second.addr, "Pixel_Tablet"),
            (first.addr, "Pixel_9"),
            (proxy.addr, "A-1"),
        ] {
            let upstream = serve_once("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
            let response = get(addr, &format!("http://{upstream}/"));
            assert!(response.ends_with("ok"), "{response}");
            let Some(Event::Request { client, .. }) = proxy.events.blocking_recv() else {
                panic!("expected a request");
            };
            assert_eq!(client.device, device);
            let response = proxy.events.blocking_recv();
            assert!(matches!(response, Some(Event::Response { .. })));
            next_body(&mut proxy);
        }

        let closed = first.addr;
        drop(first);
        let is_closed = (0..100).any(|_| {
            thread::sleep(Duration::from_millis(10));
            TcpStream::connect(closed).is_err()
        });
        assert!(is_closed);
        assert!(TcpStream::connect(second.addr).is_ok());
    }

    #[test]
    fn stands_in_for_a_server() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let server = listener.local_addr().unwrap();
        let mut proxy = start_proxy("stand-in");
        let uri = format!("http://{server}").parse().unwrap();
        let entrance = proxy.entrances.stand_in(0, uri).unwrap();
        let mut app = TcpStream::connect(entrance.addr).unwrap();
        write!(
            app,
            "GET /users?page=2 HTTP/1.1\r\nHost: localhost:9300\r\n\r\n"
        )
        .unwrap();

        let (mut stream, _) = listener.accept().unwrap();
        let mut request = [0; 4096];
        let length = stream.read(&mut request).unwrap();
        let request = String::from_utf8_lossy(&request[..length]).to_lowercase();
        let Some(Event::Request { uri, .. }) = proxy.events.blocking_recv() else {
            panic!("expected a request");
        };

        assert!(
            request.starts_with("get /users?page=2 http/1.1"),
            "{request}"
        );
        assert!(request.contains(&format!("host: {server}")), "{request}");
        assert_eq!(uri.to_string(), format!("http://{server}/users?page=2"));
    }

    /// Opens a tunnel to `server` through the proxy and returns what comes back for `sent`.
    fn tunnel(proxy: SocketAddr, server: SocketAddr, sent: &[u8]) -> Vec<u8> {
        let mut app = TcpStream::connect(proxy).unwrap();
        app.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        write!(app, "CONNECT {server} HTTP/1.1\r\nHost: {server}\r\n\r\n").unwrap();
        let mut answer = Vec::new();
        while !answer.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            app.read_exact(&mut byte).unwrap();
            answer.extend(byte);
        }
        app.write_all(sent).unwrap();
        let mut received = Vec::new();
        app.read_to_end(&mut received).unwrap();
        received
    }

    #[test]
    fn reads_only_the_chosen_apps_on_this_mac() {
        let mut proxy = start_proxy_for("this-mac", |_| {
            Some(Client {
                app: "Shop".into(),
                device: THIS_MAC.into(),
                is_emulator: false,
            })
        });
        let request = b"GET /users HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n";
        let response = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok";
        let ask = |proxy: &mut RunningProxy| {
            let upstream = serve_once(response);
            let received = tunnel(proxy.addr, upstream, request);
            assert!(received.ends_with(b"ok"));
            (upstream, proxy.events.try_recv())
        };

        // Nothing is recorded until the user asks for it.
        let (_, event) = ask(&mut proxy);
        assert!(event.is_err(), "{event:?}");

        proxy.this_mac.is_recorded.store(true, Ordering::Relaxed);
        let (upstream, event) = ask(&mut proxy);
        let Ok(Event::Encrypted { uri, client, .. }) = event else {
            panic!("expected an unread connection, got {event:?}");
        };
        assert_eq!(uri.authority().unwrap().as_str(), upstream.to_string());
        assert_eq!(client.app, "Shop");

        proxy
            .this_mac
            .read_apps
            .write()
            .unwrap()
            .push("Shop".into());
        let (_, event) = ask(&mut proxy);
        let Ok(Event::Request { uri, .. }) = event else {
            panic!("expected a request, got {event:?}");
        };
        assert_eq!(uri.path(), "/users");
    }

    #[test]
    fn reads_only_the_simulators_that_have_the_certificate() {
        let mut proxy = start_proxy("simulators");
        let request = b"GET /users HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n";
        let response = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok";
        let ask = |proxy: &mut RunningProxy| {
            let received = tunnel(proxy.addr, serve_once(response), request);
            assert!(received.ends_with(b"ok"));
            proxy.events.try_recv()
        };
        let trust = |proxy: &RunningProxy, simulators: &[&str]| {
            let simulators = simulators.iter().map(|it| it.to_string()).collect();
            *proxy.this_mac.trusting_simulators.write().unwrap() = Some(simulators);
        };

        // Its apps would not accept the certificate, and could not connect.
        trust(&proxy, &["B-2"]);
        let event = ask(&mut proxy);
        assert!(matches!(event, Ok(Event::Encrypted { .. })), "{event:?}");

        trust(&proxy, &["A-1", "B-2"]);
        let event = ask(&mut proxy);
        assert!(matches!(event, Ok(Event::Request { .. })), "{event:?}");
    }

    /// Opens a tunnel to `https://example.com`, asks for `sent` in it and closes it. The app trusts
    /// `root` only.
    fn ask_encrypted(
        proxy: SocketAddr,
        root: Option<CertificateDer<'static>>,
        sent: &[u8],
    ) -> io::Result<()> {
        let mut stream = TcpStream::connect(proxy)?;
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        write!(
            stream,
            "CONNECT example.com:443 HTTP/1.1\r\nHost: example.com\r\n\r\n"
        )?;
        let mut answer = Vec::new();
        while !answer.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            stream.read_exact(&mut byte)?;
            answer.extend(byte);
        }
        let mut roots = RootCertStore::empty();
        roots.add_parsable_certificates(root);
        let config = ClientConfig::builder_with_provider(aws_lc_rs::default_provider().into())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let name = "example.com".try_into().unwrap();
        let mut connection = ClientConnection::new(config.into(), name).unwrap();
        while connection.is_handshaking() {
            connection.complete_io(&mut stream)?;
        }
        if !sent.is_empty() {
            let mut stream = Stream::new(&mut connection, &mut stream);
            stream.write_all(sent)?;
            stream.read_exact(&mut [0])?;
        }
        Ok(())
    }

    #[test]
    fn reports_apps_that_do_not_accept_the_certificate() {
        let dir = env::temp_dir().join(format!("peekwire-rejected-{}", process::id()));
        let shop = |_| {
            Some(Client {
                app: "Shop".into(),
                device: "A-1".into(),
                is_emulator: false,
            })
        };
        let mut proxy = start(([127, 0, 0, 1], 0).into(), &dir, shop).unwrap();
        let root = CertificateDer::from_pem_file(&proxy.ca_cert).unwrap();
        fs::remove_dir_all(dir).unwrap();
        let expect_rejected = |proxy: &mut RunningProxy| {
            let event = proxy.events.blocking_recv();
            let Some(Event::Rejected { client, uri, .. }) = event else {
                panic!("expected a rejected certificate, got {event:?}");
            };
            assert_eq!(client.app, "Shop");
            assert_eq!(uri.host(), Some("example.com"));
        };

        assert!(ask_encrypted(proxy.addr, None, b"").is_err());
        expect_rejected(&mut proxy);

        // Some apps only look at the certificate once the connection is open.
        ask_encrypted(proxy.addr, Some(root.clone()), b"").unwrap();
        expect_rejected(&mut proxy);

        // An unencrypted connection has no certificate to reject.
        tunnel(proxy.addr, serve_once(""), b"\0\0\0\0");

        let mut mock = Mock::new(Method::GET, "https://example.com/users");
        mock.body = MockBody::Text("[]".into());
        proxy.mocks.write().unwrap().push(mock);
        let request = b"GET /users HTTP/1.1\r\nHost: example.com\r\nConnection: close\r\n\r\n";
        ask_encrypted(proxy.addr, Some(root), request).unwrap();
        let event = proxy.events.blocking_recv();
        assert!(matches!(event, Some(Event::Request { .. })), "{event:?}");
        thread::sleep(Duration::from_millis(200));
        while let Ok(event) = proxy.events.try_recv() {
            assert!(!matches!(event, Event::Rejected { .. }), "{event:?}");
        }
    }

    #[test]
    fn answers_with_a_mock_without_the_server() {
        let mut proxy = start_proxy("mock");
        let mut headers = HeaderMap::new();
        headers.insert("content-length", "999".parse().unwrap());
        headers.insert("x-mock", "yes".parse().unwrap());
        proxy.mocks.write().unwrap().push(Mock {
            status: StatusCode::IM_A_TEAPOT,
            headers,
            body: MockBody::Text("short".into()),
            ..Mock::new(Method::GET, "http://unreachable.invalid/users")
        });

        let response = get(proxy.addr, "http://unreachable.invalid/users?page=2").to_lowercase();

        assert!(response.starts_with("http/1.1 418"), "{response}");
        assert!(response.contains("x-mock: yes"), "{response}");
        assert!(response.contains("content-length: 5"), "{response}");
        assert!(response.ends_with("short"), "{response}");
        assert!(matches!(
            proxy.events.blocking_recv(),
            Some(Event::Request { .. })
        ));
        assert!(matches!(
            proxy.events.blocking_recv(),
            Some(Event::Mocked { .. })
        ));
        let Some(Event::Response {
            status, message, ..
        }) = proxy.events.blocking_recv()
        else {
            panic!("expected a response");
        };
        assert_eq!(status, StatusCode::IM_A_TEAPOT);
        assert_eq!(message.body.unwrap(), "short");
    }

    #[test]
    fn a_mock_reads_its_file_for_every_request() {
        let mut proxy = start_proxy("mock-file");
        let url = "http://unreachable.invalid/users";
        let file = env::temp_dir().join(format!("peekwire-body-{}", process::id()));
        proxy.mocks.write().unwrap().push(Mock {
            body: MockBody::File(file.clone()),
            ..Mock::new(Method::GET, url)
        });

        for content in ["first", "second"] {
            fs::write(&file, content).unwrap();
            let response = get(proxy.addr, url);
            assert!(response.ends_with(content), "{response}");
        }
        fs::remove_file(file).unwrap();
        let response = get(proxy.addr, url);

        assert!(response.starts_with("HTTP/1.1 502"), "{response}");
        let failed = iter::from_fn(|| proxy.events.blocking_recv())
            .find(|it| matches!(it, Event::Failed { .. }));
        let Some(Event::Failed { error, .. }) = failed else {
            panic!("expected a failure");
        };
        assert!(error.contains("the mock's file"), "{error}");
    }

    #[test]
    fn a_mock_that_hangs_leaves_the_app_waiting() {
        let mut proxy = start_proxy("mock-hangs");
        proxy.mocks.write().unwrap().push(Mock {
            hangs: true,
            ..Mock::new(Method::GET, "http://unreachable.invalid/users")
        });
        let mut stream = TcpStream::connect(proxy.addr).unwrap();
        let timeout = Duration::from_millis(300);
        stream.set_read_timeout(Some(timeout)).unwrap();
        write!(
            stream,
            "GET http://unreachable.invalid/users HTTP/1.1\r\nHost: localhost\r\n\r\n"
        )
        .unwrap();

        assert!(stream.read(&mut [0; 16]).is_err());
        assert!(matches!(proxy.events.try_recv(), Ok(Event::Request { .. })));
        assert!(matches!(proxy.events.try_recv(), Ok(Event::Mocked { .. })));
        assert!(proxy.events.try_recv().is_err());

        drop(stream);
        let event = proxy.events.blocking_recv();
        assert!(matches!(event, Some(Event::Failed { .. })), "{event:?}");
    }

    #[test]
    fn sends_a_request_to_another_server() {
        let staging = echo_once();
        let mut proxy = start_proxy("reroute");
        proxy.reroutes.write().unwrap().push(Reroute {
            is_on: true,
            from: "http://production.invalid/v1".into(),
            to: format!("http://{staging}/api"),
        });

        let response = get(proxy.addr, "http://production.invalid/v1/users?page=2");

        let response = response.to_lowercase();
        assert!(response.contains("get /api/users?page=2 "), "{response}");
        assert!(response.contains(&format!("host: {staging}")), "{response}");
        let Some(Event::Request { uri, .. }) = proxy.events.blocking_recv() else {
            panic!("expected a request");
        };
        assert_eq!(uri.host(), Some("production.invalid"));
        let Some(Event::Rerouted { uri, .. }) = proxy.events.blocking_recv() else {
            panic!("expected a reroute");
        };
        assert_eq!(
            uri.to_string(),
            format!("http://{staging}/api/users?page=2")
        );
    }

    #[test]
    fn passes_other_clients_through_unreported() {
        let upstream = serve_once("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
        let dir = env::temp_dir().join(format!("peekwire-other-{}", process::id()));
        let mut proxy = start(([127, 0, 0, 1], 0).into(), &dir, |_| None).unwrap();
        fs::remove_dir_all(dir).unwrap();

        let response = get(proxy.addr, &format!("http://{upstream}/"));

        assert!(response.ends_with("ok"), "{response}");
        assert!(proxy.events.try_recv().is_err());
    }

    #[test]
    fn reports_an_unreachable_server() {
        let closed = TcpListener::bind(("127.0.0.1", 0))
            .unwrap()
            .local_addr()
            .unwrap();
        let mut proxy = start_proxy("unreachable");

        let response = get(proxy.addr, &format!("http://{closed}/"));

        assert!(response.starts_with("HTTP/1.1 502"), "{response}");
        assert!(matches!(
            proxy.events.blocking_recv(),
            Some(Event::Request { .. })
        ));
        assert!(matches!(
            proxy.events.blocking_recv(),
            Some(Event::Failed { .. })
        ));
    }

    /// Sends back the request it gets, as the body of the response.
    fn echo_once() -> SocketAddr {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0; 4096];
            let length = stream.read(&mut request).unwrap();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n\r\n"
            )
            .unwrap();
            stream.write_all(&request[..length]).unwrap();
        });
        addr
    }

    fn stop_at(proxy: &RunningProxy, stops_at: StopsAt) {
        proxy.breakpoints.write().unwrap().push(Breakpoint {
            is_on: true,
            method: Method::GET,
            url: "http://*".into(),
            stops_at,
        });
    }

    /// Waits for the breakpoint and skips what comes before it.
    fn next_paused(proxy: &mut RunningProxy) -> Paused {
        loop {
            if let Event::Paused { paused, .. } = proxy.events.blocking_recv().unwrap() {
                return paused;
            }
        }
    }

    fn header(name: &'static str, value: &'static str) -> HeaderMap {
        HeaderMap::from_iter([(
            HeaderName::from_static(name),
            HeaderValue::from_static(value),
        )])
    }

    #[test]
    fn sends_a_request_as_it_was_edited() {
        let upstream = echo_once();
        let mut proxy = start_proxy("edit-request");
        stop_at(&proxy, StopsAt::Request);
        let addr = proxy.addr;
        let app = thread::spawn(move || get(addr, "http://unreachable.invalid/users"));

        let Paused::Request(sender) = next_paused(&mut proxy) else {
            panic!("expected a request");
        };
        let edited = EditedRequest {
            method: Method::POST,
            uri: format!("http://{upstream}/people").parse().unwrap(),
            message: Message {
                headers: header("x-edited", "yes"),
                body: Some("hello".into()),
                is_arriving: false,
            },
        };
        assert!(sender.send(Decision::Change(edited)).is_ok());

        let response = app.join().unwrap().to_lowercase();
        assert!(response.contains("post /people http/1.1"), "{response}");
        assert!(response.contains("x-edited: yes"), "{response}");
        assert!(
            response.contains(&format!("host: {upstream}")),
            "{response}"
        );
        assert!(response.contains("content-length: 5"), "{response}");
        assert!(response.ends_with("hello"), "{response}");
        let Some(Event::Changed { request, .. }) = proxy.events.blocking_recv() else {
            panic!("expected the change");
        };
        assert_eq!(request.uri.path(), "/people");
        assert_eq!(request.message.body.unwrap(), "hello");
        assert!(matches!(
            proxy.events.blocking_recv(),
            Some(Event::Response { .. })
        ));
    }

    #[test]
    fn answers_with_a_response_as_it_was_edited() {
        let upstream = serve_once("HTTP/1.1 200 OK\r\nContent-Length: 2\r\nX-Old: 1\r\n\r\nok");
        let mut proxy = start_proxy("edit-response");
        stop_at(&proxy, StopsAt::Response);
        let addr = proxy.addr;
        let app = thread::spawn(move || get(addr, &format!("http://{upstream}/")));

        let Paused::Response {
            status,
            message,
            sender,
        } = next_paused(&mut proxy)
        else {
            panic!("expected a response");
        };
        assert_eq!(status, StatusCode::OK);
        assert_eq!(message.body.unwrap(), "ok");
        let edited = EditedResponse {
            status: StatusCode::NOT_FOUND,
            message: Message {
                headers: header("x-new", "2"),
                body: Some("changed".into()),
                is_arriving: false,
            },
        };
        assert!(sender.send(Decision::Change(edited)).is_ok());

        let response = app.join().unwrap().to_lowercase();
        assert!(response.starts_with("http/1.1 404"), "{response}");
        assert!(response.contains("x-new: 2"), "{response}");
        assert!(!response.contains("x-old"), "{response}");
        assert!(response.contains("content-length: 7"), "{response}");
        assert!(response.ends_with("changed"), "{response}");
    }

    #[test]
    fn asks_for_the_whole_response_when_a_breakpoint_stops_it() {
        let mut proxy = start_proxy("whole-response");
        let addr = proxy.addr;
        let ask = move || {
            let mut app = TcpStream::connect(addr).unwrap();
            app.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            write!(
                app,
                "GET http://{}/ HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\
                 If-None-Match: \"1\"\r\nIf-Modified-Since: Thu, 24 Dec 2026 06:00:00 GMT\r\n\r\n",
                echo_once()
            )
            .unwrap();
            let mut response = String::new();
            app.read_to_string(&mut response).unwrap();
            response.to_lowercase()
        };

        let response = ask();
        assert!(response.contains("if-none-match"), "{response}");
        assert!(response.contains("if-modified-since"), "{response}");

        stop_at(&proxy, StopsAt::Response);
        let app = thread::spawn(ask);
        drop(next_paused(&mut proxy));
        let response = app.join().unwrap();
        assert!(response.contains("get / http/1.1"), "{response}");
        assert!(!response.contains("if-none-match"), "{response}");
        assert!(!response.contains("if-modified-since"), "{response}");
    }

    #[test]
    fn keeps_the_body_that_was_not_edited() {
        let upstream = serve_once("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok");
        let mut proxy = start_proxy("keep-body");
        stop_at(&proxy, StopsAt::Both);
        let addr = proxy.addr;
        let app = thread::spawn(move || get(addr, &format!("http://{upstream}/")));

        // Without a decision the request goes on unchanged.
        drop(next_paused(&mut proxy));
        let Paused::Response { status, sender, .. } = next_paused(&mut proxy) else {
            panic!("expected a response");
        };
        let edited = EditedResponse {
            status,
            message: Message {
                headers: header("x-new", "2"),
                body: None,
                is_arriving: false,
            },
        };
        assert!(sender.send(Decision::Change(edited)).is_ok());

        let response = app.join().unwrap().to_lowercase();
        assert!(response.contains("x-new: 2"), "{response}");
        assert!(response.contains("content-length: 2"), "{response}");
        assert!(response.ends_with("ok"), "{response}");
        let Some(Event::Response { message, .. }) = proxy.events.blocking_recv() else {
            panic!("expected a response");
        };
        assert_eq!(message.body.unwrap(), "ok");
    }

    #[test]
    fn aborts_at_a_breakpoint() {
        let mut proxy = start_proxy("abort");
        stop_at(&proxy, StopsAt::Request);
        let addr = proxy.addr;
        let app = thread::spawn(move || get(addr, "http://unreachable.invalid/"));

        let Paused::Request(sender) = next_paused(&mut proxy) else {
            panic!("expected a request");
        };
        assert!(sender.send(Decision::Abort).is_ok());

        let response = app.join().unwrap();
        assert!(response.starts_with("HTTP/1.1 502"), "{response}");
        assert!(matches!(
            proxy.events.blocking_recv(),
            Some(Event::Failed { .. })
        ));
    }

    fn slow_down(proxy: &RunningProxy, speed: Option<u32>, cuts: bool) {
        proxy.slowdowns.write().unwrap().push(Slowdown {
            is_on: true,
            url: "http://*".into(),
            delay: Duration::from_millis(300),
            speed,
            cuts,
        });
    }

    #[test]
    fn slows_down_a_response() {
        let upstream = serve_once("HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello");
        let mut proxy = start_proxy("slow");
        // 125 bytes per second, so 5 bytes take 40 milliseconds.
        slow_down(&proxy, Some(1), false);
        let started = Instant::now();

        let response = get(proxy.addr, &format!("http://{upstream}/"));

        assert!(response.ends_with("\r\n\r\nhello"), "{response}");
        assert!(started.elapsed() >= Duration::from_millis(300));
        assert_eq!(next_status(&mut proxy), StatusCode::OK);
        let Some(Event::ResponseBody { body, elapsed, .. }) = proxy.events.blocking_recv() else {
            panic!("expected the body of the response");
        };
        assert_eq!(body.unwrap(), "hello");
        assert!(elapsed >= Duration::from_millis(340), "{elapsed:?}");
    }

    #[test]
    fn cuts_the_connection_without_a_response() {
        let mut proxy = start_proxy("cut");
        slow_down(&proxy, None, true);
        let started = Instant::now();

        let response = get(proxy.addr, "http://unreachable.invalid/");

        assert_eq!(response, "");
        assert!(started.elapsed() >= Duration::from_millis(300));
        assert!(matches!(
            proxy.events.blocking_recv(),
            Some(Event::Request { .. })
        ));
        assert!(matches!(
            proxy.events.blocking_recv(),
            Some(Event::Failed { .. })
        ));
    }

    #[test]
    fn notices_that_the_app_stopped_waiting() {
        let mut proxy = start_proxy("give-up");
        stop_at(&proxy, StopsAt::Request);
        let mut app = TcpStream::connect(proxy.addr).unwrap();
        write!(
            app,
            "GET http://unreachable.invalid/ HTTP/1.1\r\nHost: a\r\n\r\n"
        )
        .unwrap();

        let paused = next_paused(&mut proxy);
        drop(app);

        let Some(Event::Failed { error, .. }) = proxy.events.blocking_recv() else {
            panic!("expected a failure");
        };
        assert_eq!(error, "The app stopped waiting");
        drop(paused);
    }

    #[test]
    fn notices_that_the_app_did_not_wait_for_the_server() {
        let (_rest, parts) = channel();
        let upstream = serve_slowly("", parts);
        let mut proxy = start_proxy("cancel");
        let mut app = TcpStream::connect(proxy.addr).unwrap();
        write!(app, "GET http://{upstream}/ HTTP/1.1\r\nHost: a\r\n\r\n").unwrap();
        assert!(matches!(
            proxy.events.blocking_recv(),
            Some(Event::Request { .. })
        ));

        drop(app);

        let Some(Event::Failed { error, .. }) = proxy.events.blocking_recv() else {
            panic!("expected a failure");
        };
        assert_eq!(error, "The app stopped waiting");
    }

    #[test]
    fn asks_for_websocket_messages_without_compression() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let proxy = start_proxy("websocket");
        let mut app = TcpStream::connect(proxy.addr).unwrap();
        write!(
            app,
            "GET http://{0}/ HTTP/1.1\r\nHost: {0}\r\nConnection: Upgrade\r\n\
             Upgrade: websocket\r\nSec-WebSocket-Version: 13\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
             Sec-WebSocket-Extensions: permessage-deflate\r\n\r\n",
            listener.local_addr().unwrap()
        )
        .unwrap();

        let (mut server, _) = listener.accept().unwrap();
        let mut request = [0; 4096];
        let length = server.read(&mut request).unwrap();
        let request = String::from_utf8_lossy(&request[..length]).to_lowercase();
        assert!(request.contains("sec-websocket-key"), "{request}");
        assert!(!request.contains("extensions"), "{request}");
    }

    /// Asks for an upgrade to a WebSocket at `server` that speaks `chat` and returns the connection.
    fn ask_for_websocket(proxy: SocketAddr, server: SocketAddr) -> TcpStream {
        let mut app = TcpStream::connect(proxy).unwrap();
        app.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        write!(
            app,
            "GET http://{server}/ HTTP/1.1\r\nHost: {server}\r\nConnection: Upgrade\r\n\
             Upgrade: websocket\r\nSec-WebSocket-Version: 13\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Protocol: chat\r\n\r\n"
        )
        .unwrap();
        app
    }

    #[test]
    fn passes_on_how_the_server_answers_a_websocket() {
        let (rest, parts) = channel();
        let upstream = serve_slowly(
            "HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\
             Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n\
             Sec-WebSocket-Protocol: chat\r\n\r\n",
            parts,
        );
        let proxy = start_proxy("websocket-protocol");
        let mut app = ask_for_websocket(proxy.addr, upstream);
        rest.send(b"\x81\x05hello".to_vec()).unwrap();
        drop(rest);

        let mut response = Vec::new();
        app.read_to_end(&mut response).unwrap();
        let response = String::from_utf8_lossy(&response).to_lowercase();
        assert!(response.starts_with("http/1.1 101"), "{response}");
        let protocol = "sec-websocket-protocol: chat";
        assert_eq!(response.matches(protocol).count(), 1, "{response}");
        assert!(response.ends_with("hello"), "{response}");
    }

    #[test]
    fn records_the_messages_of_a_websocket() {
        let (rest, parts) = channel();
        let upstream = serve_slowly(
            "HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\
             Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n\r\n",
            parts,
        );
        let mut proxy = start_proxy("websocket-messages");
        let mut app = ask_for_websocket(proxy.addr, upstream);
        assert!(matches!(
            proxy.events.blocking_recv(),
            Some(Event::Request { .. })
        ));
        let Some(Event::Response { status, .. }) = proxy.events.blocking_recv() else {
            panic!("expected a response");
        };
        assert_eq!(status, StatusCode::SWITCHING_PROTOCOLS);
        let mut message = || match proxy.events.blocking_recv() {
            Some(Event::WebSocketMessage { message, .. }) => message,
            event => panic!("expected a message, not {event:?}"),
        };
        rest.send(b"\x81\x05hello".to_vec()).unwrap();
        let from_server = message();
        app.write_all(b"\x81\x85\x37\xfa\x21\x3d\x7f\x9f\x4d\x51\x58")
            .unwrap();
        let from_app = message();

        assert!(!from_server.is_from_app);
        assert_eq!(from_server.data, "hello");
        assert!(from_app.is_from_app);
        assert_eq!(from_app.data, "Hello");
    }

    #[test]
    fn reports_how_a_server_refuses_a_websocket_in_a_tunnel() {
        let upstream = serve_once(
            "HTTP/1.1 301 Moved Permanently\r\nLocation: https://example.com/\r\n\
             Content-Length: 0\r\n\r\n",
        );
        let mut proxy = start_proxy("websocket-tunnel");
        let request = format!(
            "GET / HTTP/1.1\r\nHost: {upstream}\r\nConnection: Upgrade\r\n\
             Upgrade: websocket\r\nSec-WebSocket-Version: 13\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
        );
        let (addr, sent) = (proxy.addr, request.into_bytes());
        thread::spawn(move || tunnel(addr, upstream, &sent));

        assert!(matches!(
            proxy.events.blocking_recv(),
            Some(Event::Request { .. })
        ));
        let event = proxy.events.blocking_recv();
        let Some(Event::Response { status, .. }) = event else {
            panic!("expected a response, not {event:?}");
        };
        assert_eq!(status, StatusCode::MOVED_PERMANENTLY);
    }

    #[test]
    fn passes_on_that_a_server_refuses_a_websocket() {
        let upstream = serve_once("HTTP/1.1 401 Unauthorized\r\nContent-Length: 2\r\n\r\nno");
        let proxy = start_proxy("websocket-refused");
        let mut app = ask_for_websocket(proxy.addr, upstream);

        let mut response = [0; 12];
        app.read_exact(&mut response).unwrap();
        assert_eq!(&response, b"HTTP/1.1 401");
    }

    /// Sends the start of a response, and then what `rest` hands over until it is closed.
    fn serve_slowly(start: &'static str, rest: Receiver<Vec<u8>>) -> SocketAddr {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.read(&mut [0; 4096]).unwrap();
            stream.write_all(start.as_bytes()).unwrap();
            for part in rest {
                stream.write_all(&part).unwrap();
            }
        });
        addr
    }

    /// Opens `url` and reads until `text` has arrived.
    fn read_until(proxy: SocketAddr, url: &str, text: &str) -> TcpStream {
        let mut app = TcpStream::connect(proxy).unwrap();
        app.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        write!(
            app,
            "GET {url} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
        )
        .unwrap();
        let mut received = Vec::new();
        while !String::from_utf8_lossy(&received).contains(text) {
            let mut part = [0; 4096];
            let length = app.read(&mut part).expect("the start should not wait");
            assert!(length > 0, "the response ended early");
            received.extend_from_slice(&part[..length]);
        }
        app
    }

    /// Skips the request and returns the status of the response.
    fn next_status(proxy: &mut RunningProxy) -> StatusCode {
        assert!(matches!(
            proxy.events.blocking_recv(),
            Some(Event::Request { .. })
        ));
        match proxy.events.blocking_recv() {
            Some(Event::Response { status, .. }) => status,
            other => panic!("expected a response, not {other:?}"),
        }
    }

    /// Returns the body of the response.
    fn next_body(proxy: &mut RunningProxy) -> Option<Bytes> {
        match proxy.events.blocking_recv() {
            Some(Event::ResponseBody { body, .. }) => body,
            other => panic!("expected the body of a response, not {other:?}"),
        }
    }

    #[test]
    fn passes_on_a_response_while_it_arrives() {
        let (rest, parts) = channel();
        let upstream = serve_slowly("HTTP/1.1 200 OK\r\n\r\nfirst ", parts);
        let mut proxy = start_proxy("stream");

        let mut app = read_until(proxy.addr, &format!("http://{upstream}/"), "first ");
        // The window shows it before the rest arrives.
        assert_eq!(next_status(&mut proxy), StatusCode::OK);
        assert!(proxy.events.try_recv().is_err());
        rest.send(b"second".to_vec()).unwrap();
        drop(rest);

        let mut end = String::new();
        app.read_to_string(&mut end).unwrap();
        assert!(end.contains("second"), "{end}");
        assert_eq!(next_body(&mut proxy).unwrap(), "first second");
    }

    #[test]
    fn records_an_event_stream_while_it_passes() {
        let (rest, parts) = channel();
        let start = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\ndata: 1\n\n";
        let upstream = serve_slowly(start, parts);
        let mut proxy = start_proxy("events");

        let mut app = read_until(proxy.addr, &format!("http://{upstream}/"), "data: 1");
        assert_eq!(next_status(&mut proxy), StatusCode::OK);
        rest.send(b"data: 2\n\n".to_vec()).unwrap();
        drop(rest);

        app.read_to_end(&mut Vec::new()).unwrap();
        assert_eq!(next_body(&mut proxy).unwrap(), "data: 1\n\ndata: 2\n\n");
    }

    #[test]
    fn reports_what_arrived_before_the_app_stopped_reading() {
        let (_rest, parts) = channel();
        let upstream = serve_slowly("HTTP/1.1 200 OK\r\n\r\nfirst ", parts);
        let mut proxy = start_proxy("stop-reading");

        drop(read_until(
            proxy.addr,
            &format!("http://{upstream}/"),
            "first ",
        ));

        next_status(&mut proxy);
        assert_eq!(next_body(&mut proxy).unwrap(), "first ");
    }

    #[test]
    fn does_not_keep_a_large_body_of_unknown_length() {
        let (rest, parts) = channel();
        let upstream = serve_slowly("HTTP/1.1 200 OK\r\n\r\n", parts);
        let mut proxy = start_proxy("large");
        rest.send(vec![b'a'; 11 * 1024 * 1024]).unwrap();
        drop(rest);

        let response = get(proxy.addr, &format!("http://{upstream}/"));

        assert!(response.matches('a').count() >= 11 * 1024 * 1024);
        next_status(&mut proxy);
        assert_eq!(next_body(&mut proxy), None);
    }

    #[test]
    fn does_not_keep_a_body_that_unpacks_to_a_large_one() {
        let (rest, parts) = channel();
        let upstream = serve_slowly("HTTP/1.1 200 OK\r\nContent-Encoding: zstd\r\n\r\n", parts);
        let mut proxy = start_proxy("unpacked");
        // The start of a zstd frame, then blocks that each stand for 128 KB of zeros: three bytes
        // for the size and the kind of the block, and one that it repeats.
        let block = (128_u32 << 10 << 3 | 1 << 1).to_le_bytes();
        let mut packed = vec![0x28, 0xb5, 0x2f, 0xfd, 0, 0x38];
        packed.extend(block.repeat(11 * 8));
        packed.extend([1, 0, 0]);
        rest.send(packed).unwrap();
        drop(rest);

        let mut app = read_until(proxy.addr, &format!("http://{upstream}/"), "\r\n\r\n");
        app.read_to_end(&mut Vec::new()).unwrap();

        next_status(&mut proxy);
        assert_eq!(next_body(&mut proxy), None);
    }

    #[test]
    fn stops_a_large_body_of_unknown_length_without_keeping_it() {
        let (rest, parts) = channel();
        let upstream = serve_slowly("HTTP/1.1 200 OK\r\n\r\n", parts);
        let mut proxy = start_proxy("large-paused");
        stop_at(&proxy, StopsAt::Response);
        rest.send(vec![b'a'; 11 * 1024 * 1024]).unwrap();
        let addr = proxy.addr;
        let app = thread::spawn(move || get(addr, &format!("http://{upstream}/")));

        // It does not wait for the end, which is still to come.
        let Paused::Response {
            message, sender, ..
        } = next_paused(&mut proxy)
        else {
            panic!("expected a response");
        };
        assert_eq!(message.body, None);
        drop(sender);
        rest.send(b"the end".to_vec()).unwrap();
        drop(rest);

        let response = app.join().unwrap();
        assert!(response.matches('a').count() >= 11 * 1024 * 1024);
        assert!(response.contains("the end"));
    }

    #[test]
    fn reports_a_response_that_breaks_off() {
        let upstream = serve_once("HTTP/1.1 200 OK\r\nContent-Length: 11\r\n\r\nhalf");
        let mut proxy = start_proxy("break-off");

        let mut app = read_until(proxy.addr, &format!("http://{upstream}/"), "half");
        // The app notices too.
        let _ = app.read_to_end(&mut Vec::new());

        next_status(&mut proxy);
        assert!(matches!(
            proxy.events.blocking_recv(),
            Some(Event::Failed { .. })
        ));
    }

    /// Starts to send a body of eleven bytes to `url`.
    fn start_upload(proxy: SocketAddr, url: &str) -> TcpStream {
        let mut app = TcpStream::connect(proxy).unwrap();
        app.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        write!(
            app,
            "POST {url} HTTP/1.1\r\nHost: a\r\nContent-Length: 11\r\n\r\nfirst "
        )
        .unwrap();
        app
    }

    /// Skips other events and returns the body of the request.
    fn next_request_body(proxy: &mut RunningProxy) -> Recorded {
        loop {
            if let Event::RequestBody { body, .. } = proxy.events.blocking_recv().unwrap() {
                return body;
            }
        }
    }

    #[test]
    fn passes_on_a_request_while_it_arrives() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let mut proxy = start_proxy("upload");
        let url = format!("http://{}/", listener.local_addr().unwrap());

        let mut app = start_upload(proxy.addr, &url);
        let (mut server, _) = listener.accept().unwrap();
        server
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut received = Vec::new();
        while !received.ends_with(b"first ") {
            let mut part = [0; 4096];
            let length = server.read(&mut part).expect("the start should not wait");
            received.extend_from_slice(&part[..length]);
        }
        let Some(Event::Request { message, .. }) = proxy.events.blocking_recv() else {
            panic!("expected a request");
        };
        assert!(message.is_arriving);
        assert!(proxy.events.try_recv().is_err());

        app.write_all(b"again").unwrap();
        server.read_exact(&mut [0; 5]).unwrap();
        assert_eq!(
            next_request_body(&mut proxy).unwrap().unwrap(),
            "first again"
        );
    }

    #[test]
    fn records_a_request_that_no_server_reads() {
        let closed = TcpListener::bind(("127.0.0.1", 0))
            .unwrap()
            .local_addr()
            .unwrap();
        let mut proxy = start_proxy("unread-upload");

        let mut app = start_upload(proxy.addr, &format!("http://{closed}/"));
        app.write_all(b"again").unwrap();

        assert_eq!(
            next_request_body(&mut proxy).unwrap().unwrap(),
            "first again"
        );
    }

    #[test]
    fn records_a_request_that_ends_after_the_response() {
        let closed = TcpListener::bind(("127.0.0.1", 0))
            .unwrap()
            .local_addr()
            .unwrap();
        let mut proxy = start_proxy("late-upload");

        let mut app = start_upload(proxy.addr, &format!("http://{closed}/"));
        let mut response = [0; 12];
        app.read_exact(&mut response).unwrap();
        assert_eq!(&response, b"HTTP/1.1 502");
        app.write_all(b"again").unwrap();

        assert_eq!(
            next_request_body(&mut proxy).unwrap().unwrap(),
            "first again"
        );
    }

    #[test]
    fn reports_a_request_that_breaks_off() {
        let (_rest, parts) = channel();
        let upstream = serve_slowly("", parts);
        let mut proxy = start_proxy("broken-upload");

        drop(start_upload(proxy.addr, &format!("http://{upstream}/")));

        assert!(next_request_body(&mut proxy).is_err());
    }

    #[test]
    fn offers_a_proxy_configuration() {
        let mut proxy = start_proxy("pac");

        let response = get(proxy.addr, PAC_PATH);

        assert!(
            response.contains(&format!("\"PROXY {}; DIRECT\"", proxy.addr)),
            "{response}"
        );
        assert!(proxy.events.try_recv().is_err());
    }
}
