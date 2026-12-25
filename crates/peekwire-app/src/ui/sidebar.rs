use hudsucker::hyper::Method;
use rune::{El, Icon, col, el, icon, row};
use rune_kit::{
    ControlSize, Kit, MenuItem, Sidebar, SidebarHeader, SidebarRow, Switch, glyphs, shell::Reorder,
};

use crate::{
    app::{MenuTarget, Peekwire},
    exchanges::table::{Exchange, ExchangeTable, Source},
    proxy::{Mock, StopsAt, THIS_MAC},
    saved::mock_groups,
};

use super::{
    dialogs::{name_editor::Named, slowdown_editor::effect},
    icons,
    menu::{action_item, copy_item, hide_item, read_item, target_menu},
};

pub const HIDDEN_SECTION: &str = "Hidden";

pub const ROW_HEIGHT: f32 = 34.;
/// The height of a row with a second line.
const TALL_ROW_HEIGHT: f32 = 50.;
/// The space between two rows.
pub const ROW_GAP: f32 = 4.;
/// The space between two sections.
const SECTION_GAP: f32 = 12.;
/// How far the mocks of a group stand to the right of it.
const GROUP_INDENT: f32 = 12.;

/// Paths with an id in them can fill a folder with thousands of others.
const MAX_FOLDERS: usize = 100;

