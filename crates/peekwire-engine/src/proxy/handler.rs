use std::{
    error::Error,
    future::{pending, ready},
    net::SocketAddr,
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use http_body_util::{
    BodyExt, BodyStream, LengthLimitError, Limited, StreamBody, combinators::BoxBody,
};
use hudsucker::{
    Body, HttpContext, HttpHandler, RequestOrResponse, decode_response,
    futures::{StreamExt, stream},
    hyper::{
        HeaderMap, Method, Request, Response, StatusCode, Uri,
        body::{Body as _, Bytes, Frame},
        header::{
            CONTENT_LENGTH, CONTENT_TYPE, HeaderValue, IF_MODIFIED_SINCE, IF_NONE_MATCH,
            SEC_WEBSOCKET_EXTENSIONS, UPGRADE,
        },
        http::response,
    },
    hyper_util::client::legacy,
    rustls::server::ClientHello,
};
use tokio::{
    sync::{mpsc::UnboundedSender, oneshot},
    task::spawn_blocking,
    time::{self, timeout_at},
};

use super::{
    Client, Decision, Event, Message, Mock, Paused, Reroute, SharedBreakpoints, SharedMocks,
    SharedReroutes, SharedSlowdowns, Slowdown, StopsAt, ThisMac,
    recording::{Recorded, Recording, record},
    reroute::set_host,
    slowdown::{Lines, cut},
    websocket::{self, HttpClient},
};

/// Where the proxy offers a proxy auto-config file that sends everything through it. While Peekwire
/// is not running, connections go straight to the server instead of failing.
pub const PAC_PATH: &str = "/proxy.pac";
/// What an Android emulator calls the Mac it runs on.
pub const HOST_ADDRESS: &str = "10.0.2.2";
/// Where Android tests whether it is online. It only trusts the system's certificates there and
/// tells apps that they are offline if that fails, so emulators reach it directly.
const CONNECTION_TEST_HOST: &str = "www.google.com";
/// Larger bodies pass through without being kept in memory.
pub const MAX_CAPTURED_BODY: u64 = 10 * 1024 * 1024;
/// How long a breakpoint waits for the end of a body before it shows the rest without it.
const MAX_BODY_WAIT: Duration = Duration::from_secs(10);
/// An app that does not accept the certificate hangs up sooner than this. A connection that an app
/// opened ahead of time and never needed stays open for longer.
const MAX_REJECTION_TIME: Duration = Duration::from_secs(5);

/// Reports every exchange as [`Event`]s.
///
/// hudsucker clones the handler for each request and passes the matching response to the same
/// clone, so `current` always belongs to the exchange being handled.
#[derive(Clone)]
pub struct CaptureHandler {
    /// Where the proxy listens.
    addr: SocketAddr,
    events: UnboundedSender<Event>,
    mocks: SharedMocks,
    breakpoints: SharedBreakpoints,
    pub slowdowns: SharedSlowdowns,
    pub reroutes: SharedReroutes,
    lines: Lines,
    this_mac: ThisMac,
    next_id: Arc<AtomicU64>,
    /// Reaches the servers of WebSockets.
    websockets: HttpClient,
    identify_client: fn(SocketAddr) -> Option<Client>,
    /// The answer of `identify_client`, kept for the requests inside a tunnel.
    client: Option<Option<Client>>,
    /// The server that gets the requests which name none, because their app took this for it.
    server: Option<Uri>,
    /// The tunnel that the requests arrive in, if they are encrypted.
    tunnel: Option<Arc<Tunnel>>,
    current: Option<Current>,
}

/// The exchange being handled.
#[derive(Clone)]
struct Current {
    id: u64,
    /// When the request was sent on, without the time it waited at a breakpoint.
    started: Instant,
    /// What the app asked for, also after an edit, so that breakpoints find the response.
    method: Method,
    uri: Uri,
    /// What holds it up, if anything does.
    slowdown: Option<Slowdown>,
    unanswered: Arc<Unanswered>,
}

impl CaptureHandler {
    pub fn new(
        addr: SocketAddr,
        events: UnboundedSender<Event>,
        mocks: SharedMocks,
        breakpoints: SharedBreakpoints,
        this_mac: ThisMac,
        websockets: HttpClient,
        identify_client: fn(SocketAddr) -> Option<Client>,
    ) -> Self {
        Self {
            addr,
            events,
            mocks,
            breakpoints,
            slowdowns: SharedSlowdowns::default(),
            reroutes: SharedReroutes::default(),
            lines: Lines::default(),
            this_mac,
            next_id: Arc::default(),
            websockets,
            identify_client,
            client: None,
            server: None,
            tunnel: None,
            current: None,
        }
    }

    /// A handler that stands in for `server`.
    pub fn for_server(&self, server: Uri) -> Self {
        Self {
            server: Some(server),
            ..self.clone()
        }
    }

    /// Addresses a request that names no server to the one this handler stands in for.
    fn address(&self, request: &mut Request<Body>) {
        let Some(server) = self
            .server
            .as_ref()
            .filter(|_| request.uri().host().is_none())
        else {
            return;
        };
        let mut parts = server.clone().into_parts();
        parts.path_and_query = request.uri().path_and_query().cloned();
        if let Ok(uri) = Uri::from_parts(parts) {
            // The app wrote the address it knows.
            set_host(request.headers_mut(), &uri);
            *request.uri_mut() = uri;
        }
    }

    /// A handler for connections that all come from `client`.
    pub fn for_client(&self, client: Client) -> Self {
        Self {
            client: Some(Some(client)),
            ..self.clone()
        }
    }

    /// The app behind the connection, or `None` when its traffic is not ours to read.
    async fn client(&mut self, ctx: &HttpContext) -> Option<Client> {
        if self.client.is_none() {
            let (identify, addr) = (self.identify_client, ctx.client_addr);
            // It looks through every process, which would hold up the other connections.
            let client = spawn_blocking(move || identify(addr)).await;
            self.client = Some(client.ok().flatten());
        }
        let client = self.client.clone().flatten();
        client.filter(|it| self.this_mac.records(it))
    }

    fn next_id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    /// Makes `request` the exchange being handled and returns its id.
    fn begin(&mut self, request: &Request<Body>) -> u64 {
        let id = self.next_id();
        self.current = Some(Current {
            id,
            started: Instant::now(),
            method: request.method().clone(),
            uri: request.uri().clone(),
            slowdown: None,
            unanswered: Arc::new(Unanswered {
                events: self.events.clone(),
                id,
                is_over: AtomicBool::new(false),
            }),
        });
        id
    }

    /// Android emulators have an address of their own for the Mac they run on, which the Mac itself
    /// does not know. Apps use it for servers that run on the Mac.
    async fn reach_this_mac(&mut self, ctx: &HttpContext, uri: &mut Uri) {
        if uri.host() != Some(HOST_ADDRESS)
            || !self.client(ctx).await.is_some_and(|it| it.is_emulator)
        {
            return;
        }
        let port = uri.port().map_or(String::new(), |port| format!(":{port}"));
        let mut parts = uri.clone().into_parts();
        parts.authority = format!("127.0.0.1{port}").parse().ok();
        if let Ok(changed) = Uri::from_parts(parts) {
            *uri = changed;
        }
    }

    /// Sends the request `id` to another server if the user wants it there.
    fn reroute(&self, id: u64, uri: &mut Uri, headers: &mut HeaderMap) {
        let target = Reroute::first_target(&self.reroutes.read().unwrap(), uri);
        if let Some(target) = target {
            set_host(headers, &target);
            *uri = target.clone();
            self.send(Event::Rerouted { id, uri: target });
        }
    }

    fn send(&self, event: Event) {
        if let (Event::Response { .. } | Event::Failed { .. }, Some(current)) =
            (&event, &self.current)
        {
            current.unanswered.is_over.store(true, Ordering::Relaxed);
        }
        // Fails only when the window is gone, and then nobody is left to tell.
        let _ = self.events.send(event);
    }

    /// The mock that answers the request, if there is one.
    fn mock(&self, app: &str, method: &Method, uri: &Uri) -> Option<Mock> {
        let mocks = self.mocks.read().unwrap();
        let mut answering = mocks.iter().filter(|it| it.answers(app, method, uri));
        answering.next().cloned()
    }

    /// Whether a breakpoint holds back the current request or its response, as `stage` says.
    fn stops(&self, stage: StopsAt) -> bool {
        let breakpoints = self.breakpoints.read().unwrap();
        self.current.as_ref().is_some_and(|it| {
            breakpoints
                .iter()
                .any(|breakpoint| breakpoint.stops(stage, &it.method, &it.uri))
        })
    }

    /// Passes `body` on as slowly as the exchange has to be.
    fn throttle(&self, body: Body) -> Body {
        match self.current.as_ref().and_then(|it| it.slowdown.as_ref()) {
            Some(slowdown) => slowdown.throttle(body, &self.lines),
            None => body,
        }
    }

    fn pac(&self) -> Response<Body> {
        let addr = self.addr;
        let script =
            format!("function FindProxyForURL(url, host) {{ return \"PROXY {addr}; DIRECT\"; }}\n");
        let mut response = Response::new(Body::from(script));
        response.headers_mut().insert(
            CONTENT_TYPE,
            HeaderValue::from_static("application/x-ns-proxy-autoconfig"),
        );
        response
    }

    /// Hands something to the user and waits for the decision. `None` lets it go on unchanged.
    async fn pause<T>(
        &self,
        id: u64,
        paused: impl FnOnce(oneshot::Sender<Decision<T>>) -> Paused,
    ) -> Option<Decision<T>> {
        let (sender, decision) = oneshot::channel();
        self.send(Event::Paused {
            id,
            paused: paused(sender),
        });
        decision.await.ok()
    }

    /// Reports the response, which waits for the user first if a breakpoint stops it.
    async fn respond(
        &self,
        mut parts: response::Parts,
        mut body: Body,
        mut message: Message,
    ) -> Response<Body> {
        let Some(Current { id, started, .. }) = self.current else {
            return Response::from_parts(parts, body);
        };
        let elapsed = started.elapsed();
        if self.stops(StopsAt::Response) {
            let paused = |sender| Paused::Response {
                status: parts.status,
                message: message.clone(),
                sender,
            };
            match self.pause(id, paused).await {
                None => {}
                Some(Decision::Abort) => return self.abort(),
                Some(Decision::Change(edited)) => {
                    parts.status = edited.status;
                    (body, message) = change(&mut parts.headers, body, message, edited.message);
                }
            }
        }
        self.send(Event::Response {
            id,
            status: parts.status,
            message,
            elapsed,
        });
        Response::from_parts(parts, self.throttle(body))
    }

    /// Lets `body` pass while it arrives. `copy` gets the recording afterwards, and `event` reports
    /// what it made of it.
    fn pass_on<F: Future<Output = Recorded> + Send>(
        &self,
        headers: &HeaderMap,
        body: Body,
        copy: impl FnOnce(Recording) -> F + Send + 'static,
        event: impl FnOnce(Recorded) -> Event + Send + 'static,
    ) -> (Body, Message) {
        let mut message = Message {
            headers: headers.clone(),
            body: None,
            is_arriving: false,
        };
        if body.is_end_stream() {
            message.body = Some(Bytes::new());
            return (body, message);
        }
        if is_too_large(headers) {
            return (body, message);
        }
        message.is_arriving = true;
        let (body, recording) = record(body);
        let (handler, headers) = (self.clone(), headers.clone());
        tokio::spawn(async move {
            let Ok(recording) = recording.await else {
                return;
            };
            let mut recorded = copy(recording).await;
            if let Ok(Some(bytes)) = &recorded {
                recorded = Ok(decoded(&headers, bytes).await);
            }
            handler.send(event(recorded));
        });
        (body, message)
    }

    /// Opens the WebSocket that `request` asks for and reports the messages in it. Mocks and
    /// breakpoints leave it alone, unless the server refuses.
    async fn connect_websocket(
        &mut self,
        ctx: &HttpContext,
        mut request: Request<Body>,
    ) -> Response<Body> {
        let mut record = None;
        if let Some(client) = self.client(ctx).await {
            // Keeps the messages readable on their way.
            request.headers_mut().remove(SEC_WEBSOCKET_EXTENSIONS);
            let id = self.begin(&request);
            self.send(Event::Request {
                id,
                client,
                method: request.method().clone(),
                uri: request.uri().clone(),
                message: without_body(request.headers()),
            });
            let mut uri = request.uri().clone();
            self.reroute(id, &mut uri, request.headers_mut());
            *request.uri_mut() = uri;
            let events = self.events.clone();
            record = Some(move |message| {
                let _ = events.send(Event::WebSocketMessage { id, message });
            });
        }
        self.reach_this_mac(ctx, request.uri_mut()).await;
        let response = match websocket::connect(&self.websockets, request, record).await {
            Ok(response) => response,
            Err(error) => return self.fail(error_chain(&error)),
        };
        if response.status() != StatusCode::SWITCHING_PROTOCOLS {
            return self.handle_response(ctx, response).await;
        }
        if let Some(Current { id, started, .. }) = self.current {
            self.send(Event::Response {
                id,
                status: response.status(),
                message: without_body(response.headers()),
                elapsed: started.elapsed(),
            });
        }
        response
    }

    fn abort(&self) -> Response<Body> {
        self.fail("Aborted at a breakpoint".to_string())
    }

    fn fail(&self, error: String) -> Response<Body> {
        let mut response = Response::new(Body::from(format!("peekwire: {error}")));
        *response.status_mut() = StatusCode::BAD_GATEWAY;
        if let Some(Current { id, .. }) = self.current {
            self.send(Event::Failed { id, error });
        }
        response
    }
}

/// Reports an exchange as failed when the app closes the connection instead of waiting for the
/// response, which drops everything that is still handling it.
struct Unanswered {
    events: UnboundedSender<Event>,
    id: u64,
    /// Whether the response or a failure has been reported.
    is_over: AtomicBool,
}

impl Drop for Unanswered {
    fn drop(&mut self) {
        if !*self.is_over.get_mut() {
            let _ = self.events.send(Event::Failed {
                id: self.id,
                error: "The app stopped waiting".to_string(),
            });
        }
    }
}

/// A connection whose requests the proxy wants to read. hudsucker does not tell when the app
/// refuses the certificate, but it drops everything that belongs to the connection then.
struct Tunnel {
    events: UnboundedSender<Event>,
    next_id: Arc<AtomicU64>,
    client: Client,
    /// The server.
    uri: Uri,
    /// When the app began to encrypt it.
    encrypted_at: OnceLock<Instant>,
    /// Whether a request came through.
    is_used: AtomicBool,
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        let is_rejected = !*self.is_used.get_mut()
            && self
                .encrypted_at
                .get()
                .is_some_and(|it| it.elapsed() < MAX_REJECTION_TIME);
        if is_rejected {
            let _ = self.events.send(Event::Rejected {
                id: self.next_id.fetch_add(1, Ordering::Relaxed),
                client: self.client.clone(),
                uri: self.uri.clone(),
            });
        }
    }
}

