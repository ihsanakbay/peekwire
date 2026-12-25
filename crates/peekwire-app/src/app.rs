//! The window: its state, what the controls do to it, and how its panes are laid out.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::PathBuf,
    sync::mpsc::Sender,
    time::{Duration, SystemTime},
};

use anyhow::anyhow;
use hudsucker::hyper::http::uri::Scheme;
use rune::{
    AppHandle, Color, ColorScheme, Cx, El, FileDialogOptions, KeyEvent, LiveRegion,
    LoginItemStatus, PointerPress, ShortcutId, SystemMaterial, TextEdit, Tx, col, el,
    image::ImageCache, row,
};
use rune_kit::{
    Button, ButtonMetrics, ButtonVariant, CopyButton, CopyButtonState, IconButtonMetrics, Kit,
    PopupBackdrop, Radius, SegmentedMetrics, SortDir, SplitPane, TableState, shell::Reorder,
};

use crate::{
    exchanges::{
        har::{har, read_har},
        table::{Exchange, ExchangeTable, Filter, Source},
    },
    proxy::{Event, THIS_MAC},
    saved::{
        breakpoints::Breakpoints,
        local_servers::{LocalServer, LocalServers},
        mocks::Mocks,
        pins::Pins,
        read_apps::ReadApps,
        reroutes::Reroutes,
        settings::Settings,
        slowdowns::Slowdowns,
        usage::Usage,
    },
    simulator::Device,
    time::local_date,
    ui::{
        contact::Contact,
        detail::{DETAIL_KEY, Detail, Section, Side, detail_pane},
        dialogs::{
            android_setup::android_setup_dialog,
            breakpoint_editor::{BreakpointEditor, breakpoint_dialog},
            claude_setup::claude_setup_dialog,
            compare::{Comparison, comparison_dialog},
            form::MessageForm,
            local_server_editor::{LocalServerEditor, local_server_dialog},
            mock_editor::{MockEditor, mock_dialog},
            name_editor::{NameEditor, name_dialog},
            quick_open::{QuickOpen, quick_open_dialog},
            reroute_editor::{RerouteEditor, reroute_dialog},
            slowdown_editor::{SlowdownEditor, slowdown_dialog},
        },
        filter_bar::with_filter_bar,
        find::{FIND_KEY, Matches, reveal_match},
        notice::notice,
        paused::{draft, paused_side},
        requests::{empty_state, request_list, with_column_menu},
        settings::SettingsWindow,
        sidebar::{HIDDEN_SECTION, sidebar},
        toolbar::{SEARCH_KEY, toolbar},
    },
    updates::Updates,
};

/// How much of the window the sidebar takes, and how much of the rest the table takes, until the
/// user drags the gaps beside them. A double click on a gap brings these back.
const SIDEBAR_RATIO: f32 = 0.17;
const TABLE_RATIO: f32 = 0.64;
/// How wide the strip is that takes hold of a gap, in points.
const HANDLE_SIZE: f32 = 10.;
/// A corner radius that makes full circles and capsules: Rune takes no more than half the height.
pub const ROUND: f32 = 999.;
/// The room around and between the cards.
pub const CARD_GAP: f32 = 6.;

/// What the user asks for that takes a while and happens away from the window.
#[derive(Debug, PartialEq)]
pub enum Change {
    /// Connects (`true`) or disconnects the simulators.
    ConnectSimulators(bool),
    /// Starts or stops recording the apps on this Mac.
    RecordMac(bool),
    /// Has this Mac trust the certificate, so that the https requests of this app can be read.
    ReadApp(String),
    /// Stands in for those of these servers that are on, and for no others.
    StandIn(Vec<LocalServer>),
    /// Lets Claude Code in (`true`) or shuts it out.
    ConnectClaude(bool),
    /// Finds out whether macOS opens Peekwire when the user logs in.
    CheckLoginItem,
    /// Has macOS open Peekwire when the user logs in (`true`) or no longer do so.
    OpenAtLogin(bool),
    /// Finds out whether this Mac trusts the certificate.
    CheckCertificate,
    /// Shows the file with the certificate in the Finder.
    ShowCertificate,
    /// Has this Mac no longer trust the certificate.
    DistrustCertificate,
}

/// Whether the simulators' traffic goes through the proxy.
#[derive(Clone, PartialEq)]
pub enum SimulatorStatus {
    Disconnected,
    /// Connecting or disconnecting.
    Switching,
    /// Connects simulators as they start, but none is running.
    Waiting,
    Connected {
        devices: Vec<Device>,
    },
    Failed(String),
}

