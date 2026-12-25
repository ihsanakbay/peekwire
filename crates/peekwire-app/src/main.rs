mod app;
mod claude;
mod exchanges;
mod saved;
mod time;
mod ui;
mod updates;

use std::{
    env, fs,
    net::SocketAddr,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc,
        atomic::Ordering,
        mpsc::{self, Receiver, RecvTimeoutError},
    },
    thread,
    time::{Duration, SystemTime},
};

use anyhow::Context as _;
use peekwire_engine::{proxy, simulator};
use rune::{App, AppHandle, AppSpec, Titlebar, WindowOptions, image::ImageCache};
use tokio::sync::{mpsc::UnboundedReceiver, oneshot};

use app::{Change, Peekwire, SimulatorStatus};
use proxy::{Entrance, Entrances, Event, RunningProxy, ThisMac};
use saved::{
    breakpoints::Breakpoints,
    local_servers::{LocalServer, LocalServers},
    mocks::Mocks,
    pins::Pins,
    read_apps::ReadApps,
    reroutes::Reroutes,
    settings::Settings,
    slowdowns::Slowdowns,
    usage::Usage,
};
use simulator::{Connection, SystemProxy};
use time::local_date;
use ui::{
    menu_bar::with_menu_bar,
    toolbar::{MIN_TOOLBAR_WIDTH, TOOLBAR_HEIGHT},
};
use updates::Updates;

/// How long Claude Code waits for the window to answer.
const CLAUDE_PATIENCE: Duration = Duration::from_secs(20);
/// The system refuses more, even when the limit itself is higher: `OPEN_MAX` in its headers.
const MAX_OPEN_FILES: libc::rlim_t = 10_240;
const MIN_WINDOW_SIZE: (f32, f32) = (MIN_TOOLBAR_WIDTH, 480.);
const SIMULATOR_CHECK_INTERVAL: Duration = Duration::from_secs(3);
/// How often a port is tried, and how long apart, before it counts as taken.
const PORT_TRIES: u32 = 10;
const PORT_WAIT: Duration = Duration::from_millis(30);

