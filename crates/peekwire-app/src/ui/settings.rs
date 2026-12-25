//! The window with the settings, which ⌘, opens beside the main one. Every change counts right away.

use rune::{
    ColorScheme, Cx, El, Icon, LoginItemStatus, ScrollSpec, SharedWindowSpec, Shortcut,
    ShortcutError, TextEdit, Titlebar, WindowHandle, WindowOptions, col, el, icon, row, text,
};
use rune_kit::{
    Button, Keybind, Kit, ScrollBar, ScrollBarStyle, SegmentedControl, Select, SelectAppearance,
    SelectOption, SelectState, ShortcutRecorder, ShortcutRecorderState, Sidebar, SidebarRow,
    Switch, TextInput, glyphs,
};
use rune_update::machine::View;

use crate::{
    app::{
        CARD_GAP, Change, Peekwire, SimulatorStatus, app_kit, card, frosted, on_frost, separator,
        sidebar_fill,
    },
    saved::settings::{APPEARANCES, EXCHANGES, MEGABYTE, MEGABYTES, Settings, parse_port},
    updates::VERSION,
};

use super::{
    contact,
    dialogs::android_setup::paragraph,
    icons,
    sidebar::{ROW_GAP, ROW_HEIGHT},
    toolbar::TOOLBAR_HEIGHT,
};

const WINDOW_KEY: &str = "settings";
const WINDOW_SIZE: (f32, f32) = (780., 540.);
const MIN_WINDOW_SIZE: (f32, f32) = (640., 340.);
const PAGES_WIDTH: f32 = 200.;
const TILE_SIZE: f32 = 24.;

#[derive(Clone, Copy, Default, PartialEq)]
enum Page {
    #[default]
    General,
    Shortcuts,
    Connections,
    Certificate,
    Ports,
    Limits,
    Contact,
}

impl Page {
    const ALL: [Self; 7] = [
        Self::General,
        Self::Shortcuts,
        Self::Connections,
        Self::Certificate,
        Self::Ports,
        Self::Limits,
        Self::Contact,
    ];

    fn title(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Shortcuts => "Shortcuts",
            Self::Connections => "Connections",
            Self::Certificate => "Certificate",
            Self::Ports => "Ports",
            Self::Limits => "Limits",
            Self::Contact => "Contact",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::General => "settings-general",
            Self::Shortcuts => "settings-shortcuts",
            Self::Connections => "settings-connections",
            Self::Certificate => "settings-certificate",
            Self::Ports => "settings-ports",
            Self::Limits => "settings-limits",
            Self::Contact => "settings-contact",
        }
    }

    fn icon(self) -> &'static Icon {
        match self {
            Self::General => &icons::SETTINGS,
            Self::Shortcuts => &glyphs::KEYBOARD,
            Self::Connections => &icons::LINK,
            Self::Certificate => &glyphs::LOCK,
            Self::Ports => &icons::GLOBE,
            Self::Limits => &icons::LIST,
            Self::Contact => &icons::MESSAGE,
        }
    }

    /// The name of its color in the theme.
    fn hue(self) -> &'static str {
        match self {
            Self::General => "grey",
            Self::Shortcuts => "purple",
            Self::Connections => "blue",
            Self::Certificate => "green",
            Self::Ports => "orange",
            Self::Limits => "pink",
            Self::Contact => "cyan",
        }
    }

    /// The icon on a see-through tile of its color.
    fn tile(self, kit: &Kit) -> El {
        // The theme's palette is the same for light and dark.
        let shade = if kit.dark { 500 } else { 700 };
        let theme = rune_theme_opencode::theme(kit.dark);
        let color = theme.color(&format!("v2-{}-{shade}", self.hue()));
        row()
            .size(TILE_SIZE, TILE_SIZE)
            .center()
            .radius(kit.radius.sm)
            .fill(color.alpha(0.18))
            .child(icon(self.icon(), 14.).color(color))
    }
}

#[derive(Default)]
pub struct SettingsWindow {
    pub is_open: bool,
    handle: Option<WindowHandle>,
    page: Page,
    shortcut: ShortcutRecorderState,
    port: TextEdit,
    claude_port: TextEdit,
    exchange_list: SelectState,
    body_list: SelectState,
}