/// The server that a CONNECT request opens a tunnel to.
fn tunnel_uri(request: &Request<Body>) -> Option<Uri> {
    format!("https://{}", request.uri().authority()?)
        .parse()
        .ok()
}

impl HttpHandler for CaptureHandler {
    async fn should_intercept_connect(
        &mut self,
        ctx: &HttpContext,
        request: &Request<Body>,
    ) -> bool {
        let client = self.client(ctx).await.filter(|it| {
            self.this_mac.reads(it)
                && !(it.is_emulator && request.uri().host() == Some(CONNECTION_TEST_HOST))
        });
        let Some(client) = client else {
            return false;
        };
        self.tunnel = tunnel_uri(request).map(|uri| {
            Arc::new(Tunnel {
                events: self.events.clone(),
                next_id: self.next_id.clone(),
                client,
                uri,
                encrypted_at: OnceLock::new(),
                is_used: AtomicBool::new(false),
            })
        });
        true
    }

    async fn should_intercept_tls(&mut self, _ctx: &HttpContext, _hello: ClientHello<'_>) -> bool {
        if let Some(tunnel) = &self.tunnel {
            let _ = tunnel.encrypted_at.set(Instant::now());
        }
        true
    }

    async fn handle_request(
        &mut self,
        ctx: &HttpContext,
        mut request: Request<Body>,
    ) -> RequestOrResponse {
        if let Some(tunnel) = &self.tunnel {
            tunnel.is_used.store(true, Ordering::Relaxed);
        }
        self.address(&mut request);
        if request.uri().host().is_none() && request.uri().path() == PAC_PATH {
            return self.pac().into();
        }
        // CONNECT only opens the tunnel; the requests inside it arrive separately.
        if request.method() == Method::CONNECT {
            if let Some(client) = self.client(ctx).await
                && !self.this_mac.reads(&client)
                && let Some(uri) = tunnel_uri(&request)
            {
                let id = self.next_id();
                self.send(Event::Encrypted { id, client, uri });
            }
            return request.into();
        }
        if let Some(protocol) = request.headers().get(UPGRADE) {
            if !protocol.as_bytes().eq_ignore_ascii_case(b"websocket") {
                self.reach_this_mac(ctx, request.uri_mut()).await;
                return request.into();
            }
            return self.connect_websocket(ctx, request).await.into();
        }
        let Some(client) = self.client(ctx).await else {
            return request.into();
        };

        let id = self.begin(&request);
        let app = client.app.clone();

        let (mut parts, body) = request.into_parts();
        let stops = self.stops(StopsAt::Request);
        // Only a breakpoint needs the whole body before the server gets any of it.
        let (mut body, message, error) = if stops {
            capture(&parts.headers, body, MAX_BODY_WAIT).await
        } else {
            let event = move |body| Event::RequestBody { id, body };
            // A mock or a server that is down does not read it, but the user wants to see it.
            let (body, message) = self.pass_on(&parts.headers, body, Recording::finish, event);
            (body, message, None)
        };
        self.send(Event::Request {
            id,
            client,
            method: parts.method.clone(),
            uri: parts.uri.clone(),
            message: message.clone(),
        });
        if let Some(error) = error {
            return self.fail(error_chain(&error)).into();
        }
        if stops {
            match self.pause(id, Paused::Request).await {
                None => {}
                Some(Decision::Abort) => return self.abort().into(),
                Some(Decision::Change(mut edited)) => {
                    parts.method = edited.method.clone();
                    parts.uri = edited.uri.clone();
                    (body, edited.message) =
                        change(&mut parts.headers, body, message, edited.message);
                    self.send(Event::Changed {
                        id,
                        request: edited,
                    });
                }
            }
            if let Some(current) = &mut self.current {
                current.started = Instant::now();
            }
        }
        let slowdown = Slowdown::combined(&self.slowdowns.read().unwrap(), &parts.uri);
        if let Some(slowdown) = slowdown {
            time::sleep(slowdown.delay).await;
            if slowdown.cuts {
                let error = "Connection cut by a slowdown".to_string();
                self.send(Event::Failed { id, error });
                return Response::new(cut()).into();
            }
            if let Some(current) = &mut self.current {
                current.slowdown = Some(slowdown);
            }
        }
        if let Some(mock) = self.mock(&app, &parts.method, &parts.uri) {
            self.send(Event::Mocked { id });
            if mock.hangs {
                // Until the app gives up and closes the connection, which drops this.
                return pending().await;
            }
            let (response, content) = match mock.response().await {
                Ok(it) => it,
                Err(error) => {
                    let error = format!("Could not read the mock's file: {error}");
                    return self.fail(error).into();
                }
            };
            let (parts, body) = response.into_parts();
            let message = Message {
                headers: parts.headers.clone(),
                body: (content.len() as u64 <= MAX_CAPTURED_BODY).then_some(content),
                is_arriving: false,
            };
            return self.respond(parts, body, message).await.into();
        }
        if self.stops(StopsAt::Response) {
            // Otherwise the server may answer that nothing has changed. Such a response cannot have
            // a body, so the app would show the one it knows instead of what the user edits.
            parts.headers.remove(IF_NONE_MATCH);
            parts.headers.remove(IF_MODIFIED_SINCE);
        }
        self.reroute(id, &mut parts.uri, &mut parts.headers);
        self.reach_this_mac(ctx, &mut parts.uri).await;
        Request::from_parts(parts, body).into()
    }