/// What the open context menu acts on.
pub enum MenuTarget {
    /// The selected request.
    Request,
    /// A row of the sidebar.
    Source(Source),
    /// The id of a column.
    Column(String),
    /// The place of a mock in the list.
    Mock(usize),
    /// The name of a group of mocks.
    MockGroup(String),
    /// The scenario of a group.
    Scenario { group: String, name: String },
    /// The place of a breakpoint in the list.
    Breakpoint(usize),
    /// The place of a slowdown in the list.
    Slowdown(usize),
    /// The place of a reroute in the list.
    Reroute(usize),
    /// The place of a local server in the list.
    LocalServer(usize),
}

pub struct Peekwire {
    /// Where the proxy listens, or why it could not start.
    pub status: String,
    pub simulator: SimulatorStatus,
    /// The name of every simulator so far, by what identifies it.
    device_names: BTreeMap<String, String>,
    /// `None` without a running proxy.
    pub changes: Option<Sender<Change>>,
    /// Whether the requests of the apps on this Mac are recorded too.
    pub records_mac: bool,
    /// Those of them whose https requests are read.
    pub read_apps: ReadApps,
    /// Whether new requests are added to the list. The proxy forwards them either way. Those that a
    /// breakpoint stops are always added, because they wait for the user.
    pub is_recording: bool,
    pub exchanges: ExchangeTable,
    pub table: TableState,
    pub search: TextEdit,
    pub menu: Option<(MenuTarget, PointerPress)>,
    /// Whether the menu of the toolbar is open.
    pub shows_actions: bool,
    /// Whether a menu shows the ready-made mocks beside it.
    pub shows_quick_mocks: bool,
    /// Whether the menu that adds filters is open.
    pub adds_filter: bool,
    /// The column whose values that menu shows beside it.
    pub filter_column: Option<&'static str>,
    pub shows_sidebar: bool,
    /// The titles of the sidebar sections whose rows are out of sight.
    pub collapsed_sections: BTreeSet<&'static str>,
    /// The domains and folders whose folders the sidebar shows.
    pub open_folders: BTreeSet<Source>,
    /// The one closed last, which still shows its folders while they slide away.
    pub closed_folder: Option<Source>,
    pub pins: Pins,
    pub mocks: Mocks,
    pub mock_editor: MockEditor,
    /// The mock that is dragged to another place in the sidebar, for each group.
    pub mock_orders: BTreeMap<String, Reorder>,
    /// The groups of mocks whose rows are out of sight.
    pub closed_groups: BTreeSet<String>,
    /// Names scenarios and groups of mocks.
    pub name_editor: NameEditor,
    pub breakpoints: Breakpoints,
    pub breakpoint_editor: BreakpointEditor,
    pub slowdowns: Slowdowns,
    pub slowdown_editor: SlowdownEditor,
    pub reroutes: Reroutes,
    pub reroute_editor: RerouteEditor,
    /// The servers on this Mac that Peekwire stands in for.
    pub local_servers: LocalServers,
    /// Those of them that are on, but whose port could not be opened.
    pub closed_servers: Vec<LocalServer>,
    pub local_server_editor: LocalServerEditor,
    pub comparison: Comparison,
    pub quick_open: QuickOpen,
    pub shows_android_setup: bool,
    pub shows_claude_setup: bool,
    /// What the user runs to connect Claude Code. `None` while it cannot connect.
    pub claude_command: Option<String>,
    pub settings: Settings,
    /// Where the settings are saved. `None` keeps them only until Peekwire quits.
    pub settings_file: Option<PathBuf>,
    pub settings_window: SettingsWindow,
    pub updates: Updates,
    pub usage: Usage,
    pub contact: Contact,
    /// Whether macOS opens Peekwire when the user logs in. `None` until it was asked.
    pub login_item: Option<LoginItemStatus>,
    /// Whether this Mac trusts the certificate. `None` until it was asked, and while that changes.
    pub trusts_certificate: Option<bool>,
    /// Registers the shortcut that works in any app. `None` in tests.
    pub app: Option<AppHandle<Peekwire>>,
    /// The shortcut from the settings, once macOS has accepted it.
    pub registered_shortcut: Option<ShortcutId>,
    /// The devices with an app that accepted the certificate: only then an https request arrives.
    pub trusting_devices: BTreeSet<String>,
    /// The edits to the paused exchanges, by id.
    pub drafts: BTreeMap<u64, MessageForm>,
    pub side: Side,
    pub section: Section,
    /// What the detail pane shows for the selected exchange.
    pub detail: Option<Detail>,
    /// Decodes the images that the detail pane shows, away from the UI thread.
    images: ImageCache,
    /// The text in the search field of the detail pane.
    pub find: TextEdit,
    /// Whether the last click was in the detail pane, whose read-only text does not take the focus.
    pub clicked_in_detail: bool,
    /// The key of the copy button that was used last, and whether it still says so.
    copied: (&'static str, CopyButtonState),
    /// Why the last export or change did not work.
    pub error: Option<String>,
    pub sidebar_ratio: f32,
    pub table_ratio: f32,
    /// Where the layout is saved. `None` keeps it only until Peekwire quits.
    pub layout_file: Option<PathBuf>,
}

impl Peekwire {
    pub fn new(
        status: String,
        changes: Option<Sender<Change>>,
        pins: Pins,
        mocks: Mocks,
        breakpoints: Breakpoints,
        images: ImageCache,
    ) -> Self {
        let mut table = TableState::new();
        table.set_sort("started", SortDir::Ascending);
        Self {
            status,
            simulator: SimulatorStatus::Disconnected,
            device_names: BTreeMap::new(),
            changes,
            records_mac: false,
            read_apps: ReadApps::default(),
            is_recording: true,
            exchanges: ExchangeTable::default(),
            table,
            search: TextEdit::new(""),
            menu: None,
            shows_actions: false,
            shows_quick_mocks: false,
            adds_filter: false,
            filter_column: None,
            shows_sidebar: true,
            collapsed_sections: BTreeSet::from([HIDDEN_SECTION]),
            open_folders: BTreeSet::new(),
            closed_folder: None,
            pins,
            mocks,
            mock_editor: MockEditor::default(),
            mock_orders: BTreeMap::new(),
            closed_groups: BTreeSet::new(),
            name_editor: NameEditor::default(),
            breakpoints,
            breakpoint_editor: BreakpointEditor::default(),
            slowdowns: Slowdowns::default(),
            slowdown_editor: SlowdownEditor::default(),
            reroutes: Reroutes::default(),
            reroute_editor: RerouteEditor::default(),
            local_servers: LocalServers::default(),
            closed_servers: Vec::new(),
            local_server_editor: LocalServerEditor::default(),
            comparison: Comparison::default(),
            quick_open: QuickOpen::default(),
            shows_android_setup: false,
            shows_claude_setup: false,
            claude_command: None,
            settings: Settings::default(),
            settings_file: None,
            settings_window: SettingsWindow::default(),
            updates: Updates::default(),
            usage: Usage::default(),
            contact: Contact::default(),
            login_item: None,
            trusts_certificate: None,
            app: None,
            registered_shortcut: None,
            trusting_devices: BTreeSet::new(),
            drafts: BTreeMap::new(),
            side: Side::Response,
            section: Section::Body,
            detail: None,
            images,
            find: TextEdit::new(""),
            clicked_in_detail: false,
            copied: Default::default(),
            error: None,
            sidebar_ratio: SIDEBAR_RATIO,
            table_ratio: TABLE_RATIO,
            layout_file: None,
        }
    }