pub fn sidebar(state: &Peekwire, kit: &Kit, overlays: &mut Vec<El>) -> El {
    let exchanges = &state.exchanges;
    let filter = exchanges.filter();
    let pinned = state.pins.iter().filter(|source| !filter.hides(source));
    let unpinned = |sources: Vec<Source>| {
        sources
            .iter()
            .filter(|source| !state.pins.contains(source))
            .map(|source| source_tree(state, source, 0, kit))
            .collect()
    };
    let devices = exchanges.devices().keys().cloned().map(Source::Device);
    let apps = exchanges.apps().keys().cloned().map(Source::App);
    let domains = exchanges.hosts().keys().cloned().map(Source::Host);
    let hidden_apps = filter.hidden_apps.iter().cloned().map(Source::App);
    let hidden_domains = filter.hidden_domains.iter().cloned().map(Source::Host);
    let mocks = state.mocks.list();
    let breakpoints = state.breakpoints.list();
    let slowdowns = state.slowdowns.list();
    let reroutes = state.reroutes.list();
    let local_servers = state.local_servers.list();
    let sections: [(&'static str, Vec<El>); 10] = [
        (
            "Pinned",
            pinned.map(|it| source_tree(state, it, 0, kit)).collect(),
        ),
        (
            "Devices",
            // With a single one they all come from it.
            if exchanges.has_several_devices() {
                unpinned(devices.collect())
            } else {
                Vec::new()
            },
        ),
        ("Apps", unpinned(apps.collect())),
        ("Domains", unpinned(domains.collect())),
        (
            "Mocks",
            mock_groups::groups(&mocks)
                .into_iter()
                .flat_map(|(group, places)| mock_rows(state, &mocks, group, &places, kit))
                .collect(),
        ),
        (
            "Breakpoints",
            breakpoints
                .iter()
                .enumerate()
                .map(|(index, it)| {
                    let request = format!("{} {}", it.method, it.url);
                    let help = match it.stops_at {
                        StopsAt::Request => format!("Stops {request}"),
                        StopsAt::Response => format!("Stops the response to {request}"),
                        StopsAt::Both => format!("Stops {request} and its response"),
                    };
                    let (title, subtitle) = request_titles("", &it.method, &it.url, None);
                    let rule = Rule {
                        kind: &BREAKPOINT,
                        index,
                        order: None,
                        is_on: it.is_on,
                        is_failing: false,
                        title,
                        subtitle,
                        help,
                    };
                    rule.row(kit)
                })
                .collect(),
        ),
        (
            "Slowdowns",
            slowdowns
                .iter()
                .enumerate()
                .map(|(index, it)| {
                    let (host, path) = host_and_path(&it.url);
                    let effect = effect(it);
                    let rule = Rule {
                        kind: &SLOWDOWN,
                        index,
                        order: None,
                        is_on: it.is_on,
                        is_failing: false,
                        title: path.to_string(),
                        subtitle: format!("{effect} {host}"),
                        help: format!("Slows down {}: {effect}", it.url),
                    };
                    rule.row(kit)
                })
                .collect(),
        ),
        (
            "Reroutes",
            reroutes
                .iter()
                .enumerate()
                .map(|(index, it)| {
                    let bare = |url: &str| {
                        let bare = url.split_once("://").map_or(url, |it| it.1);
                        bare.trim_end_matches('/').to_string()
                    };
                    let rule = Rule {
                        kind: &REROUTE,
                        index,
                        order: None,
                        is_on: it.is_on,
                        is_failing: false,
                        title: bare(&it.from),
                        subtitle: format!("→ {}", bare(&it.to)),
                        help: format!("Sends requests to {} to {} instead", it.from, it.to),
                    };
                    rule.row(kit)
                })
                .collect(),
        ),
        (
            "Local Servers",
            local_servers
                .iter()
                .enumerate()
                .map(|(index, it)| {
                    let server = it.server.to_string();
                    let server = server.trim_end_matches('/');
                    let is_closed = state.closed_servers.contains(it);
                    let (subtitle, help) = if is_closed {
                        (
                            "Port not available".to_string(),
                            format!(
                                "Another program may use port {}. Quit it and switch this off and \
                                 on, or choose another port.",
                                it.port
                            ),
                        )
                    } else {
                        (
                            server.to_string(),
                            format!(
                                "Passes what apps send to http://localhost:{} on to {server}",
                                it.port
                            ),
                        )
                    };
                    let rule = Rule {
                        kind: &LOCAL_SERVER,
                        index,
                        order: None,
                        is_on: it.is_on,
                        is_failing: is_closed,
                        title: format!("localhost:{}", it.port),
                        subtitle,
                        help,
                    };
                    rule.row(kit)
                })
                .collect(),
        ),
        (
            HIDDEN_SECTION,
            hidden_apps
                .chain(hidden_domains)
                .map(|it| hidden_row(it, kit))
                .collect(),
        ),
    ];

    let sidebar = Sidebar::new()
        .label("Filters")
        .row_gap(SECTION_GAP)
        .header_padding(8., SECTION_GAP)
        .header(
            col()
                .w_full()
                .gap(ROW_GAP)
                .child(source_row(state, &Source::All, 0, kit))
                .children(state.needs_android_setup().then(|| {
                    SidebarRow::new("Set Up Android…")
                        .height(ROW_HEIGHT)
                        .icon(&glyphs::WARNING)
                        .on_select(|state: &mut Peekwire, _| state.open_android_setup())
                        .build(kit)
                        .key("set-up-android")
                })),
        );
    let sidebar = sections
        .into_iter()
        .filter(|(_, rows)| !rows.is_empty())
        .fold(sidebar, |sidebar, (title, rows)| {
            let count = match title {
                // There are rows for their groups and scenarios too.
                "Mocks" => mocks.len(),
                _ => rows.len(),
            };
            sidebar.child(section(state, title, count, rows, kit))
        });
    let sidebar = with_rule_menu(state, &MOCK, sidebar.build(kit), kit, overlays);
    let sidebar = with_rule_menu(state, &BREAKPOINT, sidebar, kit, overlays);
    let sidebar = with_rule_menu(state, &SLOWDOWN, sidebar, kit, overlays);
    let sidebar = with_rule_menu(state, &REROUTE, sidebar, kit, overlays);
    let sidebar = with_rule_menu(state, &LOCAL_SERVER, sidebar, kit, overlays);
    let sidebar = with_group_menu(state, sidebar, kit, overlays);
    let sidebar = with_scenario_menu(state, sidebar, kit, overlays);
    with_source_menu(state, sidebar, kit, overlays)
}

/// Rune's own `SidebarSection` fades its rows in place while the sections below slide over them,
/// so every section looks different. Here the rows are cut off by the section's moving edge.
fn section(state: &Peekwire, title: &'static str, count: usize, rows: Vec<El>, kit: &Kit) -> El {
    let is_collapsed = state.collapsed_sections.contains(title);
    let header = SidebarHeader::new(title)
        .count(count)
        .collapsed(is_collapsed)
        .on_toggle(move |state: &mut Peekwire, _| state.toggle_section(title))
        .build(kit)
        .sticky_top(0.);
    col()
        .key(title)
        .role("group")
        .label(title)
        .w_full()
        .child(header)
        .child(disclosed(rows, !is_collapsed, kit))
}

/// Rows that slide in and out below the one that opens them.
fn disclosed(rows: Vec<El>, is_open: bool, kit: &Kit) -> El {
    let rows = col()
        .key("rows")
        .w_full()
        .gap(ROW_GAP)
        .children(rows)
        .animated_height_auto(is_open, kit.motion.disclosure);
    if is_open {
        rows
    } else {
        // Out of reach of the arrow keys and VoiceOver too.
        rows.inert().a11y_hidden()
    }
}

/// A row and, below it, the folders of the paths on a domain.
fn source_tree(state: &Peekwire, source: &Source, depth: u8, kit: &Kit) -> El {
    let row = source_row(state, source, depth, kit);
    let (Source::Host(host) | Source::Path { host, .. }) = source else {
        return row;
    };
    let is_open = state.open_folders.contains(source);
    let mut rows = Vec::new();
    if let Some(folder) = state.exchanges.folder(source)
        && (is_open || state.closed_folder.as_ref() == Some(source))
    {
        let parent = match source {
            Source::Path { path, .. } => path,
            _ => "",
        };
        rows.extend(folder.folders.keys().take(MAX_FOLDERS).map(|name| {
            let child = Source::Path {
                host: host.clone(),
                path: format!("{parent}/{name}"),
            };
            source_tree(state, &child, depth.saturating_add(1), kit)
        }));
        let more = folder.folders.len().saturating_sub(MAX_FOLDERS);
        if more > 0 {
            let more = SidebarRow::new(format!("{more} more"))
                .height(ROW_HEIGHT)
                .depth(depth.saturating_add(2));
            rows.push(more.build(kit).key("more").focusable(false));
        }
    }
    col()
        .key(format!("tree-{}", source_key(source)))
        .w_full()
        .gap(if is_open { ROW_GAP } else { 0. })
        .child(row)
        .child(disclosed(rows, is_open, kit))
}

/// Opens and closes the folders of a domain or of another folder.
fn disclosure(state: &Peekwire, source: &Source, kit: &Kit) -> El {
    let is_open = state.open_folders.contains(source);
    let toggled = source.clone();
    let glyph = if is_open {
        kit.glyph.triangle_down
    } else {
        kit.glyph.triangle_right
    };
    row()
        .key(format!("folders-{}", source_key(source)))
        .role("button")
        .label("Paths")
        .expanded(is_open)
        .size(16., ROW_HEIGHT)
        .center()
        .child(icon(glyph, 12.).color(kit.c.icon_faint))
        .on_press(move |state: &mut Peekwire| state.toggle_folder(&toggled))
        // The arrow keys step through the rows.
        .focusable(false)
}

fn source_key(source: &Source) -> String {
    match source {
        Source::All => "all".to_string(),
        Source::Device(udid) => format!("device-{udid}"),
        Source::App(name) => format!("app-{name}"),
        Source::Host(name) => format!("host-{name}"),
        Source::Path { host, path } => format!("path-{host}{path}"),
    }
}

/// The row of all requests, a simulator, an app, a domain or a folder of its paths.
fn source_row(state: &Peekwire, source: &Source, depth: u8, kit: &Kit) -> El {
    let exchanges = &state.exchanges;
    let folder = exchanges.folder(source);
    let has_folders = folder.is_some_and(|it| !it.folders.is_empty());
    let (label, icon, count) = match source {
        Source::All => ("All requests", Some(&icons::LIST), Some(exchanges.len())),
        Source::Device(udid) => (
            state.device_name(udid),
            Some(icons::device(udid == THIS_MAC)),
            exchanges.devices().get(udid).copied(),
        ),
        Source::App(name) => (
            name.as_str(),
            Some(icons::device(exchanges.is_mac_app(name))),
            exchanges.apps().get(name).copied(),
        ),
        Source::Host(name) => (
            name.as_str(),
            Some(&icons::GLOBE),
            folder.map(|it| it.count),
        ),
        // A pinned one stands alone, so it needs its whole path.
        Source::Path { path, .. } if depth == 0 => (
            path.as_str(),
            Some(&icons::GLOBE),
            folder.map(|it| it.count),
        ),
        Source::Path { path, .. } => {
            let name = path.rsplit('/').next().unwrap_or_default();
            (name, None, folder.map(|it| it.count))
        }
    };
    let selected = source.clone();
    let mut row = SidebarRow::new(label).height(ROW_HEIGHT).depth(depth);
    if let Some(icon) = icon {
        row = row.icon(icon);
    } else if has_folders {
        row = row.avatar(disclosure(state, source, kit));
    } else {
        row = row.avatar(el());
    }
    let mut row = row
        .detail(count.unwrap_or_default().to_string())
        .selected(exchanges.filter().source == *source)
        .on_select(move |state: &mut Peekwire, _| {
            state.update_filter(|filter| filter.source = selected.clone());
        })
        .build(kit)
        .key(source_key(source));
    if has_folders && icon.is_some() {
        // In the free space before the icon, so that all icons stay below each other.
        row = row.child(disclosure(state, source, kit).absolute(-4., 0.));
    }
    if let Source::Path { host, path } = source {
        row = row.help(format!("{host}{path}"));
    }
    with_menu(row, source.clone())
}

/// An app or a domain that shows its requests again when pressed.
fn hidden_row(source: Source, kit: &Kit) -> El {
    let (Source::App(name) | Source::Host(name)) = &source else {
        return el();
    };
    let shown = source.clone();
    let row = SidebarRow::new(name.as_str())
        .height(ROW_HEIGHT)
        .icon(&glyphs::EYE_OFF)
        .select_only()
        .on_select(move |state: &mut Peekwire, _| {
            state.update_filter(|filter| filter.show(&shown));
        })
        .build(kit)
        .help("Show these requests again")
        .key(format!("hidden-{name}"));
    with_menu(row, source)
}

/// What mocks, breakpoints, slowdowns, reroutes and local servers do differently in the sidebar.
struct RuleKind {
    key: &'static str,
    icon: &'static Icon,
    switch_label: &'static str,
    toggle: fn(&mut Peekwire, usize),
    edit: fn(&mut Peekwire, usize),
    delete: fn(&mut Peekwire, usize),
    menu_target: fn(usize) -> MenuTarget,
    /// The place of the one the open menu acts on.
    menu_index: fn(&MenuTarget) -> Option<usize>,
}

const MOCK: RuleKind = RuleKind {
    key: "mock",
    icon: &icons::MOCK,
    switch_label: "Answer with this mock",
    toggle: |state, index| {
        state.update_mocks(|mocks| mocks[index].is_on = !mocks[index].is_on);
    },
    edit: Peekwire::edit_mock,
    delete: |state, index| state.update_mocks(|mocks| drop(mocks.remove(index))),
    menu_target: MenuTarget::Mock,
    menu_index: |target| match target {
        MenuTarget::Mock(index) => Some(*index),
        _ => None,
    },
};

const BREAKPOINT: RuleKind = RuleKind {
    key: "breakpoint",
    icon: &icons::BREAKPOINT,
    switch_label: "Stop at this breakpoint",
    toggle: |state, index| {
        state
            .breakpoints
            .update(|breakpoints| breakpoints[index].is_on = !breakpoints[index].is_on);
    },
    edit: Peekwire::edit_breakpoint,
    delete: |state, index| {
        state
            .breakpoints
            .update(|breakpoints| drop(breakpoints.remove(index)));
    },
    menu_target: MenuTarget::Breakpoint,
    menu_index: |target| match target {
        MenuTarget::Breakpoint(index) => Some(*index),
        _ => None,
    },
};

const SLOWDOWN: RuleKind = RuleKind {
    key: "slowdown",
    icon: &glyphs::CLOCK,
    switch_label: "Use this slowdown",
    toggle: |state, index| {
        state
            .slowdowns
            .update(|slowdowns| slowdowns[index].is_on = !slowdowns[index].is_on);
    },
    edit: Peekwire::edit_slowdown,
    delete: |state, index| {
        state
            .slowdowns
            .update(|slowdowns| drop(slowdowns.remove(index)));
    },
    menu_target: MenuTarget::Slowdown,
    menu_index: |target| match target {
        MenuTarget::Slowdown(index) => Some(*index),
        _ => None,
    },
};

const REROUTE: RuleKind = RuleKind {
    key: "reroute",
    icon: &glyphs::ARROW_RIGHT,
    switch_label: "Send these requests to the other server",
    toggle: |state, index| {
        state
            .reroutes
            .update(|reroutes| reroutes[index].is_on = !reroutes[index].is_on);
    },
    edit: Peekwire::edit_reroute,
    delete: |state, index| {
        state
            .reroutes
            .update(|reroutes| drop(reroutes.remove(index)));
    },
    menu_target: MenuTarget::Reroute,
    menu_index: |target| match target {
        MenuTarget::Reroute(index) => Some(*index),
        _ => None,
    },
};

const LOCAL_SERVER: RuleKind = RuleKind {
    key: "local-server",
    icon: &icons::LAPTOP,
    switch_label: "Stand in for this server",
    toggle: |state, index| {
        state.update_local_servers(|servers| servers[index].is_on = !servers[index].is_on);
    },
    edit: Peekwire::edit_local_server,
    delete: |state, index| state.update_local_servers(|servers| drop(servers.remove(index))),
    menu_target: MenuTarget::LocalServer,
    menu_index: |target| match target {
        MenuTarget::LocalServer(index) => Some(*index),
        _ => None,
    },
};

fn host_and_path(url: &str) -> (&str, &str) {
    let address = url.split_once("://").map_or(url, |it| it.1);
    address.split_at(address.find('/').unwrap_or(0))
}

/// The title of a rule about the requests to `url`, and what stands below it.
fn request_titles(
    name: &str,
    method: &Method,
    url: &str,
    detail: Option<String>,
) -> (String, String) {
    let (host, path) = host_and_path(url);
    // Many of them share a domain, so the path comes first.
    let (title, place) = if name.is_empty() {
        (path, host)
    } else {
        (name, path)
    };
    let detail = detail.map(|it| format!("{it} ")).unwrap_or_default();
    (title.to_string(), format!("{detail}{method} {place}"))
}

/// Which mocks can be dragged past each other: those of a group.
struct Order {
    group: String,
    drag: Reorder,
    /// The place of the first one in the list, and how many there are.
    first: usize,
    count: usize,
}

fn new_drag() -> Reorder {
    Reorder::new().gap(ROW_GAP)
}

/// The mocks at `places`, below their group and its scenarios if they have one.
fn mock_rows(
    state: &Peekwire,
    mocks: &[Mock],
    group: &str,
    places: &[usize],
    kit: &Kit,
) -> Vec<El> {
    let rows = places.iter().map(|&index| {
        let mock = &mocks[index];
        let status = match mock.hangs {
            true => "No answer".to_string(),
            false => mock.status.as_u16().to_string(),
        };
        let (title, subtitle) =
            request_titles(&mock.name, &mock.method, &mock.url, Some(status.clone()));
        let app = mock.app.as_ref();
        let rule = Rule {
            kind: &MOCK,
            index,
            order: Some(Order {
                group: group.to_string(),
                drag: state
                    .mock_orders
                    .get(group)
                    .copied()
                    .unwrap_or_else(new_drag),
                first: places[0],
                count: places.len(),
            }),
            is_on: mock.is_on,
            is_failing: false,
            title,
            subtitle: format!(
                "{subtitle}{}",
                app.map(|it| format!(" · {it}")).unwrap_or_default()
            ),
            help: format!(
                "Answers {} {}{} with {status}",
                mock.method,
                mock.url,
                app.map(|it| format!(" from {it}")).unwrap_or_default()
            ),
        };
        rule.row(kit)
    });
    if group.is_empty() {
        return rows.collect();
    }
    let is_open = !state.closed_groups.contains(group);
    let scenarios = mock_groups::scenarios(mocks, group);
    let scenarios = scenarios
        .iter()
        .map(|it| scenario_row(mocks, group, it, kit));
    let rows = scenarios.chain(rows).collect();
    let group = col()
        .key(format!("mock-group-{group}"))
        .w_full()
        .gap(if is_open { ROW_GAP } else { 0. })
        .child(group_row(mocks, group, places, is_open, kit))
        .child(disclosed(rows, is_open, kit).pl(GROUP_INDENT));
    vec![group]
}

/// A group of mocks with a switch for all of them.
fn group_row(mocks: &[Mock], group: &str, places: &[usize], is_open: bool, kit: &Kit) -> El {
    let is_on = places.iter().any(|it| mocks[*it].is_on);
    let [switched, toggled, target] = [(); 3].map(|()| group.to_string());
    let switch = Switch::new(is_on)
        .control_size(ControlSize::Mini)
        .label("Answer with the mocks of this group")
        .hide_label()
        .on_toggle(move |state: &mut Peekwire| {
            state.update_mocks(|mocks| {
                for mock in mocks.iter_mut().filter(|it| it.group == switched) {
                    mock.is_on = !is_on;
                }
            });
        })
        .build(kit)
        .key(format!("mock-group-switch-{group}"));
    let glyph = if is_open {
        &glyphs::FOLDER_OPEN
    } else {
        &glyphs::FOLDER
    };
    SidebarRow::new(group)
        .height(ROW_HEIGHT)
        .icon(glyph)
        .detail(places.len().to_string())
        .trailing(switch)
        .select_only()
        .on_select(move |state: &mut Peekwire, _| state.toggle_mock_group(&toggled))
        .build(kit)
        .expanded(is_open)
        .key(format!("mock-group-row-{group}"))
        .on_secondary_press(move |state: &mut Peekwire, press, _| {
            state.menu = Some((MenuTarget::MockGroup(target.clone()), press));
        })
}

/// Switches to the scenario when pressed.
fn scenario_row(mocks: &[Mock], group: &str, name: &str, kit: &Kit) -> El {
    let is_active = mock_groups::is_active(mocks, group, name);
    let key = format!("scenario-{group}-{name}");
    let [group, target_group] = [(); 2].map(|()| group.to_string());
    let [used, target_name] = [(); 2].map(|()| name.to_string());
    let icon = if is_active {
        &glyphs::CHECK
    } else {
        &icons::START
    };
    SidebarRow::new(name)
        .height(ROW_HEIGHT)
        .icon(icon)
        .select_only()
        .on_select(move |state: &mut Peekwire, _| {
            state.update_mocks(|mocks| mock_groups::use_scenario(mocks, &group, &used));
        })
        .build(kit)
        .help("Turn on the mocks of this scenario and turn off the others of the group")
        .key(key)
        .on_secondary_press(move |state: &mut Peekwire, press, _| {
            let target = MenuTarget::Scenario {
                group: target_group.clone(),
                name: target_name.clone(),
            };
            state.menu = Some((target, press));
        })
}

/// A mock, a breakpoint, a slowdown, a reroute or a local server.
struct Rule {
    kind: &'static RuleKind,
    /// Its place in the list.
    index: usize,
    /// How the mocks are dragged. The first one that fits a request answers it, while the order of
    /// breakpoints does not matter.
    order: Option<Order>,
    is_on: bool,
    /// Whether it does nothing although it is on, as the subtitle says.
    is_failing: bool,
    title: String,
    subtitle: String,
    help: String,
}

impl Rule {
    /// Opens in the editor when pressed.
    fn row(self, kit: &Kit) -> El {
        let Self { kind, index, .. } = self;
        let switch = Switch::new(self.is_on)
            .control_size(ControlSize::Mini)
            .label(kind.switch_label)
            .hide_label()
            .on_toggle(move |state: &mut Peekwire| (kind.toggle)(state, index))
            .build(kit)
            .key(format!("{}-switch-{index}", kind.key));
        let mut row = SidebarRow::new(self.title)
            .height(TALL_ROW_HEIGHT)
            .subtitle(self.subtitle)
            .icon(kind.icon)
            .trailing(switch)
            .select_only()
            .on_select(move |state: &mut Peekwire, _| (kind.edit)(state, index));
        if self.is_failing {
            row = row.subtitle_color(kit.c.danger.fg);
        }
        if let Some(order) = self.order {
            let Order { group, first, .. } = order;
            row = row.reorder_tx(
                &order.drag,
                index - first,
                order.count,
                move |state: &mut Peekwire| {
                    let drag = state.mock_orders.entry(group.clone());
                    drag.or_insert_with(new_drag)
                },
                move |state: &mut Peekwire, from, to, tx| {
                    state.update_mocks(|mocks| {
                        let mock = mocks.remove(first + from);
                        mocks.insert(first + to, mock);
                    });
                    // The rows are already where the drag left them.
                    tx.instant();
                },
            );
        }
        row.build(kit)
            .help(self.help)
            .key(format!("{}-{index}", kind.key))
            .on_secondary_press(move |state: &mut Peekwire, press, _| {
                state.menu = Some(((kind.menu_target)(index), press));
            })
    }
}

fn with_rule_menu(
    state: &Peekwire,
    kind: &'static RuleKind,
    sidebar: El,
    kit: &Kit,
    overlays: &mut Vec<El>,
) -> El {
    let open = state
        .menu
        .as_ref()
        .and_then(|(target, press)| Some(((kind.menu_index)(target)?, *press)));
    let index = open.map_or(0, |it| it.0);
    let edit = action_item("Edit…", move |state, _| (kind.edit)(state, index));
    let delete = action_item("Delete", move |state, _| (kind.delete)(state, index));
    target_menu(&format!("{}-menu", kind.key), sidebar, open.map(|it| it.1))
        .item(edit.icon(&icons::EDIT))
        .item(delete.icon(&icons::TRASH))
        .build(kit, overlays)
        // Otherwise a long address makes the whole sidebar wider than its pane.
        .w_full()
}

fn with_group_menu(state: &Peekwire, sidebar: El, kit: &Kit, overlays: &mut Vec<El>) -> El {
    let (group, press) = match &state.menu {
        Some((MenuTarget::MockGroup(group), press)) => (group.as_str(), Some(*press)),
        _ => ("", None),
    };
    let [scenario, renamed, dissolved] = [(); 3].map(|()| group.to_string());
    let mocks = state.mocks.list();
    let has_active = mocks.iter().any(|it| it.group == group && it.is_on);
    target_menu("mock-group-menu", sidebar, press)
        .item(
            action_item("New Scenario…", move |state, _| {
                state.edit_name(Named::NewScenario(scenario.clone()));
            })
            .icon(&glyphs::PLUS)
            // A scenario stands for the mocks that are on.
            .disabled(!has_active),
        )
        .item(
            action_item("Rename…", move |state, _| {
                state.edit_name(Named::Group(renamed.clone()));
            })
            .icon(&icons::EDIT),
        )
        .item(
            action_item("Ungroup", move |state, _| {
                state.update_mocks(|mocks| mock_groups::rename_group(mocks, &dissolved, ""));
            })
            .icon(&glyphs::FOLDER),
        )
        .build(kit, overlays)
        .w_full()
}

fn with_scenario_menu(state: &Peekwire, sidebar: El, kit: &Kit, overlays: &mut Vec<El>) -> El {
    let (group, name, press) = match &state.menu {
        Some((MenuTarget::Scenario { group, name }, press)) => {
            (group.as_str(), name.as_str(), Some(*press))
        }
        _ => ("", "", None),
    };
    let ids = [(); 3].map(|()| (group.to_string(), name.to_string()));
    let [updated, renamed, deleted] = ids;
    let mocks = state.mocks.list();
    let has_active = mocks.iter().any(|it| it.group == group && it.is_on);
    target_menu("scenario-menu", sidebar, press)
        .item(
            action_item("Update to Active Mocks", move |state, _| {
                let (group, name) = &updated;
                state.update_mocks(|mocks| mock_groups::save_scenario(mocks, group, name));
            })
            .icon(&glyphs::CHECK)
            .disabled(!has_active),
        )
        .item(
            action_item("Rename…", move |state, _| {
                let (group, name) = renamed.clone();
                state.edit_name(Named::Scenario { group, name });
            })
            .icon(&icons::EDIT),
        )
        .item(
            action_item("Delete", move |state, _| {
                let (group, name) = &deleted;
                state.update_mocks(|mocks| mock_groups::delete_scenario(mocks, group, name));
            })
            .icon(&icons::TRASH),
        )
        .build(kit, overlays)
        .w_full()
}

fn with_menu(row: El, source: Source) -> El {
    row.on_secondary_press(move |state: &mut Peekwire, press, _| {
        state.menu = Some((MenuTarget::Source(source.clone()), press));
    })
}

fn with_source_menu(state: &Peekwire, sidebar: El, kit: &Kit, overlays: &mut Vec<El>) -> El {
    let (source, press) = match &state.menu {
        Some((MenuTarget::Source(source), press)) => (source, Some(*press)),
        _ => (&Source::All, None),
    };
    let mut menu = target_menu("source-menu", sidebar, press);
    let name = match source {
        Source::All => {
            return menu
                .item(new_mock_item(state, source))
                .item(new_breakpoint_item(state, source))
                .item(new_slowdown_item(state, source))
                .item(new_reroute_item(String::new()))
                .item(new_local_server_item())
                .separator()
                .item(
                    action_item("Open Session…", |state, tx| state.open_session(tx))
                        .icon(&glyphs::FOLDER_OPEN),
                )
                .item(export_item(source))
                .build(kit, overlays);
        }
        Source::Device(udid) => state.device_name(udid),
        Source::App(name) | Source::Host(name) => name,
        Source::Path { path, .. } => path,
    };
    if state.exchanges.filter().hides(source) {
        return menu.item(show_item(name, source)).build(kit, overlays);
    }
    let copy_label = match source {
        Source::Host(_) => "Copy Domain",
        Source::Path { .. } => "Copy Address",
        _ => "Copy Name",
    };
    let copied = match source {
        Source::Path { host, path } => {
            format!("{}{path}", origin_of(&state.exchanges, source, host))
        }
        _ => name.to_string(),
    };
    menu = menu
        .item(pin_item(state, source))
        .item(copy_item(copy_label, move |_| Some(copied.clone())))
        .item(export_item(source));
    if let Source::Host(_) | Source::Path { .. } = source {
        menu = menu
            .item(new_mock_item(state, source))
            .item(new_breakpoint_item(state, source))
            .item(new_slowdown_item(state, source));
        // Without the `*` at its end, because a reroute replaces the start of an address.
        let start = address_of(&state.exchanges, source);
        let start = start.trim_end_matches(['/', '*']).to_string();
        menu = menu.item(new_reroute_item(start));
    }
    if let Source::App(app) = source
        && (state.exchanges.is_mac_app(app) || state.reads_app(app))
    {
        menu = menu.item(read_item(state, app));
    }
    menu = menu.separator();
    if let Source::App(_) | Source::Host(_) = source {
        menu = menu.item(hide_item(name, source.clone()));
    }
    if let Source::Host(host) = source
        && let Some(parent) = parent_domain(host)
    {
        menu = menu.item(hide_item(
            &format!("Everything Under {parent}"),
            Source::Host(parent.to_string()),
        ));
    }
    menu.item(clear_item(source)).build(kit, overlays)
}

fn new_mock_item(state: &Peekwire, source: &Source) -> MenuItem {
    let url = address_of(&state.exchanges, source);
    action_item("New Mock…", move |state, _| state.new_mock(url.clone())).icon(&icons::MOCK)
}

fn new_breakpoint_item(state: &Peekwire, source: &Source) -> MenuItem {
    let url = address_of(&state.exchanges, source);
    action_item("New Breakpoint…", move |state, _| {
        state.new_breakpoint(Method::GET, url.clone());
    })
    .icon(&icons::BREAKPOINT)
}

fn new_slowdown_item(state: &Peekwire, source: &Source) -> MenuItem {
    let url = address_of(&state.exchanges, source);
    action_item("New Slowdown…", move |state, _| {
        state.new_slowdown(url.clone());
    })
    .icon(&glyphs::CLOCK)
}

fn new_reroute_item(from: String) -> MenuItem {
    action_item("New Reroute…", move |state, _| {
        state.new_reroute(from.clone());
    })
    .icon(&glyphs::ARROW_RIGHT)
}

fn new_local_server_item() -> MenuItem {
    action_item("New Local Server…", |state, _| state.new_local_server()).icon(&icons::LAPTOP)
}

/// The address of everything on a domain or in a folder of its paths.
fn address_of(exchanges: &ExchangeTable, source: &Source) -> String {
    let origin = |host| origin_of(exchanges, source, host);
    match source {
        Source::Host(host) => format!("{}/*", origin(host)),
        Source::Path { host, path } => format!("{}{path}*", origin(host)),
        _ => String::new(),
    }
}

/// How the latest request of `source` reached `host`. A pinned one may have no requests yet.
fn origin_of(exchanges: &ExchangeTable, source: &Source, host: &str) -> String {
    let latest = exchanges.of_source(source).next_back();
    latest.map_or_else(|| format!("https://{host}"), Exchange::origin)
}

fn export_item(source: &Source) -> MenuItem {
    // Opening the file brings all of them back.
    let label = match source {
        Source::All => "Save Session…",
        _ => "Export as HAR…",
    };
    let source = source.clone();
    action_item(label, move |state, tx| {
        state.export(source.clone(), tx);
    })
    .icon(&icons::EXPORT)
}

fn clear_item(source: &Source) -> MenuItem {
    let source = source.clone();
    action_item("Clear These Requests", move |state, _| {
        state.clear_source(&source);
    })
    .icon(&icons::TRASH)
}

fn pin_item(state: &Peekwire, source: &Source) -> MenuItem {
    let label = if state.pins.contains(source) {
        "Unpin"
    } else {
        "Pin"
    };
    let source = source.clone();
    action_item(label, move |state, _| state.pins.toggle(source.clone())).icon(&icons::PIN)
}

fn show_item(name: &str, source: &Source) -> MenuItem {
    let source = source.clone();
    action_item(format!("Show {name}"), move |state, _| {
        state.update_filter(|filter| filter.show(&source));
    })
    .icon(&glyphs::EYE)
}

/// The domain that `host` is a subdomain of: `apple.com` for `gsp.ls.apple.com`.
fn parent_domain(host: &str) -> Option<&str> {
    // The last part of an address such as 127.0.0.1 is not a domain.
    if host.ends_with(|last: char| last.is_ascii_digit()) {
        return None;
    }
    let dots: Vec<_> = host.rmatch_indices('.').map(|(index, _)| index).collect();
    // Endings such as com.tr and co.uk belong to everyone, so they take one more part.
    let is_shared_ending = matches!(dots[..], [last, before, ..] if last - before <= 4);
    let dot = dots.get(if is_shared_ending { 2 } else { 1 })?;
    Some(&host[dot + 1..])
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use hudsucker::hyper::Uri;
    use rune::image::ImageCache;

    use super::*;
    use crate::{
        app,
        proxy::{Client, Event, Message},
    };

    #[test]
    fn keeps_the_scheme_and_the_port_of_a_domain() {
        let mut exchanges = ExchangeTable::default();
        exchanges.apply(Event::Request {
            id: 0,
            client: Client {
                app: "Shop".into(),
                device: "A-1".into(),
                is_emulator: false,
            },
            method: Method::GET,
            uri: Uri::from_static("http://localhost:3000/users/7?page=2"),
            message: Message {
                headers: Default::default(),
                body: None,
                is_arriving: false,
            },
        });
        let host = |name: &str| Source::Host(name.into());
        let folder = Source::Path {
            host: "localhost".into(),
            path: "/users".into(),
        };

        let address = |source| address_of(&exchanges, &source);
        assert_eq!(address(host("localhost")), "http://localhost:3000/*");
        assert_eq!(address(folder), "http://localhost:3000/users*");
        assert_eq!(address(host("example.com")), "https://example.com/*");
    }

    #[test]
    fn finds_the_parent_domain() {
        assert_eq!(parent_domain("gsp.ls.apple.com"), Some("apple.com"));
        assert_eq!(parent_domain("api.example.com"), Some("example.com"));
        assert_eq!(parent_domain("api.shop.com.tr"), Some("shop.com.tr"));
        assert_eq!(parent_domain("example.com"), None);
        assert_eq!(parent_domain("shop.com.tr"), None);
        assert_eq!(parent_domain("localhost"), None);
        assert_eq!(parent_domain("127.0.0.1"), None);
    }

    #[test]
    fn a_click_switches_to_a_scenario_and_a_right_click_opens_its_menu() {
        let state = Peekwire::new(
            String::new(),
            None,
            Default::default(),
            Default::default(),
            Default::default(),
            ImageCache::new(Arc::new(|| {})),
        );
        let mock = |name: &str, is_on| Mock {
            is_on,
            name: name.into(),
            group: "Shop".into(),
            ..Mock::new(Method::GET, "*")
        };
        state.update_mocks(|mocks| {
            *mocks = vec![mock("Guest", true), mock("Cart", false)];
            mock_groups::save_scenario(mocks, "Shop", "Signed out");
            mocks[0].is_on = false;
            mocks[1].is_on = true;
        });
        let mut window =
            rune::Runtime::new(state, app::view, (1280., 800.), rune::Env::new(true, 2.));
        let run = |window: &mut rune::Runtime<Peekwire>| {
            for _ in 0..30 {
                window.frame(1. / 60.);
            }
        };
        run(&mut window);
        let place = |window: &rune::Runtime<Peekwire>, key: &str| {
            let elements = window.elements();
            let found = elements.iter().find(|it| it.key.as_deref() == Some(key));
            let [x, y, _, height] = found.unwrap().rect;
            (x + 60., y + height / 2.)
        };
        let switches = |window: &rune::Runtime<Peekwire>| -> Vec<_> {
            let mocks = window.state.mocks.list();
            mocks.iter().map(|it| it.is_on).collect()
        };

        let (x, y) = place(&window, "scenario-Shop-Signed out");
        window.pointer_down(x, y);
        window.pointer_up(x, y);
        run(&mut window);
        assert_eq!(switches(&window), [true, false]);

        window.secondary_down(x, y);
        window.secondary_up(x, y);
        run(&mut window);
        let menu = window.state.menu.as_ref().map(|it| &it.0);
        assert!(matches!(menu, Some(MenuTarget::Scenario { name, .. }) if name == "Signed out"));
    }
}