impl SettingsWindow {
    /// The ports in the fields, or what is wrong with them.
    fn ports(&self) -> Result<(u16, u16), &'static str> {
        let ports = parse_port(&self.port.text).zip(parse_port(&self.claude_port.text));
        match ports {
            None => Err("A port is a number from 1024 to 65535"),
            Some((port, claude_port)) if port == claude_port => {
                Err("The proxy and Claude Code need different ports")
            }
            Some(ports) => Ok(ports),
        }
    }
}

impl Peekwire {
    /// Opens the window, or brings it to the front.
    pub fn open_settings(&mut self) {
        if self.settings_window.is_open {
            if let Some(window) = &self.settings_window.handle {
                window.open();
            }
            return;
        }
        self.error = None;
        let mut shortcut = ShortcutRecorderState::new(self.settings.shortcut.clone());
        if self.registered_shortcut.is_none() {
            // Lets the user try the same one again.
            shortcut.mark_unregistered();
        }
        self.settings_window = SettingsWindow {
            is_open: true,
            handle: self
                .app
                .as_ref()
                .map(|app| app.open_shared_window(window())),
            page: self.settings_window.page,
            shortcut,
            port: TextEdit::new(self.settings.port.to_string()),
            claude_port: TextEdit::new(self.settings.claude_port.to_string()),
            ..SettingsWindow::default()
        };
        // The user can also change these in the system settings and in Keychain Access.
        self.ask_for(Change::CheckLoginItem);
        self.ask_for(Change::CheckCertificate);
    }

    /// Looks for a new version and opens the page that says what came of it.
    pub fn show_updates(&mut self) {
        self.settings_window.page = Page::General;
        self.open_settings();
        self.check_for_updates();
    }

    /// Forgets everything but the page, which the window shows again the next time.
    fn close_settings(&mut self) {
        self.settings_window = SettingsWindow {
            page: self.settings_window.page,
            ..SettingsWindow::default()
        };
    }

    pub fn change_settings(&mut self, change: impl FnOnce(&mut Settings)) {
        change(&mut self.settings);
        self.exchanges.limits = self.settings.limits;
        if let Some(path) = &self.settings_file {
            self.settings.save(path);
        }
    }

    /// Keeps the ports as soon as both of them make sense.
    fn change_ports(&mut self) {
        if let Ok((port, claude_port)) = self.settings_window.ports() {
            self.change_settings(|settings| {
                settings.port = port;
                settings.claude_port = claude_port;
            });
        }
    }

    fn opens_at_login(&self) -> bool {
        matches!(
            self.login_item,
            Some(LoginItemStatus::Enabled | LoginItemStatus::RequiresApproval)
        )
    }

    fn toggle_login_item(&mut self) {
        self.error = None;
        self.ask_for(Change::OpenAtLogin(!self.opens_at_login()));
    }

    pub fn register_saved_shortcut(&mut self) {
        let shortcut = self.settings.shortcut.clone();
        if let Err(error) = self.register_shortcut(shortcut.as_ref()) {
            eprintln!("could not register the shortcut: {error}");
        }
    }

    /// Has `shortcut` start and stop recording from any app. If macOS refuses it, the one from
    /// before goes on working.
    fn register_shortcut(&mut self, shortcut: Option<&Shortcut>) -> Result<(), ShortcutError> {
        let app = self.app.as_ref().ok_or(ShortcutError::NotRunning)?;
        let register =
            |it: &Shortcut| app.register_shortcut(it.clone(), |state, _| state.press_shortcut());
        let registered = shortcut.map(register).transpose()?;
        if let Some(previous) = self.registered_shortcut
            && let Err(error) = app.unregister_shortcut(previous)
        {
            eprintln!("could not give up the previous shortcut: {error}");
        }
        self.registered_shortcut = registered;
        Ok(())
    }

    fn change_shortcut(&mut self, shortcut: Option<&Shortcut>) -> Result<(), ShortcutError> {
        self.register_shortcut(shortcut)?;
        self.change_settings(|settings| settings.shortcut = shortcut.cloned());
        Ok(())
    }

