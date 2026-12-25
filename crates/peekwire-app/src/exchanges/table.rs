//! The recorded exchanges and which of them the request list shows.

use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet},
    mem,
    time::{Duration, Instant, SystemTime},
};

use hudsucker::hyper::{HeaderMap, Method, StatusCode, Uri, body::Bytes, header::UPGRADE};
use regex::bytes::{Regex, RegexBuilder};

use crate::proxy::{self, Client, Event, Message, Paused, THIS_MAC, WebSocketMessage};

use super::body_text::{charset, decode, fields_text, header_fields};

/// How many bytes of bodies are kept altogether unless the user chooses otherwise.
const MAX_BODIES: usize = 500 * 1024 * 1024;
/// How many exchanges are kept unless the user chooses otherwise.
const MAX_EXCHANGES: usize = 100_000;
/// The first id of the exchanges that come from a file. The proxy counts its own from 0. Claude
/// Code cannot tell numbers above 2⁵³ apart.
const OPENED_IDS: u64 = 1 << 52;
/// How many messages of a WebSocket are kept.
const MAX_MESSAGES: usize = 10_000;

/// A request together with whatever came back for it.
pub struct Exchange {
    pub id: u64,
    pub app: String,
    /// What identifies the simulator that the app runs in, or [`THIS_MAC`].
    pub device: String,
    pub started: SystemTime,
    pub method: Method,
    pub uri: Uri,
    pub request: Message,
    /// Whether a mock answered it instead of the server.
    pub is_mocked: bool,
    /// Where it went instead, if a reroute sent it to another server.
    pub sent_to: Option<Uri>,
    pub outcome: Outcome,
    pub messages: Messages,
}

/// What passed through a WebSocket.
#[derive(Default)]
pub struct Messages {
    /// How many older ones were removed to save memory.
    pub dropped: usize,
    pub kept: Vec<WebSocketMessage>,
}

impl Messages {
    fn add(&mut self, message: WebSocketMessage) {
        if self.kept.len() >= MAX_MESSAGES {
            self.drop_first(MAX_MESSAGES / 10);
        }
        self.kept.push(message);
    }

    fn drop_first(&mut self, count: usize) {
        self.kept.drain(..count);
        self.dropped += count;
    }

    fn bytes(&self) -> usize {
        self.kept.iter().map(|it| it.data.len()).sum()
    }
}

pub enum Outcome {
    Pending,
    /// A breakpoint holds back the request or its response.
    Paused {
        since: Instant,
        paused: Paused,
    },
    Response {
        status: StatusCode,
        message: Message,
        elapsed: Duration,
    },
    Failed(String),
    /// A connection of an app on this Mac that passed through unread.
    Encrypted,
    /// A connection that the app closed because it does not accept Peekwire's certificate.
    Rejected,
}

impl Exchange {
    pub fn host(&self) -> &str {
        self.uri.host().unwrap_or_default()
    }

    pub fn path(&self) -> &str {
        self.uri.path_and_query().map_or("", |it| it.as_str())
    }

    pub fn url(&self) -> String {
        proxy::address(&self.uri)
    }

    pub fn url_without_query(&self) -> String {
        let url = self.url();
        url.split('?').next().unwrap_or_default().to_string()
    }

    /// The address without the path, such as `http://localhost:3000`.
    pub fn origin(&self) -> String {
        let url = self.url();
        url.strip_suffix(self.path()).unwrap_or(&url).to_string()
    }

    pub fn is_paused(&self) -> bool {
        matches!(self.outcome, Outcome::Paused { .. })
    }

    pub fn is_encrypted(&self) -> bool {
        matches!(self.outcome, Outcome::Encrypted)
    }

    /// Whether it stands for a connection whose requests are unknown.
    pub fn is_connection(&self) -> bool {
        matches!(self.outcome, Outcome::Encrypted | Outcome::Rejected)
    }

    /// Whether the app asked for a WebSocket and the server has not refused.
    pub fn is_websocket(&self) -> bool {
        let is_refused = match &self.outcome {
            Outcome::Response { status, .. } => *status != StatusCode::SWITCHING_PROTOCOLS,
            // Breakpoints only stop the answers of servers that refuse.
            Outcome::Paused { .. } => true,
            Outcome::Pending | Outcome::Failed(_) | Outcome::Encrypted | Outcome::Rejected => false,
        };
        let protocol = self.request.headers.get(UPGRADE);
        !is_refused && protocol.is_some_and(|it| it.as_bytes().eq_ignore_ascii_case(b"websocket"))
    }

    /// How long a breakpoint has been holding it back.
    pub fn waiting(&self) -> Option<Duration> {
        match &self.outcome {
            Outcome::Paused { since, .. } => Some(since.elapsed()),
            _ => None,
        }
    }

    fn is_error(&self) -> bool {
        match &self.outcome {
            Outcome::Pending | Outcome::Paused { .. } | Outcome::Encrypted => false,
            Outcome::Response { status, .. } => {
                status.is_client_error() || status.is_server_error()
            }
            Outcome::Failed(_) | Outcome::Rejected => true,
        }
    }

    /// The kind of outcome that the Status column can be filtered by. Empty while pending.
    fn status_group(&self) -> &'static str {
        match &self.outcome {
            Outcome::Pending | Outcome::Paused { .. } | Outcome::Encrypted => "",
            Outcome::Response { status, .. } => match status.as_u16() / 100 {
                1 => "1xx",
                2 => "2xx",
                3 => "3xx",
                4 => "4xx",
                _ => "5xx",
            },
            Outcome::Failed(_) | Outcome::Rejected => "Failed",
        }
    }

    /// The kind of response that the list can be filtered by. Empty for any other kind.
    fn response_type(&self) -> &'static str {
        match &self.outcome {
            Outcome::Response { message, .. } if message.is_json() => "JSON",
            Outcome::Response { message, .. } if message.is_image() => "Images",
            _ => "",
        }
    }

    /// Sorts pending requests first and failed ones last.
    fn status_rank(&self) -> u16 {
        match &self.outcome {
            Outcome::Pending | Outcome::Paused { .. } | Outcome::Encrypted => 0,
            Outcome::Response { status, .. } => status.as_u16(),
            Outcome::Failed(_) | Outcome::Rejected => u16::MAX,
        }
    }

    /// How long the response took.
    pub fn elapsed(&self) -> Option<Duration> {
        match &self.outcome {
            Outcome::Response { elapsed, .. } => Some(*elapsed),
            _ => None,
        }
    }

    fn body_bytes(&self) -> usize {
        let request = self.request.body.as_ref().map_or(0, |body| body.len());
        request + self.size().unwrap_or_default() + self.messages.bytes()
    }

    /// The size of the response's body.
    pub fn size(&self) -> Option<usize> {
        match &self.outcome {
            Outcome::Response { message, .. } => message.body.as_ref().map(|body| body.len()),
            _ => None,
        }
    }
}