    pub fn handle_event(&mut self, event: Event) {
        if let Event::Request { client, uri, .. } = &event
            && uri.scheme() == Some(&Scheme::HTTPS)
        {
            self.trusting_devices.insert(client.device.clone());
        }
        // Responses still come in while stopped: they belong to requests already in the list.
        let is_wanted = match &event {
            _ if self.is_recording => true,
            Event::Request { method, uri, .. } => {
                let breakpoints = self.breakpoints.list();
                breakpoints.iter().any(|it| it.stops_any(method, uri))
            }
            Event::Encrypted { .. } | Event::Rejected { .. } => false,
            _ => true,
        };
        if !is_wanted {
            return;
        }
        let is_paused = matches!(event, Event::Paused { .. });
        let Some(id) = self.exchanges.apply(event) else {
            return;
        };
        let row_id = id.to_string();
        // Other events may still follow, when the user has already begun to edit.
        if is_paused && let Some(draft) = self.exchanges.find(&row_id).and_then(draft) {
            self.drafts.insert(id, draft);
        }
        if self.table.is_selected(&row_id) {
            self.refresh_detail();
        }
    }

    pub fn set_simulator_status(&mut self, status: SimulatorStatus) {
        if let SimulatorStatus::Connected { devices } = &status {
            let names = devices.iter().cloned().map(|it| (it.udid, it.name));
            self.device_names.extend(names);
        }
        self.simulator = status;
    }

    /// What to call the simulator with `udid`, or this Mac.
    pub fn device_name(&self, udid: &str) -> &str {
        match udid {
            "" => return "Unknown device",
            THIS_MAC => return "This Mac",
            _ => {}
        }
        self.device_names
            .get(udid)
            .map_or("Simulator", String::as_str)
    }

    pub fn switch_simulator(&mut self, connect: bool) {
        if self.ask_for(Change::ConnectSimulators(connect)) {
            self.simulator = SimulatorStatus::Switching;
        }
    }

    pub fn toggle_mac(&mut self) {
        if self.ask_for(Change::RecordMac(!self.records_mac)) {
            self.records_mac = !self.records_mac;
        }
    }