    fn press_shortcut(&mut self) {
        let recorder = &mut self.settings_window.shortcut;
        if recorder.is_recording() {
            // The field never sees the keys that already work, and the user wants to keep them.
            recorder.cancel();
        } else {
            self.toggle_recording();
        }
    }

    fn toggle_claude_reading(&mut self) {
        self.change_settings(|settings| {
            settings.claude_only_reads = !settings.claude_only_reads;
        });
    }

    fn stop_trusting(&mut self) {
        self.error = None;
        if self.ask_for(Change::DistrustCertificate) {
            self.trusts_certificate = None;
        }
    }

    /// Goes on with [`Self::stop_trusting`] once the user has allowed or refused it.
    pub fn distrust(&mut self, distrusted: anyhow::Result<()>, is_trusted: Option<bool>) {
        self.trusts_certificate = is_trusted;
        if is_trusted == Some(false) {
            // They could not connect to anything any more.
            self.read_apps.update(Vec::clear);
        } else if let Err(error) = distrusted {
            self.error = Some(format!("The Mac still trusts the certificate: {error:#}"));
        }
    }

    fn connects_simulators(&self) -> bool {
        matches!(
            self.simulator,
            SimulatorStatus::Connected { .. } | SimulatorStatus::Waiting
        )
    }
}

fn window() -> SharedWindowSpec<Peekwire> {
    SharedWindowSpec::new(WINDOW_KEY, "Settings", WINDOW_SIZE, view)
        .min_size(MIN_WINDOW_SIZE)
        .titlebar(Titlebar::new(TOOLBAR_HEIGHT))
        .options(WindowOptions::default().transparent(true))
        .centered()
        .on_close(|state, _| state.close_settings())
}

/// What the window shows: the pages on the left and the chosen one beside them.
fn view(state: &Peekwire, cx: &mut Cx<Peekwire>) -> El {
    let kit = &app_kit(state, cx);
    let mut lists = Vec::new();
    let title = row()
        .w_full()
        .h(TOOLBAR_HEIGHT)
        .items_center()
        .justify_center()
        .window_drag()
        .child(
            text("Settings")
                .font(kit.ty.ui_medium)
                .color(kit.c.text_base),
        );
    let pages = card(pages(state, &on_frost(kit)), sidebar_fill(kit), kit);
    let page = card(page(state, kit, &mut lists), kit.c.bg_base, kit);
    let panes = row()
        .w_full()
        .grow(1.)
        .min_h(0.)
        .gap(CARD_GAP)
        .px(CARD_GAP)
        .pb(CARD_GAP)
        .child(col().w(PAGES_WIDTH).h_full().child(pages))
        .child(col().grow(1.).min_w(0.).h_full().child(page));
    let window = frosted(kit).child(title).child(panes);
    rune_kit::root(window, lists)
}

fn pages(state: &Peekwire, kit: &Kit) -> El {
    let rows = Page::ALL.map(|page| {
        SidebarRow::new(page.title())
            .height(ROW_HEIGHT)
            .avatar(page.tile(kit))
            .selected(state.settings_window.page == page)
            .on_select(move |state: &mut Peekwire, _| state.settings_window.page = page)
            .build(kit)
            // The tile is wider than the icon that Rune leaves room for.
            .pl(12.)
            .gap(12.)
            .key(page.key())
    });
    let sidebar = Sidebar::new().label("Settings").row_gap(ROW_GAP);
    let space = el().w_full().h(8.);
    rows.into_iter()
        .fold(sidebar.child(space), Sidebar::child)
        .build(kit)
}