fn main() {
    // Peekwire starts itself like this to put a new version in the place of the old one.
    rune_update::macos::run_if_asked(|| data_dir().ok());
    allow_many_connections();
    let settings_file = data_dir().map(|it| it.join("settings.json")).ok();
    let settings = settings_file.as_deref().map(Settings::load);
    let settings = settings.unwrap_or_default();
    let mut spec = AppSpec::without_init("Peekwire", (1280., 800.), app::view);
    spec.min_size = Some(MIN_WINDOW_SIZE);
    spec.on_key = Some(app::on_key);
    spec.poll = Some(app::poll);
    let app = with_menu_bar(App::new(spec))
        .titlebar(Titlebar::new(TOOLBAR_HEIGHT))
        // Lets the frosted toolbar and sidebar show what is behind the window.
        .window_options(WindowOptions::default().transparent(true))
        // Goes on recording without a window. The Dock icon opens it again.
        .keep_running()
        .on_close(|state, _| state.save_layout())
        .on_quit(|state, _| state.install_at_quit())
        // Also when the user goes to another app, in case Peekwire is killed there.
        .on_focus(|state, is_focused, _| {
            if is_focused {
                // Peekwire may have been running since yesterday.
                state.usage.count(local_date(SystemTime::now()));
            } else {
                state.save_layout();
            }
        })
        // One for the frost and up to six for the glass in the toolbar.
        .max_native_materials(7);

    let mut pins = Pins::default();
    let mut mocks = Mocks::default();
    let mut breakpoints = Breakpoints::default();
    let mut slowdowns = Slowdowns::default();
    let mut reroutes = Reroutes::default();
    let mut read_apps = ReadApps::default();
    let mut local_servers = LocalServers::default();
    let mut layout_file = None;
    let proxy = start_proxy(settings.port);
    // Also when the proxy does not start, or the user would take what they made for lost, and what
    // they make now would be.
    if let Ok(dir) = data_dir() {
        let proxy = proxy.as_ref().ok();
        pins = Pins::load(dir.join("pins"));
        mocks = Mocks::load(
            dir.join("mocks.json"),
            proxy.map(|it| it.mocks.clone()).unwrap_or_default(),
        );
        breakpoints = Breakpoints::load(
            dir.join("breakpoints.json"),
            proxy.map(|it| it.breakpoints.clone()).unwrap_or_default(),
        );
        slowdowns = Slowdowns::load(
            dir.join("slowdowns.json"),
            proxy.map(|it| it.slowdowns.clone()).unwrap_or_default(),
        );
        reroutes = Reroutes::load(
            dir.join("reroutes.json"),
            proxy.map(|it| it.reroutes.clone()).unwrap_or_default(),
        );
        let read = proxy.map(|it| it.this_mac.read_apps.clone());
        read_apps = ReadApps::load(dir.join("read-apps.json"), read.unwrap_or_default());
        local_servers = LocalServers::load(dir.join("local-servers.json"), Arc::default());
        layout_file = Some(dir.join("layout.json"));
    }
    let (status, changes) = match proxy {
        Ok(proxy) => {
            forward_events(proxy.events, app.handle());
            let (sender, changes) = mpsc::channel();
            // Opens the ports of the ones from the last time.
            let _ = sender.send(Change::StandIn(local_servers.list().clone()));
            let app = app.handle();
            // Away from the UI thread, because the tools behind it take a while.
            thread::spawn(move || {
                make_changes(
                    changes,
                    proxy.addr,
                    proxy.entrances,
                    proxy.ca_cert,
                    proxy.this_mac,
                    settings.claude_port,
                    app.clone(),
                );
                // For an update, which waits until the Mac's settings are as they were.
                app.quit();
            });
            (format!("Listening on {}", proxy.addr), Some(sender))
        }
        Err(error) => (format!("Proxy is not running: {error:#}"), None),
    };
    // For all windows. One that has its own would not follow a change in the settings.
    app.handle().set_color_scheme(settings.appearance);
    let handle = app.handle();
    // Draws the window again when an image is ready.
    let images = ImageCache::new(Arc::new(move || handle.update(|_, _| {})));
    let handle = app.handle();
    // Runs once the app does, which is when macOS takes shortcuts.
    handle.update(|state, _| state.register_saved_shortcut());
    app.init(move || {
        let mut state = Peekwire::new(status, changes, pins, mocks, breakpoints, images);
        state.slowdowns = slowdowns;
        state.reroutes = reroutes;
        state.read_apps = read_apps;
        state.local_servers = local_servers;
        state.exchanges.limits = settings.limits;
        state.settings = settings;
        state.settings_file = settings_file;
        state.updates = Updates::start(handle.clone(), state.settings.checks_updates);
        if let Ok(dir) = data_dir() {
            state.usage = Usage::load(dir.join("usage.json"));
            state.usage.count(local_date(SystemTime::now()));
        }
        state.app = Some(handle);
        if let Some(path) = layout_file {
            state.restore_layout(path);
        }
        state
    })
    .run();
}

/// Every connection through the proxy takes two files, and macOS lets an app open only 256.
fn allow_many_connections() {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: both calls only use `limit`, which outlives them.
    let is_set = unsafe {
        libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) == 0 && {
            let most = limit.rlim_max.min(MAX_OPEN_FILES);
            limit.rlim_cur = limit.rlim_cur.max(most);
            libc::setrlimit(libc::RLIMIT_NOFILE, &limit) == 0
        }
    };
    if !is_set {
        eprintln!("could not raise the number of connections");
    }
}

/// Where Peekwire keeps its files.
fn data_dir() -> anyhow::Result<PathBuf> {
    let home = env::home_dir().context("could not find the home directory")?;
    Ok(home.join("Library/Application Support/peekwire"))
}

fn start_proxy(port: u16) -> anyhow::Result<RunningProxy> {
    // Loopback only: the simulator shares the Mac's network, so nothing else needs to connect.
    proxy::start(
        SocketAddr::from(([127, 0, 0, 1], port)),
        &data_dir()?,
        simulator::app_at,
    )
}