    pub fn reads_app(&self, app: &str) -> bool {
        self.read_apps.list().iter().any(|it| it == app)
    }

    /// Starts or stops reading the https requests of an app on this Mac.
    pub fn toggle_reading(&mut self, app: &str) {
        self.error = None;
        if self.reads_app(app) {
            self.read_apps.update(|apps| apps.retain(|it| it != app));
        } else {
            self.ask_for(Change::ReadApp(app.to_string()));
        }
    }

    /// Goes on with [`Self::toggle_reading`] once the Mac trusts the certificate or refused to.
    pub fn read_app(&mut self, app: String, trusted: anyhow::Result<()>) {
        if trusted.is_ok() {
            self.trusts_certificate = Some(true);
        }
        match trusted {
            Ok(()) if self.reads_app(&app) => {}
            Ok(()) => self.read_apps.update(|apps| apps.push(app)),
            Err(error) => self.error = Some(format!("Could not trust the certificate: {error:#}")),
        }
    }

    /// Changes the local servers and opens or closes their ports to match.
    pub fn update_local_servers(&mut self, change: impl FnOnce(&mut Vec<LocalServer>)) {
        self.error = None;
        self.local_servers.update(change);
        let servers = self.local_servers.list().clone();
        self.ask_for(Change::StandIn(servers));
    }

    pub fn ask_for(&self, change: Change) -> bool {
        let changes = self.changes.as_ref();
        changes.is_some_and(|it| it.send(change).is_ok())
    }

    pub fn toggle_recording(&mut self) {
        self.is_recording = !self.is_recording;
    }

    pub fn clear(&mut self) {
        self.exchanges.clear();
        self.refresh_detail();
    }

    pub fn clear_source(&mut self, source: &Source) {
        self.exchanges.clear_source(source);
        self.refresh_detail();
    }

    /// Asks where to save the requests of `source` and writes them there.
    pub fn export(&mut self, source: Source, tx: &mut Tx) {
        let name = match &source {
            Source::All => &format!("Peekwire {}", local_date(SystemTime::now())),
            Source::Device(udid) => self.device_name(udid),
            Source::App(name) | Source::Host(name) => name.as_str(),
            Source::Path { host, path } => &format!("{host}{path}"),
        };
        let options = FileDialogOptions {
            file_name: Some(format!("{}.har", name.replace('/', "-"))),
            ..FileDialogOptions::new()
        };
        self.error = None;
        tx.save_file(options, move |state: &mut Self, answer, _| {
            let saved = match answer {
                Ok(None) => return,
                Ok(Some(path)) => {
                    let exchanges = state.exchanges.of_source(&source);
                    let har = har(exchanges, |udid| state.device_name(udid));
                    fs::write(path, har).map_err(|error| error.to_string())
                }
                Err(error) => Err(error.0),
            };
            state.error = saved
                .err()
                .map(|error| format!("Could not export: {error}"));
        });
    }

    /// Asks for a file that [`Self::export`] or another tool wrote, and adds its requests to the
    /// list.
    pub fn open_session(&mut self, tx: &mut Tx) {
        self.error = None;
        let options = FileDialogOptions::new().filter("HTTP Archive", &["har"]);
        tx.open_file(options, |state: &mut Self, answer, _| {
            let opened = match answer {
                Ok(None) => return,
                Ok(Some(path)) => fs::read(path)
                    .map_err(anyhow::Error::from)
                    .and_then(|file| read_har(&file)),
                Err(error) => Err(anyhow!(error.0)),
            };
            state.error = match opened {
                Ok(archive) => {
                    for (udid, name) in archive.device_names {
                        state.device_names.entry(udid).or_insert(name);
                    }
                    state.exchanges.open(archive.exchanges);
                    state.refresh_detail();
                    let unread = archive.unread;
                    (unread > 0).then(|| format!("{unread} requests in the file could not be read"))
                }
                Err(error) => Some(format!("Could not open the file: {error}")),
            };
        });
    }

    pub fn update_filter(&mut self, change: impl FnOnce(&mut Filter)) {
        self.exchanges.update_filter(change);
        self.refresh_detail();
    }

    pub fn toggle_only_errors(&mut self) {
        self.update_filter(|filter| filter.only_errors = !filter.only_errors);
    }

    pub fn toggle_sidebar(&mut self) {
        self.shows_sidebar = !self.shows_sidebar;
    }

    /// Whether a dialog covers the window.
    pub fn has_dialog(&self) -> bool {
        self.mock_editor.is_open
            || self.breakpoint_editor.is_open
            || self.name_editor.is_open()
            || self.slowdown_editor.is_open
            || self.reroute_editor.is_open
            || self.local_server_editor.is_open
            || self.comparison.is_open
            || self.quick_open.is_open
            || self.shows_android_setup
            || self.shows_claude_setup
    }