fn page(state: &Peekwire, kit: &Kit, lists: &mut Vec<El>) -> El {
    let page = state.settings_window.page;
    let mut content = col()
        .w_full()
        .gap(28.)
        .px(24.)
        .py(24.)
        .children(state.error.as_ref().map(|error| warning(error, kit)));
    content = match page {
        Page::General => content
            .child(general(state, kit))
            .child(updates(state, kit)),
        Page::Shortcuts => content
            .child(global_shortcut(state, kit))
            .child(fixed_shortcuts(state, kit)),
        Page::Connections => {
            let has_apps = !state.read_apps.list().is_empty();
            content
                .child(connections(state, kit))
                .children(has_apps.then(|| read_apps(state, kit)))
        }
        Page::Certificate => content.child(certificate(state, kit)),
        Page::Ports => content.child(ports(state, kit)),
        Page::Limits => content.child(limits(state, kit, lists)),
        Page::Contact => content.child(contact::form(state, kit)).child(section(
            "About Peekwire",
            contact::links(kit),
            kit,
        )),
    };
    col()
        // Its own for every page, so each starts scrolled to the top.
        .key(format!("{}-scroll", page.key()))
        .w_full()
        .h_full()
        .scroll(ScrollSpec::default())
        .child(content)
        .scroll_bar_styled(ScrollBarStyle::from_kit(kit))
}

fn general(state: &Peekwire, kit: &Kit) -> El {
    let labels = APPEARANCES.map(|it| it.1);
    let chosen = APPEARANCES
        .iter()
        .position(|it| it.0 == state.settings.appearance);
    let appearance = SegmentedControl::new(&labels, chosen)
        .key("settings-appearance")
        .label("Appearance")
        .fit()
        .on_pick(|state: &mut Peekwire, index, _| {
            let appearance: ColorScheme = APPEARANCES[index].0;
            state.change_settings(|settings| settings.appearance = appearance);
            if let Some(app) = &state.app {
                app.set_color_scheme(appearance);
            }
        })
        .build(kit);
    let needs_approval = state.login_item == Some(LoginItemStatus::RequiresApproval);
    let login = Toggle {
        key: "settings-login",
        label: "Open at login",
        is_on: state.opens_at_login(),
        is_enabled: state.changes.is_some() && state.login_item.is_some(),
        toggle: Peekwire::toggle_login_item,
    };
    section(
        "General",
        vec![
            setting("Appearance", None, appearance, kit),
            setting(
                login.label,
                needs_approval.then_some(
                    "Waits until you allow it in System Settings → General → Login Items.",
                ),
                login.build(kit),
                kit,
            ),
        ],
        kit,
    )
}

fn updates(state: &Peekwire, kit: &Kit) -> El {
    let view = &state.updates.view;
    let is_disabled = *view == View::Disabled;
    let hint = match view {
        View::Disabled => "This build does not update itself.".to_string(),
        View::Starting | View::Idle => "Not checked yet.".to_string(),
        View::Checking => "Checking…".to_string(),
        View::UpToDate => "This is the newest version.".to_string(),
        View::Downloading(version) => format!("Downloading {version}…"),
        View::Installing(version) => format!("Installing {version}…"),
        View::Installed(version) => format!("{version} is installed."),
        View::Ready(version) => {
            format!("{version} is ready. Restarting empties the list of requests.")
        }
        View::DownloadRequired(version) => {
            format!("{version} is out. Peekwire cannot replace itself where it is now.")
        }
        View::Error(error) => format!("Could not check: {error}"),
    };
    let (label, press): (_, fn(&mut Peekwire)) = match view {
        View::Ready(_) => ("Restart", Peekwire::install_update),
        View::DownloadRequired(_) => ("Download", Peekwire::install_update),
        _ => ("Check Now", Peekwire::check_for_updates),
    };
    let is_busy = matches!(
        view,
        View::Starting | View::Checking | View::Downloading(_) | View::Installing(_)
    );
    let button = Button::new(label)
        .disabled(is_disabled || is_busy)
        .on_press(press)
        .build(kit)
        .key("settings-update");
    let checks = Toggle {
        key: "settings-update-checks",
        label: "Update automatically",
        is_on: state.settings.checks_updates && !is_disabled,
        is_enabled: !is_disabled,
        toggle: Peekwire::toggle_update_checks,
    };
    section(
        "Updates",
        vec![
            setting(&format!("Peekwire {VERSION}"), Some(&hint), button, kit),
            setting(
                checks.label,
                Some("Downloads new versions and tells you when one is ready."),
                checks.build(kit),
                kit,
            ),
        ],
        kit,
    )
}