/// What the sidebar's selected row narrows the list to.
#[derive(Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Source {
    #[default]
    All,
    /// What identifies a simulator, or [`THIS_MAC`].
    Device(String),
    App(String),
    Host(String),
    /// A folder of the paths on a domain with everything in it, such as `/v1/users`.
    Path {
        host: String,
        path: String,
    },
}

impl Source {
    fn contains(&self, exchange: &Exchange) -> bool {
        match self {
            Self::All => true,
            Self::Device(device) => exchange.device == *device,
            Self::App(app) => exchange.app == *app,
            Self::Host(host) => exchange.host() == host,
            Self::Path { host, path } => {
                let mut names = folder_names(exchange.uri.path());
                exchange.host() == host && folder_names(path).all(|name| names.next() == Some(name))
            }
        }
    }
}

/// The requests to a domain or to a folder of its paths.
#[derive(Default)]
pub struct Folder {
    /// How many there are, also in the folders inside.
    pub count: usize,
    pub folders: BTreeMap<String, Folder>,
}

impl Folder {
    /// Goes down to the folder at `path` and hands every folder on the way to `visit`.
    fn walk(&mut self, path: &str, visit: impl Fn(&mut Self)) {
        visit(self);
        let mut folder = self;
        for name in folder_names(path) {
            if !folder.folders.contains_key(name) {
                folder.folders.insert(name.to_string(), Self::default());
            }
            folder = folder.folders.get_mut(name).unwrap();
            visit(folder);
        }
    }
}

/// How many bytes of bodies `event` brings.
fn body_bytes(event: &Event) -> usize {
    let body = match event {
        Event::Request { message, .. } | Event::Response { message, .. } => message.body.as_ref(),
        Event::Changed { request, .. } => request.message.body.as_ref(),
        Event::RequestBody { body, .. } => body.as_ref().ok().and_then(Option::as_ref),
        Event::ResponseBody { body, .. } => body.as_ref(),
        Event::WebSocketMessage { message, .. } => Some(&message.data),
        Event::Encrypted { .. }
        | Event::Rejected { .. }
        | Event::Paused { .. }
        | Event::Mocked { .. }
        | Event::Rerouted { .. }
        | Event::Failed { .. } => None,
    };
    body.map_or(0, |body| body.len())
}

fn folder_names(path: &str) -> impl Iterator<Item = &str> {
    path.split('/').filter(|name| !name.is_empty())
}

/// A response that takes longer than this is slow.
const SLOW: Duration = Duration::from_secs(1);

#[derive(Default)]
pub struct Filter {
    pub source: Source,
    /// Text the address has to contain, in any case.
    pub search: String,
    /// Whether it can also be in the headers, the bodies and the messages of a WebSocket.
    pub searches_contents: bool,
    /// Finds `search`. Made once, because that takes longer than looking through a small body.
    pattern: Option<Regex>,
    pub only_errors: bool,
    pub only_slow: bool,
    pub only_mocked: bool,
    /// Domains left out of the list together with their subdomains.
    pub hidden_domains: BTreeSet<String>,
    pub hidden_apps: BTreeSet<String>,
    /// The values that the list is narrowed to, by column or by `type`. None selected shows all.
    values: BTreeMap<String, BTreeSet<&'static str>>,
}

impl Filter {
    pub fn toggle_value(&mut self, column: &str, value: &'static str) {
        let values = self.values.entry(column.to_string()).or_default();
        if !values.remove(value) {
            values.insert(value);
        }
    }

    pub fn has_value(&self, column: &str, value: &str) -> bool {
        self.values
            .get(column)
            .is_some_and(|values| values.contains(value))
    }

    pub fn clear_values(&mut self, column: &str) {
        self.values.remove(column);
    }

    pub fn clear_all_values(&mut self) {
        self.values.clear();
    }

    /// Whether anything but the source and the search leaves requests out.
    pub fn is_narrowed(&self) -> bool {
        self.only_errors
            || self.only_slow
            || self.only_mocked
            || self.values.keys().any(|it| self.narrows(it))
    }

    /// Undoes what [`Self::is_narrowed`] tells.
    pub fn widen(&mut self) {
        self.only_errors = false;
        self.only_slow = false;
        self.only_mocked = false;
        self.clear_all_values();
    }

    pub fn narrows(&self, column: &str) -> bool {
        self.values
            .get(column)
            .is_some_and(|values| !values.is_empty())
    }

    fn allows(&self, column: &str, value: &str) -> bool {
        !self.narrows(column) || self.has_value(column, value)
    }

    /// Leaves `source` out of the list. Only apps and domains can be hidden.
    pub fn hide(&mut self, source: Source) {
        match source {
            Source::All | Source::Device(_) | Source::Path { .. } => false,
            Source::App(app) => self.hidden_apps.insert(app),
            Source::Host(host) => self.hidden_domains.insert(host),
        };
    }

    /// Brings back what `hide` left out.
    pub fn show(&mut self, source: &Source) {
        match source {
            Source::All | Source::Device(_) | Source::Path { .. } => false,
            Source::App(app) => self.hidden_apps.remove(app),
            Source::Host(host) => self.hidden_domains.remove(host),
        };
    }

    /// Whether the user left `source` out of the list.
    pub fn hides(&self, source: &Source) -> bool {
        match source {
            Source::All | Source::Device(_) => false,
            Source::App(app) => self.hidden_apps.contains(app),
            Source::Host(host) | Source::Path { host, .. } => self.hides_domain(host),
        }
    }

    fn hides_exchange(&self, exchange: &Exchange) -> bool {
        self.hidden_apps.contains(&exchange.app) || self.hides_domain(exchange.host())
    }

    fn hides_domain(&self, host: &str) -> bool {
        self.hidden_domains.iter().any(|domain| {
            host.strip_suffix(domain.as_str())
                .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
        })
    }

    fn matches(&self, exchange: &Exchange) -> bool {
        // The app waits for the user, who has to see that.
        exchange.is_paused() || self.selects(exchange)
    }

    fn selects(&self, exchange: &Exchange) -> bool {
        self.source.contains(exchange)
            && (!self.only_errors || exchange.is_error())
            && (!self.only_slow || exchange.elapsed().is_some_and(|it| it > SLOW))
            && (!self.only_mocked || exchange.is_mocked)
            && !self.hides_exchange(exchange)
            && self.allows("method", exchange.method.as_str())
            && self.allows("status", exchange.status_group())
            && self.allows("type", exchange.response_type())
            // Last, because it can take the longest.
            && self.finds(exchange)
    }