    /// Goes to the search field of the pane that the user is in.
    pub fn focus_search(&mut self, tx: &mut Tx) {
        let is_in_detail = tx.focus_within(DETAIL_KEY)
            || (tx.focused().is_none() && self.clicked_in_detail && self.detail.is_some());
        tx.focus(if is_in_detail { FIND_KEY } else { SEARCH_KEY }, true);
    }

    pub fn reset_filter(&mut self) {
        self.search = TextEdit::new("");
        self.update_filter(|filter| {
            filter.source = Source::All;
            filter.search.clear();
            filter.widen();
        });
    }

    pub fn hide(&mut self, source: Source) {
        self.update_filter(|filter| {
            filter.source = Source::All;
            filter.hide(source);
        });
    }

    pub fn toggle_section(&mut self, title: &'static str) {
        if !self.collapsed_sections.remove(title) {
            self.collapsed_sections.insert(title);
        }
    }

    pub fn toggle_mock_group(&mut self, group: &str) {
        if !self.closed_groups.remove(group) {
            self.closed_groups.insert(group.to_string());
        }
    }

    pub fn toggle_folder(&mut self, source: &Source) {
        if self.open_folders.remove(source) {
            self.closed_folder = Some(source.clone());
        } else {
            self.open_folders.insert(source.clone());
        }
    }

    pub fn select_side(&mut self, side: Side) {
        self.side = side;
        self.refresh_detail();
    }

    pub fn select_section(&mut self, section: Section) {
        self.section = section;
        self.refresh_detail();
    }

    /// Finds the text in the detail pane's search field.
    pub fn find_matches(&mut self, tx: &mut Tx) {
        if let Some(detail) = &mut self.detail {
            detail.find(&self.find.text);
        }
        self.find_in_draft();
        reveal_match(self, tx);
    }

    /// Finds the same text in what the user edits of a paused exchange, if that is shown.
    pub fn find_in_draft(&mut self) {
        let shown = self
            .selected()
            .filter(|(detail, _)| detail.paused_side == Some(self.side));
        let Some(form) = shown.and_then(|(_, exchange)| self.drafts.get(&exchange.id)) else {
            return;
        };
        let mut matches = Matches::new(form.searched_texts(), &self.find.text);
        if let Some(detail) = &mut self.detail {
            matches.follow(&detail.matches);
            detail.matches = matches;
        }
    }

    pub fn step_match(&mut self, forward: bool, tx: &mut Tx) {
        if let Some(detail) = &mut self.detail {
            detail.step_match(forward);
        }
        reveal_match(self, tx);
    }

    /// Copies `text` and has the copy button with `key` confirm it.
    pub fn copy(&mut self, key: &'static str, text: String, tx: &mut Tx) {
        tx.copy(text);
        self.confirm_copy(key, tx);
    }

    /// Has the copy button with `key` say for a moment that something was copied.
    pub fn confirm_copy(&mut self, key: &'static str, tx: &mut Tx) {
        tx.announce("Copied", LiveRegion::Polite);
        self.copied.0 = key;
        self.copied.1.trigger_tx(CopyButton::DEFAULT_DURATION, tx);
    }

    pub fn has_copied(&self, key: &str) -> bool {
        self.copied.0 == key && self.copied.1.is_copied()
    }

    /// The selected exchange and what the detail pane shows of it.
    pub fn selected(&self) -> Option<(&Detail, &Exchange)> {
        let detail = self.detail.as_ref()?;
        Some((detail, self.exchanges.find(detail.row_id())?))
    }