/// The one that the user can change.
fn global_shortcut(state: &Peekwire, kit: &Kit) -> El {
    let shortcut = ShortcutRecorder::new(
        "settings-shortcut",
        &state.settings_window.shortcut,
        |state: &mut Peekwire| &mut state.settings_window.shortcut,
    )
    .label("Shortcut to start and stop recording")
    .width(150.)
    .on_change(|state, shortcut, _| state.change_shortcut(shortcut))
    .build(kit);
    let is_refused = state.app.is_some()
        && state.settings.shortcut.is_some()
        && state.registered_shortcut.is_none();
    let shortcut_hint = if is_refused {
        "Does not work: macOS refused it, probably because another app uses it. Choose another one."
    } else {
        "Click it and press the new keys, or ⌫ for none."
    };
    let title = "Start and stop recording";
    let row = setting(title, Some(shortcut_hint), shortcut, kit);
    section("In any app", vec![row], kit)
}

/// The ones in the menu bar.
fn fixed_shortcuts(state: &Peekwire, kit: &Kit) -> El {
    let commands = state.commands().into_iter().flat_map(|(_, it)| it);
    let commands = commands.filter_map(|it| Some((it.title, it.key?)));
    let rows = [("Quick Open…", 'p'), ("Find", 'f')]
        .into_iter()
        .chain(commands)
        .map(|(title, key)| {
            let key = key.to_uppercase().to_string();
            let keys = Keybind::new(&["⌘", &key]).build(kit);
            setting(title.trim_end_matches('…'), None, keys, kit)
        });
    section("In Peekwire", rows.collect(), kit)
}

fn connections(state: &Peekwire, kit: &Kit) -> El {
    let is_running = state.changes.is_some();
    let simulators = Toggle {
        key: "settings-simulators",
        label: "Simulators and emulators",
        is_on: state.connects_simulators(),
        is_enabled: is_running && state.simulator != SimulatorStatus::Switching,
        toggle: |state| state.switch_simulator(!state.connects_simulators()),
    };
    let mac = Toggle {
        key: "settings-mac",
        label: "Apps on this Mac",
        is_on: state.records_mac,
        is_enabled: is_running,
        toggle: Peekwire::toggle_mac,
    };
    let claude = Toggle {
        key: "settings-claude",
        label: "Claude Code",
        is_on: state.claude_command.is_some(),
        is_enabled: is_running,
        toggle: Peekwire::toggle_claude,
    };
    let set_up = Button::new("Set Up…")
        // It opens in the main window, where another dialog may be open.
        .disabled(!is_running || state.has_dialog())
        .on_press(|state: &mut Peekwire| {
            if let Some(app) = &state.app {
                app.open();
            }
            state.open_claude_setup();
        })
        .build(kit)
        .key("settings-claude-setup");
    let only_reads = state.settings.claude_only_reads;
    let claude_reading = Toggle {
        key: "settings-claude-reading",
        label: "Claude Code only reads",
        is_on: only_reads,
        is_enabled: true,
        toggle: Peekwire::toggle_claude_reading,
    };
    let claude_controls = row()
        .items_center()
        .gap(12.)
        .child(set_up)
        .child(claude.build(kit));
    section(
        "Connections",
        vec![
            setting(
                simulators.label,
                Some("Connects those that are running and those that start later."),
                simulators.build(kit),
                kit,
            ),
            setting(mac.label, None, mac.build(kit), kit),
            setting(
                claude.label,
                Some(match only_reads {
                    true => "Lets it look at the requests.",
                    false => "Lets it look at the requests and make mocks.",
                }),
                claude_controls,
                kit,
            ),
            setting(
                claude_reading.label,
                Some("It cannot make mocks or switch them on and off."),
                claude_reading.build(kit),
                kit,
            ),
        ],
        kit,
    )
}

/// The apps on this Mac whose https requests are read.
fn read_apps(state: &Peekwire, kit: &Kit) -> El {
    let apps = state.read_apps.list();
    let rows = apps.iter().map(|app| {
        let name = app.clone();
        let remove = Button::new("Remove")
            .on_press(move |state: &mut Peekwire| state.toggle_reading(&name))
            .build(kit)
            .key(format!("settings-remove-{app}"));
        setting(app, None, remove, kit)
    });
    section("Mac apps whose HTTPS is read", rows.collect(), kit)
}