    fn finds(&self, exchange: &Exchange) -> bool {
        let Some(pattern) = &self.pattern else {
            return true;
        };
        if pattern.is_match(exchange.url().as_bytes()) {
            return true;
        }
        if !self.searches_contents {
            return false;
        }
        let response = match &exchange.outcome {
            Outcome::Response { message, .. }
            | Outcome::Paused {
                paused: Paused::Response { message, .. },
                ..
            } => Some(message),
            _ => None,
        };
        // Any few letters are somewhere in the bytes of an image.
        let in_text = |bytes: &Bytes| pattern.is_match(bytes) && str::from_utf8(bytes).is_ok();
        let in_body = |message: &Message, body: &Bytes| match charset(&message.headers) {
            // In another charset the bytes of the same text are other ones.
            Some(charset) => {
                decode(body, Some(charset)).is_some_and(|text| pattern.is_match(text.as_bytes()))
            }
            None => in_text(body),
        };
        let in_message = |message: &Message| {
            pattern.is_match(fields_text(&header_fields(&message.headers)).as_bytes())
                || message.body.as_ref().is_some_and(|it| in_body(message, it))
        };
        in_message(&exchange.request)
            || response.is_some_and(in_message)
            || exchange.messages.kept.iter().any(|it| in_text(&it.data))
    }

    /// Has to follow every change of `search`.
    fn update_pattern(&mut self) {
        // Turkish has a dotless ı and a dotted İ, which are no other case of i and I.
        let escaped = regex::escape(&self.search).replace(['i', 'I', 'ı', 'İ'], "[iıİ]");
        self.pattern = (!self.search.is_empty()).then(|| {
            RegexBuilder::new(&escaped)
                .case_insensitive(true)
                // Else a very long text that is pasted into the search would be refused.
                .size_limit(usize::MAX)
                .build()
                .expect("an escaped text is a valid pattern")
        });
    }
}

/// Which column the list is sorted by. The default is the order the requests arrived in.
#[derive(Default)]
struct Sort {
    column: String,
    descending: bool,
}

/// How much is kept before the oldest goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
    pub exchanges: usize,
    /// The bytes of all bodies.
    pub bodies: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            exchanges: MAX_EXCHANGES,
            bodies: MAX_BODIES,
        }
    }
}

#[derive(Default)]
pub struct ExchangeTable {
    pub limits: Limits,
    exchanges: Vec<Exchange>,
    /// The ones that were removed before their response came. A breakpoint may still stop it, and
    /// then the user has to see them again.
    cleared: Vec<Exchange>,
    filter: Filter,
    sort: Sort,
    /// Indices of the exchanges that match the filter, sorted.
    shown: Vec<usize>,
    /// How many exchanges each simulator, app and domain has, without the hidden ones.
    devices: BTreeMap<String, usize>,
    apps: BTreeMap<String, usize>,
    hosts: BTreeMap<String, Folder>,
    /// The apps with requests from this Mac.
    mac_apps: BTreeSet<String>,
    /// No less than the bytes of all bodies, so that they are only counted when there may be too
    /// many.
    body_bytes: usize,
    /// How many exchanges came from files.
    opened: u64,
}

impl ExchangeTable {
    /// The exchange in a row of the list.
    pub fn shown(&self, row: usize) -> &Exchange {
        &self.exchanges[self.shown[row]]
    }

    pub fn shown_len(&self) -> usize {
        self.shown.len()
    }

    /// The id the list selects a row by. It stays the same when other rows come and go.
    pub fn row_id(&self, row: usize) -> String {
        self.shown(row).id.to_string()
    }

    pub fn find(&self, row_id: &str) -> Option<&Exchange> {
        Some(&self.exchanges[self.index_of(row_id.parse().ok()?)?])
    }

    /// Finds an exchange only while its row is in the list.
    pub fn find_shown(&self, row_id: &str) -> Option<&Exchange> {
        let index = self.index_of(row_id.parse().ok()?)?;
        self.shown.contains(&index).then(|| &self.exchanges[index])
    }

    pub fn is_empty(&self) -> bool {
        self.exchanges.is_empty()
    }

    /// Every exchange in the order they arrived in, also the ones the filter leaves out.
    pub fn all(&self) -> &[Exchange] {
        &self.exchanges
    }

    /// How many exchanges there are, without the hidden ones.
    pub fn len(&self) -> usize {
        self.apps.values().sum()
    }

    pub fn devices(&self) -> &BTreeMap<String, usize> {
        &self.devices
    }

    /// Whether it matters which simulator a request came from.
    pub fn has_several_devices(&self) -> bool {
        self.devices.len() > 1
    }

    pub fn apps(&self) -> &BTreeMap<String, usize> {
        &self.apps
    }

    pub fn hosts(&self) -> &BTreeMap<String, Folder> {
        &self.hosts
    }

    pub fn is_mac_app(&self, app: &str) -> bool {
        self.mac_apps.contains(app)
    }

    /// The requests of a domain or a folder of its paths, if there are any.
    pub fn folder(&self, source: &Source) -> Option<&Folder> {
        match source {
            Source::Host(host) => self.hosts.get(host),
            Source::Path { host, path } => {
                let host = self.hosts.get(host)?;
                folder_names(path).try_fold(host, |folder, name| folder.folders.get(name))
            }
            _ => None,
        }
    }

    pub fn filter(&self) -> &Filter {
        &self.filter
    }

    pub fn update_filter(&mut self, change: impl FnOnce(&mut Filter)) {
        change(&mut self.filter);
        self.filter.update_pattern();
        self.refresh();
    }

    pub fn sort(&mut self, column: &str, descending: bool) {
        self.sort = Sort {
            column: column.to_string(),
            descending,
        };
        self.refresh();
    }

    /// Removes all exchanges but the paused ones, which would go on without the user's decision.
    pub fn clear(&mut self) {
        self.remove(|_, _| true);
    }

    /// Removes the exchanges that `source`'s row in the sidebar counts, so not the hidden ones, and
    /// like [`Self::clear`] not the paused ones.
    pub fn clear_source(&mut self, source: &Source) {
        self.remove(|filter, it| source.contains(it) && !filter.hides_exchange(it));
    }

    fn remove(&mut self, is_unwanted: impl Fn(&Filter, &Exchange) -> bool) {
        for exchange in mem::take(&mut self.exchanges) {
            if exchange.is_paused() || !is_unwanted(&self.filter, &exchange) {
                self.exchanges.push(exchange);
            } else if matches!(exchange.outcome, Outcome::Pending) {
                self.cleared.push(exchange);
            }
        }
        self.refresh();
    }