    async fn handle_response(
        &mut self,
        _ctx: &HttpContext,
        response: Response<Body>,
    ) -> Response<Body> {
        let Some(Current { id, started, .. }) = self.current else {
            return response;
        };

        let (parts, body) = response.into_parts();
        // Only a breakpoint needs the whole body before the app gets any of it.
        if !self.stops(StopsAt::Response) {
            let event = move |body| match body {
                Ok(body) => Event::ResponseBody {
                    id,
                    body,
                    elapsed: started.elapsed(),
                },
                Err(error) => Event::Failed { id, error },
            };
            let copy = async |recording: Recording| recording.copy();
            let body = self.throttle(body);
            let (body, message) = self.pass_on(&parts.headers, body, copy, event);
            self.send(Event::Response {
                id,
                status: parts.status,
                message,
                elapsed: started.elapsed(),
            });
            return Response::from_parts(parts, body);
        }
        let (body, message, error) = capture(&parts.headers, body, MAX_BODY_WAIT).await;
        if let Some(error) = error {
            return self.fail(error_chain(&error));
        }
        self.respond(parts, body, message).await
    }

    async fn handle_error(&mut self, _ctx: &HttpContext, error: legacy::Error) -> Response<Body> {
        self.fail(error_chain(&error))
    }
}