fn certificate(state: &Peekwire, kit: &Kit) -> El {
    let show = Button::new("Show in Finder")
        .disabled(state.changes.is_none())
        .on_press(|state: &mut Peekwire| {
            state.error = None;
            state.ask_for(Change::ShowCertificate);
        })
        .build(kit)
        .key("settings-show-certificate");
    let is_trusted = state.trusts_certificate == Some(true);
    let distrust = Button::new("Stop Trusting…")
        .disabled(!is_trusted || state.changes.is_none())
        .on_press(Peekwire::stop_trusting)
        .build(kit)
        .key("settings-distrust");
    let trust_hint = match state.trusts_certificate {
        Some(true) => {
            "Peekwire can read the HTTPS of Mac apps. Without the trust, it stops reading all of \
             them. Simulators and emulators are not affected."
        }
        Some(false) => "Not trusted. macOS asks you when you first read the HTTPS of a Mac app.",
        None => "Not known yet.",
    };
    section(
        "Certificate",
        vec![
            setting(
                "File",
                Some(
                    "For devices and tools that you set up yourself. Never share the key beside it, \
                     peekwire-ca-key.pem.",
                ),
                show,
                kit,
            ),
            setting("Trusted by this Mac", Some(trust_hint), distrust, kit),
        ],
        kit,
    )
}

fn ports(state: &Peekwire, kit: &Kit) -> El {
    let window = &state.settings_window;
    let is_wrong = window.ports().is_err();
    let field = |key: &str, label: &str, edit, get: fn(&mut Peekwire) -> &mut TextEdit| {
        let input = TextInput::new(edit)
            .label(label)
            .width(None)
            .invalid(is_wrong)
            .on_edit(get)
            .on_change(|state: &mut Peekwire, _| state.change_ports())
            .build(kit)
            .key(key);
        setting(label, None, row().w(90.).child(input), kit)
    };
    let rows = vec![
        field("settings-port", "Proxy", &window.port, |state| {
            &mut state.settings_window.port
        }),
        field(
            "settings-claude-port",
            "Claude Code",
            &window.claude_port,
            |state| &mut state.settings_window.claude_port,
        ),
    ];
    let note = match window.ports() {
        Err(problem) => warning(problem, kit),
        Ok(_) => paragraph(
            "New ports count once you quit Peekwire and open it again. After a new port for Claude \
             Code, set it up again too.",
            kit,
        ),
    };
    section("Ports", rows, kit).child(note)
}

fn limits(state: &Peekwire, kit: &Kit, lists: &mut Vec<El>) -> El {
    let limits = state.settings.limits;
    let list = |key: &'static str, label: &str, options: Vec<SelectOption>, current: usize| {
        Select::options(key, options)
            .label(label)
            .appearance(SelectAppearance::Field)
            .fill()
            .current(Some(&current.to_string()))
    };
    let requests = EXCHANGES.map(|it| {
        let label = format!("{},000", it / 1000);
        SelectOption::new(it.to_string(), label)
    });
    let requests = list(
        "settings-requests",
        "Requests",
        requests.into(),
        limits.exchanges,
    )
    .open_state(
        &state.settings_window.exchange_list,
        |state: &mut Peekwire| &mut state.settings_window.exchange_list,
    )
    .on_choose(|state: &mut Peekwire, choice, _| {
        if let Ok(exchanges) = choice.parse() {
            state.change_settings(|settings| settings.limits.exchanges = exchanges);
        }
    })
    .build(kit, lists);
    let bodies = MEGABYTES.map(|it| {
        let label = match it {
            1024.. => format!("{} GB", it / 1024),
            _ => format!("{it} MB"),
        };
        SelectOption::new((it * MEGABYTE).to_string(), label)
    });
    let bodies = list("settings-bodies", "Bodies", bodies.into(), limits.bodies)
        .open_state(&state.settings_window.body_list, |state: &mut Peekwire| {
            &mut state.settings_window.body_list
        })
        .on_choose(|state: &mut Peekwire, choice, _| {
            if let Ok(bodies) = choice.parse() {
                state.change_settings(|settings| settings.limits.bodies = bodies);
            }
        })
        .build(kit, lists);
    let rows = vec![
        setting("Requests", None, row().w(120.).child(requests), kit),
        setting("Bodies", None, row().w(120.).child(bodies), kit),
    ];
    section("Keep at most", rows, kit).child(paragraph(
        "When a new request goes beyond this, the oldest requests or bodies are removed.",
        kit,
    ))
}