    /// Puts a cleared exchange back in its place if a breakpoint stops it. With any other outcome
    /// it is over.
    fn bring_back(&mut self, id: u64, outcome: &Outcome) -> Option<usize> {
        let place = self.cleared.iter().position(|it| it.id == id)?;
        let exchange = self.cleared.remove(place);
        if !matches!(outcome, Outcome::Paused { .. }) {
            return None;
        }
        // Those from a file have ids of their own, but their times fit in between.
        let place = |it: &Exchange| (it.started, it.id);
        let index = self
            .exchanges
            .partition_point(|it| place(it) < place(&exchange));
        self.exchanges.insert(index, exchange);
        self.refresh();
        Some(index)
    }

    /// The exchanges that `source`'s row in the sidebar counts, in the order they arrived in.
    pub fn of_source<'a>(
        &'a self,
        source: &'a Source,
    ) -> impl DoubleEndedIterator<Item = &'a Exchange> {
        self.exchanges
            .iter()
            .filter(|it| source.contains(it) && !self.filter.hides_exchange(it))
    }

    pub fn paused_len(&self) -> usize {
        self.exchanges.iter().filter(|it| it.is_paused()).count()
    }

    /// Takes out what a breakpoint holds back, for the decision about it.
    pub fn resume(&mut self, id: u64) -> Option<Paused> {
        let index = self.index_of(id)?;
        if !self.exchanges[index].is_paused() {
            return None;
        }
        match self.set_outcome(index, Outcome::Pending) {
            Outcome::Paused { paused, .. } => Some(paused),
            _ => None,
        }
    }

    /// Records `event` and returns the id of the exchange it changed. Events for cleared
    /// exchanges are dropped.
    pub fn apply(&mut self, event: Event) -> Option<u64> {
        self.body_bytes += body_bytes(&event);
        let (id, outcome) = match event {
            Event::Request {
                id,
                client,
                method,
                uri,
                message,
            } => {
                self.add(id, client, method, uri, message, Outcome::Pending);
                return Some(id);
            }
            Event::Encrypted { id, client, uri } => {
                self.add_connection(id, client, uri, Outcome::Encrypted);
                return Some(id);
            }
            Event::Rejected { id, client, uri } => {
                self.add_connection(id, client, uri, Outcome::Rejected);
                return Some(id);
            }
            Event::RequestBody { id, body } => {
                let mut exchanges = self.exchanges.iter_mut().rev().chain(&mut self.cleared);
                let exchange = exchanges.find(|it| it.id == id)?;
                exchange.request.is_arriving = false;
                match body {
                    Err(error) if matches!(exchange.outcome, Outcome::Pending) => {
                        (id, Outcome::Failed(error))
                    }
                    body => {
                        exchange.request.body = body.ok().flatten();
                        self.show_if_found(id);
                        self.drop_old_bodies();
                        return Some(id);
                    }
                }
            }
            Event::Changed { id, request } => {
                let index = self.index_of(id)?;
                let exchange = &mut self.exchanges[index];
                exchange.method = request.method;
                exchange.uri = request.uri;
                exchange.request = request.message;
                // It can belong to another domain now.
                self.refresh();
                return Some(id);
            }
            Event::Paused { id, paused } => (
                id,
                Outcome::Paused {
                    since: Instant::now(),
                    paused,
                },
            ),
            Event::Mocked { id } => {
                let index = self.index_of(id)?;
                self.exchanges[index].is_mocked = true;
                return Some(id);
            }
            Event::Rerouted { id, uri } => {
                let index = self.index_of(id)?;
                self.exchanges[index].sent_to = Some(uri);
                return Some(id);
            }
            Event::Response {
                id,
                status,
                message,
                elapsed,
            } => (
                id,
                Outcome::Response {
                    status,
                    message,
                    elapsed,
                },
            ),
            Event::ResponseBody { id, body, elapsed } => {
                let index = self.index_of(id)?;
                let Outcome::Response {
                    status, message, ..
                } = &self.exchanges[index].outcome
                else {
                    return None;
                };
                let message = Message {
                    headers: message.headers.clone(),
                    body,
                    is_arriving: false,
                };
                (
                    id,
                    Outcome::Response {
                        status: *status,
                        message,
                        elapsed,
                    },
                )
            }
            Event::Failed { id, error } => (id, Outcome::Failed(error)),
            Event::WebSocketMessage { id, message } => {
                let index = self.index_of(id)?;
                self.exchanges[index].messages.add(message);
                self.show_if_found(id);
                self.drop_old_bodies();
                return Some(id);
            }
        };

        let index = match self.index_of(id) {
            Some(index) => index,
            None => self.bring_back(id, &outcome)?,
        };
        self.set_outcome(index, outcome);
        self.drop_old_bodies();
        Some(id)
    }

    fn add_connection(&mut self, id: u64, client: Client, uri: Uri, outcome: Outcome) {
        let nothing = Message {
            headers: HeaderMap::new(),
            body: None,
            is_arriving: false,
        };
        self.add(id, client, Method::CONNECT, uri, nothing, outcome);
    }

    fn add(
        &mut self,
        id: u64,
        client: Client,
        method: Method,
        uri: Uri,
        request: Message,
        outcome: Outcome,
    ) {
        self.drop_old_exchanges();
        self.exchanges.push(Exchange {
            id,
            app: client.app,
            device: client.device,
            started: SystemTime::now(),
            method,
            uri,
            request,
            is_mocked: false,
            sent_to: None,
            outcome,
            messages: Messages::default(),
        });
        let index = self.exchanges.len() - 1;
        self.count(index);
        self.show(index);
    }

    /// Adds exchanges from a file to the others, each at its time.
    pub fn open(&mut self, exchanges: Vec<Exchange>) {
        for mut exchange in exchanges {
            exchange.id = OPENED_IDS + self.opened;
            self.opened += 1;
            self.body_bytes += exchange.body_bytes();
            self.exchanges.push(exchange);
        }
        self.exchanges.sort_by_key(|it| (it.started, it.id));
        while self.exchanges.len() > self.limits.exchanges {
            self.drop_old_exchanges();
        }
        self.drop_old_bodies();
        self.refresh();
    }

    /// Makes room for a new exchange by removing the oldest tenth, except for the paused ones.
    fn drop_old_exchanges(&mut self) {
        let most = self.limits.exchanges;
        if self.exchanges.len() < most {
            return;
        }
        // There are many more than that after the user has lowered the limit.
        let mut extra = self.exchanges.len() - most + most / 10;
        for exchange in mem::take(&mut self.exchanges) {
            if extra == 0 || exchange.is_paused() {
                self.exchanges.push(exchange);
                continue;
            }
            extra -= 1;
            if matches!(exchange.outcome, Outcome::Pending) {
                self.cleared.push(exchange);
            }
        }
        self.refresh();
    }

    /// Makes room for new bodies and messages by dropping the oldest tenth. The exchanges stay in
    /// the list without theirs.
    fn drop_old_bodies(&mut self) {
        if self.body_bytes <= self.limits.bodies {
            return;
        }
        // Less than the limit, or the next body would have it look through everything again.
        let most = self.limits.bodies - self.limits.bodies / 10;
        let mut total = 0;
        let mut kept = 0;
        let mut has_dropped = false;
        for exchange in self.exchanges.iter_mut().rev() {
            let len = exchange.messages.bytes();
            total += len;
            if total > most {
                exchange.messages.drop_first(exchange.messages.kept.len());
            } else {
                kept += len;
            }
            let response = match &mut exchange.outcome {
                Outcome::Response { message, .. } => Some(message),
                _ => None,
            };
            for message in response.into_iter().chain([&mut exchange.request]) {
                let len = message.body.as_ref().map_or(0, |body| body.len());
                total += len;
                // An empty body stays: it says that there was none.
                if total > most && len > 0 {
                    message.body = None;
                    has_dropped = true;
                } else {
                    kept += len;
                }
            }
        }
        self.body_bytes = kept;
        if has_dropped && self.sort.column == "size" {
            self.refresh();
        }
    }

    /// Returns the outcome it had before.
    fn set_outcome(&mut self, index: usize, outcome: Outcome) -> Outcome {
        // The outcome decides whether the filter matches and where the row is sorted.
        if let Some(row) = self.shown.iter().rposition(|it| *it == index) {
            self.shown.remove(row);
        }
        let previous = mem::replace(&mut self.exchanges[index].outcome, outcome);
        self.show(index);
        previous
    }

    /// Adds the row of an exchange that has just got what the search looks for.
    fn show_if_found(&mut self, id: u64) {
        if self.filter.searches_contents
            && !self.filter.search.is_empty()
            && let Some(index) = self.index_of(id)
            && !self.shown.contains(&index)
        {
            self.show(index);
        }
    }

    fn index_of(&self, id: u64) -> Option<usize> {
        self.exchanges.iter().rposition(|it| it.id == id)
    }

    fn refresh(&mut self) {
        self.devices.clear();
        self.apps.clear();
        self.hosts.clear();
        self.mac_apps.clear();
        for index in 0..self.exchanges.len() {
            self.count(index);
        }
        let mut shown: Vec<usize> = (0..self.exchanges.len())
            .filter(|index| self.filter.matches(&self.exchanges[*index]))
            .collect();
        shown.sort_by(|first, second| self.compare(*first, *second));
        self.shown = shown;
        // The selected app or domain keeps its sidebar row while it has no requests.
        match &self.filter.source {
            Source::All => {}
            Source::Device(device) => {
                self.devices.entry(device.clone()).or_default();
            }
            Source::App(app) => {
                self.apps.entry(app.clone()).or_default();
            }
            Source::Host(host) => {
                self.hosts.entry(host.clone()).or_default();
            }
            Source::Path { host, path } => {
                let host = self.hosts.entry(host.clone()).or_default();
                host.walk(path, |_| {});
            }
        }
    }

    /// Adds an exchange to the numbers in the sidebar.
    fn count(&mut self, index: usize) {
        let exchange = &self.exchanges[index];
        if self.filter.hides_exchange(exchange) {
            return;
        }
        *self.devices.entry(exchange.device.clone()).or_default() += 1;
        *self.apps.entry(exchange.app.clone()).or_default() += 1;
        if exchange.device == THIS_MAC {
            self.mac_apps.insert(exchange.app.clone());
        }
        let host = self.hosts.entry(exchange.host().to_string()).or_default();
        host.walk(exchange.uri.path(), |folder| folder.count += 1);
    }

    /// Adds an exchange's row to the list if it matches the filter.
    fn show(&mut self, index: usize) {
        if self.filter.matches(&self.exchanges[index]) {
            let row = self
                .shown
                .partition_point(|it| self.compare(*it, index).is_lt());
            self.shown.insert(row, index);
        }
    }

    fn compare(&self, first_index: usize, second_index: usize) -> Ordering {
        let first = &self.exchanges[first_index];
        let second = &self.exchanges[second_index];
        let order = match self.sort.column.as_str() {
            "method" => first.method.as_str().cmp(second.method.as_str()),
            "status" => first.status_rank().cmp(&second.status_rank()),
            "device" => first.device.cmp(&second.device),
            "host" => first.host().cmp(second.host()),
            "path" => first.path().cmp(second.path()),
            "duration" => first.elapsed().cmp(&second.elapsed()),
            "size" => first.size().cmp(&second.size()),
            _ => Ordering::Equal,
        };
        let order = order.then(first_index.cmp(&second_index));
        if self.sort.descending {
            order.reverse()
        } else {
            order
        }
    }
}