/// Puts what the user edited in place of the headers and the body that were on their way.
/// Returns the body to forward and what is sent now.
fn change(
    headers: &mut HeaderMap,
    body: Body,
    original: Message,
    edited: Message,
) -> (Body, Message) {
    *headers = edited.headers;
    for name in Mock::TRANSFER_HEADERS {
        headers.remove(&name);
        if edited.body.is_none() {
            // They still describe the body, which goes on as it came.
            for value in original.headers.get_all(&name) {
                headers.append(name.clone(), value.clone());
            }
        }
    }
    let (body, shown) = match edited.body {
        Some(edited) => (Body::from(edited.clone()), Some(edited)),
        None => (body, original.body),
    };
    let message = Message {
        headers: headers.clone(),
        body: shown,
        is_arriving: false,
    };
    (body, message)
}

/// Reads `body` for display and returns an equivalent one, byte for byte, to forward.
async fn capture(
    headers: &HeaderMap,
    mut body: Body,
    max_wait: Duration,
) -> (Body, Message, Option<hudsucker::Error>) {
    let mut message = Message {
        headers: headers.clone(),
        body: None,
        is_arriving: false,
    };
    // Waiting for the end of an event stream would keep its events from the app.
    if is_event_stream(headers) || is_too_large(headers) {
        return (body, message, None);
    }
    let mut read = Vec::new();
    let mut trailers = None;
    let deadline = time::Instant::now() + max_wait;
    loop {
        let is_late = match timeout_at(deadline, body.frame()).await {
            Ok(None) => break,
            Ok(Some(Ok(frame))) => {
                match frame.into_data() {
                    Ok(data) => read.extend(data),
                    // What follows the body, such as the status of a gRPC call.
                    Err(frame) => trailers = frame.into_trailers().ok(),
                }
                false
            }
            Ok(Some(Err(error))) => return (Body::empty(), message, Some(error)),
            Err(_) => true,
        };
        if is_late || read.len() as u64 > MAX_CAPTURED_BODY {
            // Too slow or too large to keep: what has been read goes on, and then the rest.
            let read = stream::once(ready(Ok(Frame::data(read.into()))));
            let body = StreamBody::new(read.chain(BodyStream::new(body)));
            return (BoxBody::new(body).into(), message, None);
        }
    }
    let bytes = Bytes::from(read);
    message.body = decoded(headers, &bytes).await;
    let body = match trailers {
        None => Body::from(bytes),
        Some(trailers) => {
            let frames = [Frame::data(bytes), Frame::trailers(trailers)];
            BoxBody::new(StreamBody::new(stream::iter(frames.map(Ok)))).into()
        }
    };
    (body, message, None)
}