/// Hands every proxy event to the UI thread.
fn forward_events(mut events: UnboundedReceiver<Event>, app: AppHandle<Peekwire>) {
    thread::spawn(move || {
        while let Some(event) = events.blocking_recv() {
            // Something waits for the user, who may have closed the window.
            if matches!(event, Event::Paused { .. }) {
                app.show();
            }
            app.update(|state, _| state.handle_event(event));
        }
    });
}

/// Makes the `changes` that the user asks for and reports what came of them. While the simulators
/// are connected, it also picks up those that start later.
///
/// Files remember what is on, so that the user is only asked once.
fn make_changes(
    changes: Receiver<Change>,
    proxy: SocketAddr,
    entrances: Entrances,
    ca_cert: PathBuf,
    this_mac: ThisMac,
    claude_port: u16,
    app: AppHandle<Peekwire>,
) {
    let previous_proxies = ca_cert.with_file_name("previous-proxies.json");
    let connect_file = ca_cert.with_file_name("connect-simulators");
    let mac_file = ca_cert.with_file_name("record-mac");
    if let Err(error) = simulator::restore_leftover(proxy, &previous_proxies) {
        eprintln!("could not check the Mac's proxy settings: {error:#}");
    }
    let claude_file = ca_cert.with_file_name("connect-claude");
    let mut claude = None;
    if claude_file.exists() {
        connect_claude(&mut claude, claude_port, true, &ca_cert, &app);
    }
    let connect = || Connection::new(entrances.clone(), ca_cert.clone());
    let mut connection = connect_file.exists().then(connect);
    let mut records_mac = mac_file.exists();
    let mut system_proxy = None;
    let mut stand_ins = Vec::new();
    let mut reported = None;
    loop {
        let mut devices = connection.as_mut().map(Connection::refresh).transpose();
        if devices.is_err() {
            connection = None;
        }
        let needs_proxy = records_mac
            || connection
                .as_ref()
                .is_some_and(Connection::needs_system_proxy);
        if !needs_proxy {
            // Restores the Mac's settings.
            system_proxy = None;
        } else if system_proxy.is_none() {
            match SystemProxy::set(proxy, &previous_proxies) {
                Ok(it) => system_proxy = Some(it),
                Err(error) => {
                    connection = None;
                    records_mac = false;
                    devices = Err(error.context("could not change the Mac's proxy"));
                }
            }
        }
        this_mac.is_recorded.store(records_mac, Ordering::Relaxed);
        // The apps of all other simulators would not accept the certificate.
        let trusting = connection.as_ref().map(|it| it.trusting().clone());
        *this_mac.trusting_simulators.write().unwrap() = Some(trusting.unwrap_or_default());
        let status = match devices {
            Ok(None) => SimulatorStatus::Disconnected,
            Ok(Some(devices)) if devices.is_empty() => SimulatorStatus::Waiting,
            Ok(Some(devices)) => SimulatorStatus::Connected { devices },
            Err(error) => SimulatorStatus::Failed(format!("{error:#}")),
        };
        let report = (status, records_mac);
        if reported.as_ref() != Some(&report) {
            reported = Some(report.clone());
            app.update(move |state, _| {
                state.set_simulator_status(report.0);
                state.records_mac = report.1;
            });
        }

        let change = if connection.is_some() {
            changes.recv_timeout(SIMULATOR_CHECK_INTERVAL)
        } else {
            changes.recv().map_err(RecvTimeoutError::from)
        };
        match change {
            Ok(Change::ConnectSimulators(is_on)) => {
                connection = is_on.then(connect);
                remember(&connect_file, is_on);
                // The window shows that it waits, also when nothing changes.
                reported = None;
            }
            Ok(Change::RecordMac(is_on)) => {
                records_mac = is_on;
                remember(&mac_file, is_on);
            }
            Ok(Change::ReadApp(name)) => {
                let (ca_cert, app) = (ca_cert.clone(), app.clone());
                // The user may take a while to enter their password.
                thread::spawn(move || {
                    let trusted = simulator::trust_on_this_mac(&ca_cert);
                    app.update(|state, _| state.read_app(name, trusted));
                });
            }
            Ok(Change::StandIn(servers)) => {
                let error = stand_in(&entrances, &mut stand_ins, servers.clone());
                let is_closed = |it: &LocalServer| {
                    it.is_on && !stand_ins.iter().any(|(server, _)| server == it)
                };
                let closed = servers.into_iter().filter(is_closed).collect();
                app.update(move |state, _| {
                    // Whoever asked has cleared the last error. Another one stays, such as why
                    // Claude Code cannot connect.
                    if error.is_some() {
                        state.error = error;
                    }
                    state.closed_servers = closed;
                });
            }
            Ok(Change::ConnectClaude(is_on)) => {
                connect_claude(&mut claude, claude_port, is_on, &ca_cert, &app);
                remember(&claude_file, claude.is_some());
            }
            Ok(Change::CheckLoginItem) => {
                let status = rune::login_item_status();
                app.update(move |state, _| state.login_item = Some(status));
            }
            Ok(Change::OpenAtLogin(is_on)) => {
                let changed = rune::set_login_item(is_on);
                app.update(move |state, _| match changed {
                    Ok(status) => state.login_item = Some(status),
                    Err(error) => {
                        state.error =
                            Some(format!("Could not change what opens at login: {error}"));
                    }
                });
            }
            Ok(Change::CheckCertificate) => {
                let is_trusted = simulator::is_trusted_on_this_mac(&ca_cert).ok();
                app.update(move |state, _| state.trusts_certificate = is_trusted);
            }
            Ok(Change::ShowCertificate) => {
                let finder = Command::new("/usr/bin/open")
                    .arg("-R")
                    .arg(&ca_cert)
                    .status();
                if !finder.is_ok_and(|it| it.success()) {
                    let error = format!("Could not show {} in the Finder", ca_cert.display());
                    app.update(move |state, _| state.error = Some(error));
                }
            }
            Ok(Change::DistrustCertificate) => {
                let (ca_cert, app) = (ca_cert.clone(), app.clone());
                // The user may take a while to enter their password.
                thread::spawn(move || {
                    let distrusted = simulator::distrust_on_this_mac(&ca_cert);
                    let is_trusted = simulator::is_trusted_on_this_mac(&ca_cert).ok();
                    app.update(move |state, _| state.distrust(distrusted, is_trusted));
                });
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// Starts or stops the server for Claude Code and tells the window how to reach it.
fn connect_claude(
    server: &mut Option<claude::Server>,
    port: u16,
    is_on: bool,
    ca_cert: &Path,
    app: &AppHandle<Peekwire>,
) {
    *server = None;
    let mut error = None;
    if is_on {
        let token_file = ca_cert.with_file_name("claude-token");
        let mut tries = 0;
        // A port that has just been closed takes a moment to become free.
        while server.is_none() && tries < PORT_TRIES {
            if tries > 0 {
                thread::sleep(PORT_WAIT);
            }
            tries += 1;
            match claude::Server::start(port, &token_file, run_tools(app.clone())) {
                Ok(it) => *server = Some(it),
                Err(it) => error = Some(it),
            }
        }
    }
    let command = server.as_ref().map(claude::Server::setup_command);
    let error = error.filter(|_| command.is_none());
    app.update(move |state, _| {
        state.claude_command = command;
        state.claude_error = error.map(|it| format!("Claude Code cannot connect: {it:#}"));
    });
}

/// Runs the tools that Claude asks for on the UI thread, which has the requests and the mocks.
fn run_tools(app: AppHandle<Peekwire>) -> Arc<claude::Call> {
    Arc::new(move |name, arguments| {
        let (sender, answer) = oneshot::channel();
        app.update(move |state, _| {
            let _ = sender.send(claude::call(state, &name, &arguments));
        });
        Box::pin(async move {
            let answer = tokio::time::timeout(CLAUDE_PATIENCE, answer).await;
            let answer = answer.ok().and_then(Result::ok);
            answer.unwrap_or_else(|| Err("Peekwire's window did not answer".to_string()))
        })
    })
}

/// Closes the ports in `open` that `servers` no longer want and opens the ones that are missing.
/// Returns why some of them could not be opened.
fn stand_in(
    entrances: &Entrances,
    open: &mut Vec<(LocalServer, Entrance)>,
    servers: Vec<LocalServer>,
) -> Option<String> {
    open.retain(|(server, _)| servers.contains(server));
    let mut errors = Vec::new();
    for server in servers {
        if !server.is_on || open.iter().any(|(it, _)| *it == server) {
            continue;
        }
        let mut error = None;
        // A port that has just been closed takes a moment to become free.
        let entrance = (0..PORT_TRIES).find_map(|attempt| {
            if attempt > 0 {
                thread::sleep(PORT_WAIT);
            }
            let entrance = entrances.stand_in(server.port, server.server.clone());
            entrance.map_err(|it| error = Some(it)).ok()
        });
        if let Some(entrance) = entrance {
            open.push((server, entrance));
        } else if let Some(error) = error {
            errors.push(format!("Could not open port {}: {error:#}", server.port));
        }
    }
    (!errors.is_empty()).then(|| errors.join(". "))
}

/// `file` exists while the choice it stands for is on.
fn remember(file: &Path, is_on: bool) {
    let saved = if is_on {
        fs::write(file, "")
    } else {
        fs::remove_file(file)
    };
    if let Err(error) = saved {
        eprintln!("could not remember the choice for the next start: {error}");
    }
}

#[cfg(test)]
mod tests {
    use std::{
        net::{TcpListener, TcpStream},
        process,
    };

    use hudsucker::hyper::Uri;

    use super::*;

    #[test]
    fn opens_and_closes_the_ports_of_local_servers() {
        let dir = env::temp_dir().join(format!("peekwire-local-servers-{}", process::id()));
        let proxy = proxy::start(([127, 0, 0, 1], 0).into(), &dir, |_| None).unwrap();
        fs::remove_dir_all(dir).unwrap();
        let port = TcpListener::bind(("127.0.0.1", 0))
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let server = |address: &'static str, is_on| LocalServer {
            is_on,
            port,
            server: Uri::from_static(address),
        };
        let is_open = || TcpStream::connect(("127.0.0.1", port)).is_ok();
        let mut open = Vec::new();

        let first = vec![server("http://localhost:3000", true)];
        assert_eq!(stand_in(&proxy.entrances, &mut open, first), None);
        assert!(is_open());
        // The same port for another server has to wait until the first one has let go of it.
        let second = vec![server("http://localhost:4000", true)];
        assert_eq!(stand_in(&proxy.entrances, &mut open, second), None);
        assert!(is_open());
        assert_eq!(open.len(), 1);

        let off = vec![server("http://localhost:4000", false)];
        assert_eq!(stand_in(&proxy.entrances, &mut open, off), None);
        assert!(open.is_empty());
        let is_closed = (0..100).any(|_| {
            thread::sleep(Duration::from_millis(10));
            !is_open()
        });
        assert!(is_closed);
    }

    #[test]
    fn opens_the_other_ports_when_one_is_taken() {
        let dir = env::temp_dir().join(format!("peekwire-taken-port-{}", process::id()));
        let proxy = proxy::start(([127, 0, 0, 1], 0).into(), &dir, |_| None).unwrap();
        fs::remove_dir_all(dir).unwrap();
        let listen = || TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let (taken, free) = (listen(), listen());
        let ports = [&taken, &free].map(|it| it.local_addr().unwrap().port());
        drop(free);
        let servers = ports.map(|port| LocalServer {
            is_on: true,
            port,
            server: Uri::from_static("http://localhost:3000"),
        });
        let mut open = Vec::new();

        let error = stand_in(&proxy.entrances, &mut open, servers.to_vec()).unwrap();

        assert!(error.contains(&ports[0].to_string()), "{error}");
        assert!(!error.contains(&ports[1].to_string()), "{error}");
        assert_eq!(open.len(), 1);
        assert!(TcpStream::connect(("127.0.0.1", ports[1])).is_ok());
    }
}