#[cfg(test)]
mod tests {
    use hudsucker::hyper::header::{CONTENT_TYPE, HeaderValue};
    use tokio::sync::oneshot::{self, error::TryRecvError};

    use super::*;
    use crate::proxy::Client;

    fn message() -> Message {
        Message {
            headers: Default::default(),
            body: None,
            is_arriving: false,
        }
    }

    fn request_to(id: u64, app: &str, url: &'static str) -> Event {
        Event::Request {
            id,
            client: Client {
                app: app.to_string(),
                device: "A-1".to_string(),
                is_emulator: false,
            },
            method: Method::GET,
            uri: Uri::from_static(url),
            message: message(),
        }
    }

    fn request(id: u64) -> Event {
        request_to(id, "Shop", "https://example.com/users?page=2")
    }

    fn response(id: u64) -> Event {
        Event::Response {
            id,
            status: StatusCode::NOT_FOUND,
            message: message(),
            elapsed: Duration::from_millis(42),
        }
    }

    fn shown_ids(table: &ExchangeTable) -> Vec<u64> {
        (0..table.shown_len())
            .map(|row| table.shown(row).id)
            .collect()
    }

    #[test]
    fn matches_responses_to_their_requests() {
        let mut table = ExchangeTable::default();
        table.apply(request(0));
        table.apply(request(1));

        assert_eq!(table.apply(response(0)), Some(0));

        let Outcome::Response {
            status, elapsed, ..
        } = &table.shown(0).outcome
        else {
            panic!("expected a response");
        };
        assert_eq!(*status, StatusCode::NOT_FOUND);
        assert_eq!(*elapsed, Duration::from_millis(42));
        assert!(matches!(table.find("1").unwrap().outcome, Outcome::Pending));
    }

    #[test]
    fn drops_responses_to_cleared_requests() {
        let mut table = ExchangeTable::default();
        table.apply(request(0));
        table.clear();

        assert_eq!(table.apply(response(0)), None);
        assert_eq!(table.len(), 0);
    }