    pub fn refresh_detail(&mut self) {
        let selected = self
            .table
            .selected()
            .next()
            .and_then(|id| self.exchanges.find_shown(id));
        // Brings up what has just been paused, but lets the user look at the other side after that.
        let paused_side = selected.and_then(paused_side);
        let shown = self.detail.as_ref().zip(selected);
        let is_news = shown.is_none_or(|(detail, exchange)| {
            detail.row_id() != exchange.id.to_string() || detail.paused_side != paused_side
        });
        if let Some(side) = paused_side.filter(|_| is_news) {
            self.side = side;
        }
        let sections = selected.map_or_else(Vec::new, |it| self.side.sections(it));
        if let Some(first) = sections.first()
            && !sections.contains(&self.section)
        {
            self.section = *first;
        }
        let previous = self.detail.take();
        self.detail = selected.map(|exchange| {
            let device = self
                .exchanges
                .has_several_devices()
                .then(|| self.device_name(&exchange.device));
            Detail::new(
                exchange,
                device,
                self.side,
                self.section,
                &self.find.text,
                &self.images,
                previous,
            )
        });
        if self.detail.is_none() {
            self.table.reset_selection();
        }
        let exchanges = &self.exchanges;
        self.drafts.retain(|id, _| {
            exchanges
                .find(&id.to_string())
                .is_some_and(Exchange::is_paused)
        });
        self.find_in_draft();
    }
}

/// Handles the keys that the focused control leaves alone.
pub fn on_key(state: &mut Peekwire, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.mods.shift || event.mods.alt {
        return false;
    }
    if state.mock_editor.is_open {
        let saves = event.is_command('s');
        if saves {
            state.save_mock();
        }
        return saves;
    }
    if state.breakpoint_editor.is_open {
        let saves = event.is_command('s');
        if saves {
            state.save_breakpoint();
        }
        return saves;
    }
    if state.name_editor.is_open() {
        let saves = event.is_command('s');
        if saves {
            state.save_name();
        }
        return saves;
    }
    if state.reroute_editor.is_open {
        let saves = event.is_command('s');
        if saves {
            state.save_reroute();
        }
        return saves;
    }
    if state.slowdown_editor.is_open {
        let saves = event.is_command('s');
        if saves {
            state.save_slowdown();
        }
        return saves;
    }
    if state.local_server_editor.is_open {
        let saves = event.is_command('s');
        if saves {
            state.save_local_server();
        }
        return saves;
    }
    if event.is_command('p') {
        state.toggle_quick_open(tx);
    } else if state.quick_open.is_open {
        return false;
    } else if event.is_command(',') {
        state.open_settings();
    } else if event.is_command('f') {
        state.focus_search(tx);
    } else if event.is_command('k') {
        state.clear();
    } else if event.is_command('r') {
        state.toggle_recording();
    } else if event.is_command('s') {
        state.export(Source::All, tx);
    } else if event.is_command('o') {
        state.open_session(tx);
    } else {
        return false;
    }
    true
}

/// Runs when a time that was asked for is up. Returns whether the window has to change.
pub fn poll(state: &mut Peekwire, clock: f64, _: &mut Tx) -> bool {
    state.copied.1.poll(clock)
}

pub fn view(state: &Peekwire, cx: &mut Cx<Peekwire>) -> El {
    let kit = &app_kit(state, cx);
    let frost_kit = &on_frost(kit);
    let mut overlays = Vec::new();
    // Keeps the shown waiting time going. Not from `poll`: when that has the window change, Rune
    // forgets for the rest of the frame how far things are scrolled, and a click in a text lands
    // on the wrong line.
    if state.exchanges.paused_len() > 0 {
        cx.wake_at_wall_time(cx.wall_time() + Duration::from_secs(1));
    }

    let toolbar = toolbar(
        state,
        cx.window_width(),
        cx.chrome_insets().leading,
        frost_kit,
        &mut overlays,
    );
    let content = if state.exchanges.shown_len() == 0 {
        let empty = with_filter_bar(state, empty_state(state, kit), kit, &mut overlays);
        card(empty, kit.c.bg_base, kit)
    } else {
        let list = request_list(state, kit, &mut overlays);
        let list = with_filter_bar(state, list, kit, &mut overlays);
        let panes = SplitPane::horizontal(
            state.table_ratio,
            card(list, kit.c.bg_base, kit),
            card(detail_pane(state, kit, &mut overlays), kit.c.bg_base, kit),
        )
        .key("main-panes")
        .min_sizes(240., 292.)
        .divider_width(CARD_GAP);
        resizable(panes, |state| &mut state.table_ratio, TABLE_RATIO).build(kit)
    };
    // Without the sidebar the content stays in the same split and slides over it, instead of being
    // replaced by a second copy.
    let content = with_column_menu(state, content, kit, &mut overlays);
    let panes = if state.shows_sidebar {
        let sidebar = sidebar(state, frost_kit, &mut overlays);
        let sidebar = card(sidebar, sidebar_fill(kit), kit);
        SplitPane::horizontal(state.sidebar_ratio, sidebar, content)
            .min_sizes(120., 542.)
            .divider_width(CARD_GAP)
    } else {
        SplitPane::horizontal(0., el(), content)
            .divider_width(0.)
            .disabled(true)
    };
    let panes = resizable(
        panes.key("sidebar-panes"),
        |state| &mut state.sidebar_ratio,
        SIDEBAR_RATIO,
    )
    .build(kit);

    let window = frosted(kit).child(toolbar).child(
        col()
            .w_full()
            .grow(1.)
            .min_h(0.)
            .px(CARD_GAP)
            .pb(CARD_GAP)
            .child(panes),
    );
    mock_dialog(state, kit, &mut overlays);
    breakpoint_dialog(state, kit, &mut overlays);
    slowdown_dialog(state, kit, &mut overlays);
    name_dialog(state, kit, &mut overlays);
    reroute_dialog(state, kit, &mut overlays);
    local_server_dialog(state, kit, &mut overlays);
    comparison_dialog(state, kit, &mut overlays);
    quick_open_dialog(state, kit, &mut overlays);
    android_setup_dialog(state, kit, &mut overlays);
    claude_setup_dialog(state, kit, &mut overlays);
    notice(state, kit, &mut overlays);
    rune_kit::root(window, overlays)
}

/// Rune's theme with rounder corners and round buttons, and with menus and lists that blur what is
/// behind them unless the user has turned transparency off in the system settings.
pub fn app_kit(state: &Peekwire, cx: &Cx<Peekwire>) -> Kit {
    let is_dark = match state.settings.appearance {
        ColorScheme::System => cx.system_dark(),
        ColorScheme::Light => false,
        ColorScheme::Dark => true,
    };
    let mut kit = rune_theme_opencode::kit(is_dark).clone();
    kit.radius = Radius {
        xs: 4.,
        sm: 6.,
        md: 8.,
        lg: 12.,
        xl: 14.,
    };
    let mut round = kit.clone();
    round.radius = Radius {
        xs: ROUND,
        sm: ROUND,
        md: ROUND,
        lg: ROUND,
        xl: ROUND,
    };
    kit.metrics.button = Some(ButtonMetrics::kit(&round));
    kit.metrics.icon_button = Some(IconButtonMetrics::kit(&round));
    kit.metrics.segmented = Some(SegmentedMetrics::kit(&round));
    if !cx.system_reduced_transparency() {
        kit.metrics.popup_backdrop = Some(PopupBackdrop::frosted(20., 0.78));
    }
    kit
}

/// `kit` for the frosted toolbar and sidebar: the theme's faintest greys are made for its own
/// background and fade into the frost, so the next stronger one takes their place.
pub fn on_frost(kit: &Kit) -> Kit {
    let mut kit = kit.clone();
    kit.c.text_faint = kit.c.text_muted;
    kit.c.icon_faint = kit.c.text_muted;
    kit.c.icon_muted = kit.c.text_muted;
    kit
}

/// A whole window, whose material shows in the toolbar, the sidebar and between the cards. The fill
/// is for where there is no material.
pub fn frosted(kit: &Kit) -> El {
    col()
        .w_full()
        .h_full()
        .fill(kit.c.bg_deep)
        .system_material(SystemMaterial::Sidebar)
}

/// See-through, so that the sidebar stays frosted.
pub fn sidebar_fill(kit: &Kit) -> Color {
    kit.c.bg_base.alpha(0.4)
}

/// A pane with round corners that stands apart from the ones beside it.
pub fn card(pane: El, fill: Color, kit: &Kit) -> El {
    let radius = kit.radius.lg;
    col()
        .w_full()
        .h_full()
        .fill(fill)
        .radius(radius)
        .border(1., kit.c.border_muted)
        .clip_rounded(radius)
        .child(pane.w_full().grow(1.).min_h(0.))
}

/// Lets the user drag the gap between two panes. A double click on it brings back `initial`.
fn resizable(panes: SplitPane, ratio: fn(&mut Peekwire) -> &mut f32, initial: f32) -> SplitPane {
    panes
        .divider_color(Color::TRANSPARENT)
        .active_color(Color::TRANSPARENT)
        .handle_size(HANDLE_SIZE)
        .on_change(move |state: &mut Peekwire, dragged| *ratio(state) = dragged)
        .on_double_press(move |state: &mut Peekwire| *ratio(state) = initial)
}

/// Paints the main button of a view in the theme's orange.
pub fn accented(button: Button, kit: &Kit) -> Button {
    let orange = rune_theme_opencode::theme(kit.dark).color("v2-orange-800");
    button
        .variant(ButtonVariant::Contrast)
        .skin_with(move |skin| skin.fill(orange))
}

pub fn separator(kit: &Kit) -> El {
    row().w_full().h(1.).fill(kit.c.border_muted)
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, mpsc};