/// A message that has headers only.
fn without_body(headers: &HeaderMap) -> Message {
    Message {
        headers: headers.clone(),
        body: Some(Bytes::new()),
        is_arriving: false,
    }
}

fn is_event_stream(headers: &HeaderMap) -> bool {
    let kind = headers.get(CONTENT_TYPE);
    kind.is_some_and(|it| it.as_bytes().starts_with(b"text/event-stream"))
}

/// Whether the body is larger than what is kept, as far as the headers tell.
fn is_too_large(headers: &HeaderMap) -> bool {
    let length = headers.get(CONTENT_LENGTH);
    length
        .and_then(|value| value.to_str().ok()?.parse::<u64>().ok())
        .is_some_and(|length| length > MAX_CAPTURED_BODY)
}

/// Undoes the `Content-Encoding`, falling back to the raw bytes when that fails. `None` if the
/// result is too large to keep: a small body can unpack to any size.
async fn decoded(headers: &HeaderMap, bytes: &Bytes) -> Option<Bytes> {
    // The decoder only looks at headers and body, so a response stands in for requests too.
    let mut response = Response::new(Body::from(bytes.clone()));
    *response.headers_mut() = headers.clone();

    let Ok(response) = decode_response(response) else {
        return Some(bytes.clone());
    };
    let body = Limited::new(response.into_body(), MAX_CAPTURED_BODY as usize);
    match body.collect().await {
        Ok(collected) => Some(collected.to_bytes()),
        Err(error) if error.is::<LengthLimitError>() => None,
        Err(_) => Some(bytes.clone()),
    }
}