    #[test]
    fn shows_paused_exchanges_whatever_the_filter_says() {
        let mut table = ExchangeTable::default();
        table.apply(request(0));
        table.apply(request(1));
        table.update_filter(|filter| filter.only_errors = true);
        assert!(shown_ids(&table).is_empty());

        let (sender, _receiver) = oneshot::channel();
        let paused = Paused::Request(sender);
        assert_eq!(table.apply(Event::Paused { id: 1, paused }), Some(1));
        assert_eq!(shown_ids(&table), [1]);
        assert_eq!(table.paused_len(), 1);

        assert!(table.resume(1).is_some());
        assert!(shown_ids(&table).is_empty());
        assert!(table.resume(1).is_none());
    }

    #[test]
    fn a_refused_websocket_is_a_plain_response() {
        let mut table = ExchangeTable::default();
        let mut request = request(1);
        if let Event::Request { message, .. } = &mut request {
            let protocol = HeaderValue::from_static("websocket");
            message.headers.insert(UPGRADE, protocol);
        }
        table.apply(request);
        assert!(table.shown(0).is_websocket());

        table.apply(response(1));
        assert!(!table.shown(0).is_websocket());
    }

    #[test]
    fn lists_connections_that_passed_through_unread() {
        let mut table = ExchangeTable::default();
        table.apply(request(0));
        table.apply(Event::Encrypted {
            id: 1,
            client: Client {
                app: "Mail".into(),
                device: THIS_MAC.into(),
                is_emulator: false,
            },
            uri: Uri::from_static("https://mail.example.com:443"),
        });

        assert_eq!(shown_ids(&table), [0, 1]);
        assert_eq!(table.shown(1).host(), "mail.example.com");
        assert!(table.shown(1).is_encrypted());
        assert!(table.is_mac_app("Mail") && !table.is_mac_app("Shop"));
        assert!(table.has_several_devices());
        table.update_filter(|filter| filter.only_errors = true);
        assert!(shown_ids(&table).is_empty());
    }

    #[test]
    fn lists_rejected_certificates_as_errors() {
        let mut table = ExchangeTable::default();
        table.apply(request(0));
        table.apply(Event::Rejected {
            id: 1,
            client: Client {
                app: "Bank".into(),
                device: "A-1".into(),
                is_emulator: false,
            },
            uri: Uri::from_static("https://api.bank.example:443"),
        });

        assert!(table.shown(1).is_connection() && !table.shown(1).is_encrypted());
        table.update_filter(|filter| filter.only_errors = true);
        assert_eq!(shown_ids(&table), [1]);
    }

    #[test]
    fn keeps_paused_exchanges_when_cleared() {
        let mut table = ExchangeTable::default();
        table.apply(request(0));
        table.apply(request(1));
        let (sender, mut receiver) = oneshot::channel();
        let paused = Paused::Request(sender);
        table.apply(Event::Paused { id: 1, paused });

        table.clear_source(&Source::App("Shop".into()));
        assert_eq!(shown_ids(&table), [1]);
        table.clear();
        assert_eq!(shown_ids(&table), [1]);
        // Nothing has let the request go on.
        assert_eq!(receiver.try_recv().unwrap_err(), TryRecvError::Empty);
    }

    #[test]
    fn brings_back_a_cleared_exchange_that_a_breakpoint_stops() {
        let mut table = ExchangeTable::default();
        for id in 0..3 {
            table.apply(request(id));
        }
        table.clear();
        table.apply(request(3));
        assert_eq!(shown_ids(&table), [3]);

        let body = Ok(Some(Bytes::from_static(b"hello")));
        table.apply(Event::RequestBody { id: 1, body });
        let (sender, _receiver) = oneshot::channel();
        let paused = Paused::Response {
            status: StatusCode::OK,
            message: message(),
            sender,
        };
        assert_eq!(table.apply(Event::Paused { id: 1, paused }), Some(1));
        assert_eq!(shown_ids(&table), [1, 3]);
        assert_eq!(table.len(), 2);
        assert_eq!(table.shown(0).request.body.as_ref().unwrap(), "hello");

        // The others stay away and are forgotten once they are over.
        assert_eq!(table.apply(response(0)), None);
        assert_eq!(shown_ids(&table), [1, 3]);
        let cleared: Vec<_> = table.cleared.iter().map(|it| it.id).collect();
        assert_eq!(cleared, [2]);
    }

    #[test]
    fn leaves_out_the_default_port() {
        let mut table = ExchangeTable::default();
        table.apply(request_to(0, "Shop", "https://example.com:443/a?b=c"));
        table.apply(request_to(1, "Shop", "http://localhost:3000/"));

        assert_eq!(table.shown(0).url(), "https://example.com/a?b=c");
        assert_eq!(table.shown(1).url(), "http://localhost:3000/");
    }

    #[test]
    fn filters_by_source_and_address() {
        let mut table = ExchangeTable::default();
        table.apply(request_to(0, "Shop", "https://api.example.com/Users"));
        table.apply(request_to(1, "Maps", "https://api.example.com/tiles"));
        table.apply(request_to(2, "Shop", "https://cdn.example.com/users.png"));

        table.update_filter(|filter| filter.source = Source::App("Shop".into()));
        assert_eq!(shown_ids(&table), [0, 2]);

        table.update_filter(|filter| filter.source = Source::Host("api.example.com".into()));
        assert_eq!(shown_ids(&table), [0, 1]);

        table.update_filter(|filter| filter.search = "users".into());
        assert_eq!(shown_ids(&table), [0]);
        assert_eq!(table.apps()["Shop"], 2);

        table.clear();
        assert_eq!(table.hosts()["api.example.com"].count, 0);
    }

    #[test]
    fn adds_errors_in_order_as_they_arrive() {
        let mut table = ExchangeTable::default();
        table.update_filter(|filter| filter.only_errors = true);
        for id in 0..3 {
            table.apply(request(id));
        }
        assert_eq!(table.shown_len(), 0);

        table.apply(response(2));
        table.apply(response(0));

        assert_eq!(shown_ids(&table), [0, 2]);
    }

    #[test]
    fn keeps_the_list_sorted_as_responses_arrive() {
        let mut table = ExchangeTable::default();
        for id in 0..3 {
            table.apply(request(id));
        }
        table.sort("duration", true);
        let elapsed = [20, 30, 10];
        for (id, millis) in (0..).zip(elapsed) {
            table.apply(Event::Response {
                id,
                status: StatusCode::OK,
                message: message(),
                elapsed: Duration::from_millis(millis),
            });
        }
        table.apply(request(3));
        assert_eq!(shown_ids(&table), [1, 0, 2, 3]);

        table.sort("started", true);
        assert_eq!(shown_ids(&table), [3, 2, 1, 0]);
    }