/// A switch that turns something on and off right away.
struct Toggle {
    key: &'static str,
    label: &'static str,
    is_on: bool,
    is_enabled: bool,
    toggle: fn(&mut Peekwire),
}

impl Toggle {
    fn build(&self, kit: &Kit) -> El {
        Switch::new(self.is_on)
            .label(self.label)
            .hide_label()
            .disabled(!self.is_enabled)
            .on_toggle(self.toggle)
            .build(kit)
            .key(self.key)
    }
}

/// `rows` in a box below `title`.
fn section(title: &str, rows: Vec<El>, kit: &Kit) -> El {
    let mut card = col()
        .w_full()
        .radius(kit.radius.md)
        .border(1., kit.c.border_muted);
    for (index, row) in rows.into_iter().enumerate() {
        if index > 0 {
            card = card.child(separator(kit));
        }
        card = card.child(row);
    }
    col()
        .w_full()
        .gap(10.)
        .child(text(title).font(kit.ty.ui_medium).color(kit.c.text_base))
        .child(card)
}

pub fn setting(label: &str, hint: Option<&str>, control: El, kit: &Kit) -> El {
    let label = text(label).font(kit.ty.ui_medium).color(kit.c.text_base);
    row()
        .w_full()
        .items_center()
        .gap(16.)
        .px(16.)
        .py(12.)
        .min_h(56.)
        .child(
            col()
                .grow(1.)
                .min_w(0.)
                .gap(4.)
                .child(label)
                .children(hint.map(|hint| paragraph(hint, kit))),
        )
        .child(control)
}