    use hudsucker::hyper::{Method, StatusCode, Uri};
    use tokio::sync::oneshot;

    use super::*;
    use crate::proxy::{Breakpoint, Client, Message, Paused, StopsAt};

    #[test]
    fn adds_only_what_a_breakpoint_stops_while_not_recording() {
        let mut state = Peekwire::new(
            String::new(),
            None,
            Default::default(),
            Default::default(),
            Default::default(),
            ImageCache::new(Arc::new(|| {})),
        );
        state.breakpoints.update(|list| {
            list.push(Breakpoint {
                is_on: true,
                method: Method::GET,
                url: "https://example.com/users".into(),
                stops_at: StopsAt::Response,
            });
        });
        state.toggle_recording();

        for (id, url) in [
            (0, "https://example.com/users"),
            (1, "https://example.com/posts"),
        ] {
            state.handle_event(Event::Request {
                id,
                client: Client {
                    app: "Shop".into(),
                    device: "A-1".into(),
                    is_emulator: false,
                },
                method: Method::GET,
                uri: Uri::from_static(url),
                message: Message {
                    headers: Default::default(),
                    body: None,
                    is_arriving: false,
                },
            });
        }

        let ids: Vec<_> = state.exchanges.all().iter().map(|it| it.id).collect();
        assert_eq!(ids, [0]);
    }