    #[test]
    fn filters_by_column_values() {
        let mut table = ExchangeTable::default();
        table.apply(request(0));
        table.apply(request(1));
        table.update_filter(|filter| filter.toggle_value("status", "4xx"));
        assert_eq!(table.shown_len(), 0);

        table.apply(response(1));
        assert_eq!(shown_ids(&table), [1]);

        table.update_filter(|filter| filter.toggle_value("method", "POST"));
        assert_eq!(table.shown_len(), 0);
        table.update_filter(Filter::clear_all_values);
        assert_eq!(shown_ids(&table), [0, 1]);
    }

    #[test]
    fn puts_exchanges_from_a_file_at_their_time() {
        let mut table = ExchangeTable::default();
        table.apply(request(0));
        let exchange = |started, text: &'static str| Exchange {
            id: 0,
            app: "Shop".into(),
            device: "A-1".into(),
            started,
            method: Method::GET,
            uri: Uri::from_static("https://example.com/old"),
            request: Message {
                body: Some(Bytes::from(text)),
                ..message()
            },
            is_mocked: false,
            sent_to: None,
            outcome: Outcome::Failed("refused".into()),
            messages: Messages::default(),
        };
        let now = SystemTime::now();
        let hour = Duration::from_secs(3600);
        table.open(vec![
            exchange(now + hour, "later"),
            exchange(now - hour, "earlier"),
        ]);
        table.open(vec![exchange(now - 2 * hour, "first")]);