pub fn error_chain(error: &dyn Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(error) = source {
        text.push_str(": ");
        text.push_str(&error.to_string());
        source = error.source();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn does_not_wait_long_for_the_end_of_a_body() {
        let start = stream::once(ready(Ok(Frame::data(Bytes::from("first ")))));
        let never = stream::once(pending::<Result<Frame<Bytes>, hudsucker::Error>>());
        let body = BoxBody::new(StreamBody::new(start.chain(never))).into();

        let (mut body, message, error) =
            capture(&HeaderMap::new(), body, Duration::from_millis(50)).await;

        assert_eq!(message.body, None);
        assert!(error.is_none());
        // What has arrived still goes on.
        let frame = body.frame().await.unwrap().unwrap();
        assert_eq!(frame.into_data().unwrap(), "first ");
    }

    #[tokio::test]
    async fn keeps_what_follows_a_body() {
        let status = HeaderMap::from_iter([(
            "grpc-status".parse().unwrap(),
            HeaderValue::from_static("0"),
        )]);
        let frames = [Frame::data(Bytes::from("body")), Frame::trailers(status)];
        let frames = frames.map(Ok::<_, hudsucker::Error>);
        let body = BoxBody::new(StreamBody::new(stream::iter(frames))).into();

        let (mut body, message, _) = capture(&HeaderMap::new(), body, MAX_BODY_WAIT).await;

        assert_eq!(message.body.unwrap(), "body");
        let frame = body.frame().await.unwrap().unwrap();
        assert_eq!(frame.into_data().unwrap(), "body");
        let frame = body.frame().await.unwrap().unwrap();
        assert_eq!(frame.into_trailers().unwrap()["grpc-status"], "0");
    }
}