fn warning(problem: &str, kit: &Kit) -> El {
    text(problem)
        .font(kit.ty.text_small)
        .color(kit.c.danger.fg)
        .wrap()
        .w_full()
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, mpsc};

    use rune::{App, AppSpec, Env, Runtime, image::ImageCache};

    use crate::{app, ui::toolbar::MIN_TOOLBAR_WIDTH};

    use super::*;

    fn peekwire(changes: Option<mpsc::Sender<Change>>) -> Peekwire {
        Peekwire::new(
            String::new(),
            changes,
            Default::default(),
            Default::default(),
            Default::default(),
            ImageCache::new(Arc::new(|| {})),
        )
    }

    #[test]
    fn keeps_only_ports_that_work_together() {
        let mut state = peekwire(None);
        state.open_settings();
        let mut type_ports = |port: &str, claude_port: &str| {
            state.settings_window.port = TextEdit::new(port);
            state.settings_window.claude_port = TextEdit::new(claude_port);
            state.change_ports();
            (state.settings.port, state.settings.claude_port)
        };

        assert_eq!(type_ports("8888", "9193"), (8888, 9193));
        assert_eq!(type_ports("80", "9193"), (8888, 9193));
        assert_eq!(type_ports("9193", "9193"), (8888, 9193));
        assert_eq!(type_ports("", "9000"), (8888, 9193));
        assert_eq!(type_ports("9191", " 9000 "), (9191, 9000));
    }

    /// The app without a screen, with the main window and those it opens.
    fn run(mut state: Peekwire) -> Runtime<Peekwire> {
        let size = (MIN_TOOLBAR_WIDTH, 480.);
        let app = App::new(AppSpec::without_init("Peekwire", size, app::view));
        state.app = Some(app.handle());
        let mut main = app
            .init(move || state)
            .headless_runtime(size, Env::new(true, 2.));
        draw(&mut main);
        main
    }

    fn draw(window: &mut Runtime<Peekwire>) {
        for _ in 0..30 {
            window.frame(1. / 60.);
        }
    }

    #[test]
    fn have_a_window_of_their_own() {
        // Also without a proxy, whose port may be what has to change.
        let mut main = run(peekwire(None));

        main.click("toolbar-settings");
        draw(&mut main);
        assert!(main.shared_window_keys().contains(&WINDOW_KEY));
        assert!(!main.state.has_dialog());

        let shown = main.with_window(WINDOW_KEY, |window| {
            draw(window);
            window.click(Page::Ports.key());
            draw(window);
            window.state.settings_window.port = TextEdit::new("80");
        });
        assert!(shown.is_some());
        // A second time brings it to the front as it is.
        main.click("toolbar-settings");
        draw(&mut main);
        assert_eq!(main.state.settings_window.port.text, "80");

        main.request_close_window(WINDOW_KEY);
        draw(&mut main);
        assert!(!main.state.settings_window.is_open);
        assert!(!main.shared_window_keys().contains(&WINDOW_KEY));

        main.click("toolbar-settings");
        draw(&mut main);
        assert!(main.shared_window_keys().contains(&WINDOW_KEY));
        assert!(main.state.settings_window.page == Page::Ports);
        assert_eq!(main.state.settings_window.port.text, "9191");
    }

    #[test]
    fn switches_and_choices_count_right_away() {
        let (sender, changes) = mpsc::channel();
        let mut state = peekwire(Some(sender));
        state.open_settings();
        state.login_item = Some(LoginItemStatus::Disabled);
        state.trusts_certificate = Some(true);
        state.read_apps.update(|apps| apps.push("Notes".into()));
        let mut window = Runtime::new(state, view, WINDOW_SIZE, Env::new(true, 2.));
        draw(&mut window);
        let pages = [
            (Page::General, vec!["settings-login"]),
            (
                Page::Connections,
                vec![
                    "settings-simulators",
                    "settings-mac",
                    "settings-claude",
                    "settings-remove-Notes",
                    "settings-claude-reading",
                ],
            ),
            (
                Page::Certificate,
                vec!["settings-show-certificate", "settings-distrust"],
            ),
        ];
        for (page, keys) in pages {
            window.click(page.key());
            draw(&mut window);
            for key in keys {
                window.click(key);
                draw(&mut window);
            }
        }

        let changes: Vec<_> = changes.try_iter().collect();
        let expected = [
            Change::CheckLoginItem,
            Change::CheckCertificate,
            Change::OpenAtLogin(true),
            Change::ConnectSimulators(true),
            Change::RecordMac(true),
            Change::ConnectClaude(true),
            Change::ShowCertificate,
            Change::DistrustCertificate,
        ];
        assert_eq!(changes, expected);
        assert!(window.state.read_apps.list().is_empty());
        assert!(window.state.settings.claude_only_reads);
        assert_eq!(window.state.trusts_certificate, None);

        window.click(Page::Connections.key());
        draw(&mut window);
        window.click("settings-claude-setup");
        assert!(window.state.shows_claude_setup);
    }

    #[test]
    fn stops_reading_apps_only_without_the_trust() {
        let mut state = peekwire(None);
        state.read_apps.update(|apps| apps.push("Notes".into()));

        state.distrust(Err(anyhow::anyhow!("cancelled")), Some(true));
        assert!(state.reads_app("Notes"));
        assert!(state.error.take().unwrap().contains("cancelled"));

        state.distrust(Ok(()), Some(false));
        assert!(!state.reads_app("Notes"));
        assert_eq!(state.error, None);
    }

    #[test]
    fn keeps_the_shortcut_that_works() {
        let mut state = peekwire(None);
        state.open_settings();
        let before = state.settings.shortcut.clone();
        let other = "Ctrl+Cmd+P".parse().unwrap();

        // Nothing can be registered without an app.
        assert!(state.change_shortcut(Some(&other)).is_err());
        assert_eq!(state.settings.shortcut, before);

        // Pressing it while the field waits for new keys leaves the recording alone.
        state.settings_window.shortcut.begin();
        state.press_shortcut();
        assert!(state.is_recording);
        assert!(!state.settings_window.shortcut.is_recording());
        state.press_shortcut();
        assert!(!state.is_recording);
    }

    #[test]
    fn a_new_limit_reaches_the_list() {
        let mut state = peekwire(None);
        state.change_settings(|settings| settings.limits.exchanges = 10_000);

        assert_eq!(state.exchanges.limits.exchanges, 10_000);
    }
}