        let ids = shown_ids(&table);
        assert_eq!(ids, [OPENED_IDS + 2, OPENED_IDS + 1, 0, OPENED_IDS]);
        assert_eq!(table.body_bytes, "laterearlierfirst".len());
        assert_eq!(table.len(), 4);
        // The proxy goes on with its own.
        table.apply(response(0));
        assert!(table.find("0").unwrap().elapsed().is_some());
    }

    #[test]
    fn searches_headers_bodies_and_messages() {
        let mut table = ExchangeTable::default();
        for id in 0..5 {
            table.apply(request(id));
        }
        let mut in_header = message();
        in_header
            .headers
            .insert("x-user", HeaderValue::from_static("Ada"));
        let mut in_body = message();
        in_body.body = Some(Bytes::from(r#"{"name":"ADA"}"#));
        for (id, message) in [(1, in_header), (2, in_body)] {
            table.apply(Event::Response {
                id,
                status: StatusCode::OK,
                message,
                elapsed: Duration::ZERO,
            });
        }

        table.update_filter(|filter| filter.search = "ada".into());
        assert_eq!(table.shown_len(), 0);
        table.update_filter(|filter| filter.searches_contents = true);
        assert_eq!(shown_ids(&table), [1, 2]);

        table.update_filter(|filter| filter.search = r#"{"NAME":"#.into());
        assert_eq!(shown_ids(&table), [2]);
        table.update_filter(|filter| filter.search = "ada".into());

        // What comes later is found too.
        table.apply(Event::RequestBody {
            id: 3,
            body: Ok(Some(Bytes::from("name=ada"))),
        });
        table.apply(Event::WebSocketMessage {
            id: 4,
            message: WebSocketMessage {
                is_from_app: false,
                closes: false,
                data: Bytes::from("hello Ada"),
                at: SystemTime::now(),
            },
        });
        assert_eq!(shown_ids(&table), [1, 2, 3, 4]);

        table.update_filter(|filter| filter.searches_contents = false);
        assert_eq!(table.shown_len(), 0);
    }

    #[test]
    fn takes_a_very_long_search() {
        let mut filter = Filter {
            search: r#"{"name":"Alan"},"#.repeat(20_000),
            ..Default::default()
        };
        filter.update_pattern();
        assert!(filter.pattern.is_some());
    }

    #[test]
    fn finds_every_turkish_i() {
        let mut filter = Filter::default();
        for search in ["istanbul", "ISTANBUL", "İstanbul", "ıstanbul"] {
            filter.search = search.into();
            filter.update_pattern();
            let pattern = filter.pattern.as_ref().unwrap();
            assert!(pattern.is_match("İSTANBUL".as_bytes()) && pattern.is_match(b"Istanbul"));
        }
    }

    #[test]
    fn filters_by_type_speed_and_mocks() {
        let mut table = ExchangeTable::default();
        for (id, content_type, millis) in [
            (0, "application/problem+json", 200),
            (1, "image/png", 1500),
            (2, "text/html", 1500),
        ] {
            table.apply(request(id));
            let mut message = message();
            let content_type = HeaderValue::from_static(content_type);
            message.headers.insert(CONTENT_TYPE, content_type);
            if id == 2 {
                table.apply(Event::Mocked { id });
            }
            table.apply(Event::Response {
                id,
                status: StatusCode::OK,
                message,
                elapsed: Duration::from_millis(millis),
            });
        }
        table.apply(request(3));

        table.update_filter(|filter| filter.toggle_value("type", "JSON"));
        assert_eq!(shown_ids(&table), [0]);
        table.update_filter(|filter| filter.toggle_value("type", "Images"));
        assert_eq!(shown_ids(&table), [0, 1]);
        table.update_filter(|filter| filter.only_slow = true);
        assert_eq!(shown_ids(&table), [1]);
        assert!(table.filter().is_narrowed());

        table.update_filter(Filter::widen);
        assert_eq!(shown_ids(&table), [0, 1, 2, 3]);
        assert!(!table.filter().is_narrowed());
        table.update_filter(|filter| filter.only_mocked = true);
        assert_eq!(shown_ids(&table), [2]);
    }

    #[test]
    fn hides_a_domain_with_its_subdomains() {
        let mut table = ExchangeTable::default();
        table.apply(request_to(0, "Shop", "https://apple.com/"));
        table.apply(request_to(1, "Shop", "https://gsp.ls.apple.com/"));
        table.apply(request_to(2, "Shop", "https://pineapple.com/"));

        table.update_filter(|filter| {
            filter.hidden_domains.insert("apple.com".into());
        });

        assert_eq!(shown_ids(&table), [2]);
        assert_eq!(table.len(), 1);
        table.apply(request_to(3, "Shop", "https://www.apple.com/"));
        assert_eq!(shown_ids(&table), [2]);
    }

    #[test]
    fn groups_a_domain_by_path() {
        let mut table = ExchangeTable::default();
        table.apply(request_to(0, "Shop", "https://example.com/v1/users?page=2"));
        table.apply(request_to(1, "Shop", "https://example.com/v1/users/7/"));
        table.apply(request_to(2, "Shop", "https://example.com/v1/users2"));
        table.apply(request_to(3, "Shop", "https://example.com/"));
        let folder = |path: &str| Source::Path {
            host: "example.com".into(),
            path: path.into(),
        };
        let count = |table: &ExchangeTable, source| table.folder(&source).map(|it| it.count);

        assert_eq!(count(&table, Source::Host("example.com".into())), Some(4));
        assert_eq!(count(&table, folder("/v1")), Some(3));
        assert_eq!(count(&table, folder("/v1/users")), Some(2));
        assert_eq!(count(&table, folder("/v1/users/7")), Some(1));
        assert_eq!(count(&table, folder("/v2")), None);

        table.update_filter(|filter| filter.source = folder("/v1/users"));
        assert_eq!(shown_ids(&table), [0, 1]);
        table.clear();
        assert_eq!(count(&table, folder("/v1/users")), Some(0));
    }

    #[test]
    fn hides_an_app() {
        let mut table = ExchangeTable::default();
        table.apply(request_to(0, "Shop", "https://example.com/"));
        table.apply(request_to(1, "Maps", "https://example.com/"));

        table.update_filter(|filter| {
            filter.hidden_apps.insert("Maps".into());
        });

        assert_eq!(shown_ids(&table), [0]);
        assert_eq!(table.hosts()["example.com"].count, 1);
        assert!(!table.apps().contains_key("Maps"));
    }

    #[test]
    fn clears_only_what_a_source_shows() {
        let mut table = ExchangeTable::default();
        table.apply(request_to(0, "Shop", "https://example.com/"));
        table.apply(request_to(1, "Maps", "https://example.com/"));
        table.apply(request_to(2, "Shop", "https://apple.com/"));
        table.update_filter(|filter| {
            filter.hidden_domains.insert("apple.com".into());
        });
        let shop = Source::App("Shop".into());
        assert!(table.of_source(&shop).map(|it| it.id).eq([0]));

        table.clear_source(&shop);
        assert_eq!(shown_ids(&table), [1]);
        table.update_filter(|filter| filter.hidden_domains.clear());
        assert_eq!(shown_ids(&table), [1, 2]);
    }

    #[test]
    fn adds_bodies_that_arrive_later() {
        let mut table = ExchangeTable::default();
        table.apply(request(0));
        table.apply(response(0));
        table.apply(Event::RequestBody {
            id: 0,
            body: Ok(Some("sent".into())),
        });
        table.apply(Event::ResponseBody {
            id: 0,
            body: Some("received".into()),
            elapsed: Duration::from_millis(99),
        });

        let exchange = table.shown(0);
        assert_eq!(exchange.request.body.as_ref().unwrap(), "sent");
        assert_eq!(exchange.size(), Some(8));
        assert_eq!(exchange.elapsed(), Some(Duration::from_millis(99)));

        // A request that breaks off gets no response anymore.
        table.apply(request(1));
        table.apply(Event::RequestBody {
            id: 1,
            body: Err("broken".to_string()),
        });
        assert!(table.shown(1).is_error());
    }

    #[test]
    fn drops_the_oldest_bodies_to_save_memory() {
        // The copies share their memory.
        let body = Bytes::from(vec![0; MAX_BODIES / 4]);
        let mut table = ExchangeTable::default();
        for id in 0..6 {
            table.apply(request(id));
            table.apply(Event::Response {
                id,
                status: StatusCode::OK,
                message: Message {
                    headers: Default::default(),
                    body: Some(body.clone()),
                    is_arriving: false,
                },
                elapsed: Duration::ZERO,
            });
        }

        let kept: Vec<_> = table.all().iter().map(|it| it.size().is_some()).collect();
        assert_eq!(kept, [false, false, true, true, true, true]);
    }

    #[test]
    fn remembers_that_a_request_had_no_body_when_it_drops_bodies() {
        let body = Bytes::from(vec![0; MAX_BODIES / 2 + 1]);
        let mut table = ExchangeTable::default();
        for id in 0..2 {
            let Event::Request {
                id,
                client,
                method,
                uri,
                ..
            } = request(id)
            else {
                unreachable!();
            };
            let empty = Message {
                body: Some(Bytes::new()),
                ..message()
            };
            table.apply(Event::Request {
                id,
                client,
                method,
                uri,
                message: empty,
            });
            table.apply(Event::Response {
                id,
                status: StatusCode::OK,
                message: Message {
                    body: Some(body.clone()),
                    ..message()
                },
                elapsed: Duration::ZERO,
            });
        }

        let oldest = table.find("0").unwrap();
        assert_eq!(oldest.size(), None);
        assert_eq!(oldest.request.body.as_ref().unwrap(), "");
    }

    #[test]
    fn keeps_the_newest_messages_of_a_websocket() {
        let mut table = ExchangeTable::default();
        table.apply(request(1));
        let message = |number: usize| Event::WebSocketMessage {
            id: 1,
            message: WebSocketMessage {
                is_from_app: true,
                closes: false,
                data: number.to_string().into(),
                at: SystemTime::now(),
            },
        };

        for number in 0..=MAX_MESSAGES {
            assert_eq!(table.apply(message(number)), Some(1));
        }

        let messages = &table.find("1").unwrap().messages;
        assert_eq!(messages.dropped, MAX_MESSAGES / 10);
        assert_eq!(messages.dropped + messages.kept.len(), MAX_MESSAGES + 1);
        assert_eq!(messages.kept[0].data, messages.dropped.to_string());
    }

    #[test]
    fn removes_the_oldest_exchanges_when_there_are_too_many() {
        let mut table = ExchangeTable::default();
        for id in 0..MAX_EXCHANGES as u64 + 1 {
            table.apply(request(id));
            if id > 0 {
                table.apply(response(id));
            }
        }

        let first = MAX_EXCHANGES as u64 / 10;
        assert_eq!(table.all().len(), MAX_EXCHANGES - first as usize + 1);
        assert_eq!(table.all()[0].id, first);
        assert_eq!(table.shown(0).id, first);
        // A breakpoint can still stop the one that was waiting for its response.
        let (sender, _decision) = oneshot::channel();
        let paused = Paused::Request(sender);
        assert_eq!(table.apply(Event::Paused { id: 0, paused }), Some(0));
        assert_eq!(table.all()[0].id, 0);
    }

    #[test]
    fn makes_room_after_the_limit_was_lowered() {
        let mut table = ExchangeTable::default();
        for id in 0..50 {
            table.apply(request(id));
        }
        table.limits.exchanges = 20;
        assert_eq!(table.all().len(), 50);

        table.apply(request(50));

        assert_eq!(table.all().len(), 19);
        assert_eq!(table.all()[0].id, 32);
    }
}