    #[test]
    fn asks_before_it_reads_an_app_on_this_mac() {
        let (sender, changes) = mpsc::channel();
        let mut state = Peekwire::new(
            String::new(),
            Some(sender),
            Default::default(),
            Default::default(),
            Default::default(),
            ImageCache::new(Arc::new(|| {})),
        );
        state.toggle_reading("Shop");
        assert_eq!(changes.try_recv(), Ok(Change::ReadApp("Shop".into())));
        assert!(!state.reads_app("Shop"));

        state.read_app("Shop".into(), Err(anyhow::anyhow!("canceled")));
        assert!(!state.reads_app("Shop"));
        assert!(state.error.as_ref().unwrap().ends_with("canceled"));

        state.toggle_reading("Shop");
        assert_eq!(state.error, None);
        state.read_app("Shop".into(), Ok(()));
        assert!(state.reads_app("Shop"));

        changes.try_recv().unwrap();
        state.toggle_reading("Shop");
        assert!(!state.reads_app("Shop"));
        assert!(changes.try_recv().is_err());
    }

    #[test]
    fn keeps_the_edits_when_the_request_arrives_late() {
        let mut state = Peekwire::new(
            String::new(),
            None,
            Default::default(),
            Default::default(),
            Default::default(),
            ImageCache::new(Arc::new(|| {})),
        );
        let message = |body: Option<&'static str>| Message {
            headers: Default::default(),
            body: body.map(Into::into),
            is_arriving: body.is_none(),
        };
        state.handle_event(Event::Request {
            id: 0,
            client: Client {
                app: "Shop".into(),
                device: "A-1".into(),
                is_emulator: false,
            },
            method: Method::POST,
            uri: Uri::from_static("https://example.com/users"),
            message: message(None),
        });
        let (sender, _receiver) = oneshot::channel();
        state.handle_event(Event::Paused {
            id: 0,
            paused: Paused::Response {
                status: StatusCode::OK,
                message: message(Some("old")),
                sender,
            },
        });
        state.drafts.get_mut(&0).unwrap().body = TextEdit::new("edited");

        let body = Ok(Some("the request".into()));
        state.handle_event(Event::RequestBody { id: 0, body });

        assert_eq!(state.drafts[&0].body.text, "edited");
    }

    #[test]
    fn a_click_in_a_scrolled_paused_body_puts_the_cursor_there() {
        let mut state = Peekwire::new(
            String::new(),
            None,
            Default::default(),
            Default::default(),
            Default::default(),
            ImageCache::new(Arc::new(|| {})),
        );
        let message = |body: String| Message {
            headers: Default::default(),
            body: Some(body.into()),
            is_arriving: false,
        };
        state.handle_event(Event::Request {
            id: 0,
            client: Client {
                app: "Shop".into(),
                device: "A-1".into(),
                is_emulator: false,
            },
            method: Method::GET,
            uri: Uri::from_static("https://example.com/users"),
            message: message(String::new()),
        });
        let (sender, _receiver) = oneshot::channel();
        state.handle_event(Event::Paused {
            id: 0,
            paused: Paused::Response {
                status: StatusCode::OK,
                message: message("line\n".repeat(200)),
                sender,
            },
        });
        state.table.select("0".to_string());
        state.refresh_detail();

        let mut window = rune::Runtime::new(state, view, (1280., 800.), rune::Env::new(true, 2.));
        window.poll = Some(poll);
        // As in a real window, where a change that `poll` asks for comes before the click.
        window.core_mut().enable_motion_needs_cause();
        let run = |window: &mut rune::Runtime<Peekwire>| {
            for _ in 0..30 {
                window.frame(1. / 60.);
            }
        };
        run(&mut window);
        let body = window.elements();
        let body = body
            .iter()
            .find(|it| it.key.as_deref() == Some("paused-body"));
        let (x, y) = (body.unwrap().rect[0] + 100., 600.);
        window.wheel(x, y, -1000.);
        run(&mut window);
        window.pointer_down(x, y);
        window.pointer_up(x, y);
        run(&mut window);

        let cursor = window.ime_area().unwrap();
        assert!(
            (cursor[1]..=cursor[1] + cursor[3]).contains(&y),
            "{cursor:?}"
        );
    }
}
