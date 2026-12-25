use rune::{Color, Cycle, El, Key, KeyEvent, SystemMaterial, TextEdit, Tx, el, icon, row, text};
use rune_kit::{Button, ControlSize, IconButton, Kit, Menu, Placement, TextInput, glyphs};

use crate::app::{Peekwire, ROUND, SimulatorStatus, accented};

use super::{
    dialogs::mock_editor::quick_mock_item, icons, menu::action_item, request_action::RequestAction,
};

/// The toolbar doubles as the window's title bar, so the window needs its height too.
pub const TOOLBAR_HEIGHT: f32 = 44.;
/// The narrowest window that the toolbar fits in, with everything it can do without in its menu.
pub const MIN_TOOLBAR_WIDTH: f32 = 780.;
/// With less room than this Clear and Mac move into the menu.
const ALL_BUTTONS_ROOM: f32 = 960.;
pub const SEARCH_KEY: &str = "search";

/// Fades the status dot out and back in while requests are recorded. It can run all day, so it
/// draws fewer frames than the display could show.
const RECORDING_PULSE: Cycle = Cycle {
    period: 2.,
    phase: 0.,
    stops: &[(0., 1.), (0.5, 0.25), (1., 1.)],
    still: 1.,
    fps: 15.,
};

/// `window_buttons` is the width the close, minimize and zoom buttons take on the left.
pub fn toolbar(
    state: &Peekwire,
    window_width: f32,
    window_buttons: f32,
    kit: &Kit,
    overlays: &mut Vec<El>,
) -> El {
    let bare = &without_button_surface(kit);
    let room = window_width - window_buttons;
    let fits_all_buttons = room >= ALL_BUTTONS_ROOM;
    row()
        .w_full()
        .h(TOOLBAR_HEIGHT)
        .items_center()
        .gap(8.)
        .pl(window_buttons + 12.)
        .pr(12.)
        .window_drag()
        .child(glass(
            [sidebar_button(state.shows_sidebar, bare).key("toggle-sidebar")],
            kit,
        ))
        .child(glass(
            [recording_button(state, bare).key("record")]
                .into_iter()
                .chain(fits_all_buttons.then(|| el().w(1.).h(14.).fill(kit.c.border_base)))
                .chain(fits_all_buttons.then(|| clear_button(bare).key("clear"))),
            kit,
        ))
        .child(glass(
            [actions_menu(state, !fits_all_buttons, bare, overlays)],
            kit,
        ))
        .child(status(state, kit).grow(1.).min_w(150.).px(8.))
        .child(search_field(&state.search, kit))
        .children(state.changes.is_some().then(|| {
            let mac = fits_all_buttons.then(|| mac_button(state.records_mac, bare).key("mac"));
            let simulator = simulator_button(&state.simulator, bare).key("simulator");
            glass(mac.into_iter().chain([simulator]), kit)
        }))
        .child(glass([settings_button(bare).key("toolbar-settings")], kit))
}

/// Buttons that belong together on one piece of Liquid Glass, with the edge of the search field.
fn glass(buttons: impl IntoIterator<Item = El>, kit: &Kit) -> El {
    let group = row().items_center().gap(2.).px(2.).py(2.).children(buttons);
    kit.elevate(on_glass(group, kit), kit.elevation.input())
}

/// The fill is for where there is no glass.
fn on_glass(content: El, kit: &Kit) -> El {
    capsule(content, kit).system_material(SystemMaterial::Glass)
}

pub fn capsule(content: El, kit: &Kit) -> El {
    content.radius(ROUND).fill(kit.c.bg_button_neutral)
}

/// `kit` for the buttons on the glass, which is their surface.
fn without_button_surface(kit: &Kit) -> Kit {
    let mut kit = kit.clone();
    kit.c.bg_button_neutral = Color::TRANSPARENT;
    kit.elevation.button_neutral.clear();
    kit
}

/// A button with a menu of what can be done with the selected request, and of the buttons that do
/// not fit in the toolbar.
fn actions_menu(state: &Peekwire, has_all_buttons: bool, kit: &Kit, overlays: &mut Vec<El>) -> El {
    // The button speaks for the ones in its menu when one of them copied something.
    let has_copied = RequestAction::ALL
        .iter()
        .any(|it| state.has_copied(it.key()));
    let (glyph, color) = if has_copied {
        (&glyphs::CHECK, kit.c.success.fg)
    } else if has_all_buttons {
        (&glyphs::CHEVRONS_RIGHT, kit.c.icon_muted)
    } else {
        (&glyphs::CHEVRON_DOWN, kit.c.icon_muted)
    };
    let help = "Actions for the selected request";
    let toggle = |state: &mut Peekwire| state.shows_actions = !state.shows_actions;
    let button = if has_all_buttons {
        IconButton::new(glyph)
            .control_size(ControlSize::Regular)
            .skin_with(move |skin| skin.icon(color))
            .label("Actions")
            .help(help)
            .expanded(state.shows_actions)
            .on_press(toggle)
            .build(kit)
    } else {
        Button::new("Actions")
            .control_size(ControlSize::Regular)
            .trailing(icon(glyph, 12.).color(color))
            .help(help)
            .expanded(state.shows_actions)
            .on_press(toggle)
            .build(kit)
    };
    let mut menu = Menu::new("actions-menu")
        .trigger(button.key("actions"))
        .placement(Placement::BottomStart)
        .open(state.shows_actions)
        .on_close(|state: &mut Peekwire| state.shows_actions = false);
    if has_all_buttons {
        menu = menu.item(
            action_item("Clear", |state, _| state.clear())
                .icon(&icons::TRASH)
                .shortcut("⌘K"),
        );
        if state.changes.is_some() {
            menu = menu.item(
                action_item("Record This Mac", |state, _| state.toggle_mac())
                    .icon(&icons::LAPTOP)
                    .checked(state.records_mac),
            );
        }
        menu = menu.separator();
    }
    for action in RequestAction::ALL {
        if action == RequestAction::Mock {
            menu = menu.separator();
        }
        menu = menu.item(action.menu_item(state));
        if action == RequestAction::Mock {
            menu = menu.item(quick_mock_item(state).disabled(!action.is_available(state)));
        }
    }
    menu.build(kit, overlays)
}

fn clear_button(kit: &Kit) -> El {
    Button::new("Clear")
        .control_size(ControlSize::Regular)
        .icon(&icons::TRASH)
        .help("Remove all requests from the list")
        .shortcut("⌘K")
        .on_press(Peekwire::clear)
        .build(kit)
}

fn sidebar_button(is_shown: bool, kit: &Kit) -> El {
    let label = if is_shown {
        "Hide sidebar"
    } else {
        "Show sidebar"
    };
    IconButton::new(&icons::SIDEBAR)
        .control_size(ControlSize::Regular)
        .label(label)
        .help(label)
        .on_press(Peekwire::toggle_sidebar)
        .build(kit)
}

fn settings_button(kit: &Kit) -> El {
    IconButton::new(&icons::SETTINGS)
        .control_size(ControlSize::Regular)
        .label("Settings")
        .help("Settings")
        .shortcut("⌘,")
        .on_press(Peekwire::open_settings)
        .build(kit)
}

fn recording_button(state: &Peekwire, kit: &Kit) -> El {
    let (label, icon, color) = if state.is_recording {
        ("Stop", &icons::STOP, kit.c.danger.fg)
    } else {
        ("Start", &icons::START, kit.c.success.fg)
    };
    let shortcut = state.settings.shortcut.as_ref();
    let help = match shortcut.filter(|_| state.registered_shortcut.is_some()) {
        Some(it) => format!("{label} recording, {} from any app", it.keycaps().concat()),
        None => format!("{label} recording"),
    };
    Button::new(label)
        .control_size(ControlSize::Regular)
        .icon(icon)
        .skin_with(move |skin| skin.icon(color))
        .help(help)
        .shortcut("⌘R")
        .on_press(Peekwire::toggle_recording)
        .build(kit)
}

/// Records the apps on this Mac while it is on, and is tinted then.
fn mac_button(is_on: bool, kit: &Kit) -> El {
    let tint = kit.c.success;
    Button::new("Mac")
        .control_size(ControlSize::Regular)
        .icon(&icons::LAPTOP)
        .skin_with(move |skin| {
            if is_on {
                skin.fill(tint.bg).ink(tint.fg).icon(tint.fg)
            } else {
                skin
            }
        })
        .pressed(is_on)
        .help("Record requests from apps on this Mac")
        .on_press(Peekwire::toggle_mac)
        .build(kit)
}

/// A colored dot and what Peekwire is doing.
fn status(state: &Peekwire, kit: &Kit) -> El {
    let paused = state.exchanges.paused_len();
    let mut recorded: Vec<_> = match &state.simulator {
        SimulatorStatus::Connected { devices } => devices.iter().map(|it| &*it.name).collect(),
        _ => Vec::new(),
    };
    recorded.extend(state.records_mac.then_some("This Mac"));
    let (label, color) = match &state.simulator {
        _ if paused == 1 => ("1 request paused".to_string(), kit.c.warning.fg),
        _ if paused > 1 => (format!("{paused} requests paused"), kit.c.warning.fg),
        _ if let Some(error) = &state.error => (error.clone(), kit.c.danger.fg),
        _ if let Some(error) = &state.claude_error => (error.clone(), kit.c.danger.fg),
        SimulatorStatus::Failed(error) => (error.clone(), kit.c.danger.fg),
        _ if !state.is_recording => ("Recording stopped".to_string(), kit.c.warning.fg),
        _ if !recorded.is_empty() => {
            let label = format!("Recording {}", recorded.join(", "));
            (label, kit.c.success.fg)
        }
        SimulatorStatus::Waiting => ("Waiting for a simulator".to_string(), kit.c.warning.fg),
        _ => (state.status.clone(), kit.c.text_faint),
    };
    let mut dot = el().w(7.).h(7.).radius(3.5).fill(color).a11y_hidden();
    if state.is_recording && !recorded.is_empty() {
        dot = dot.cycle(RECORDING_PULSE);
    }
    row().items_center().gap(8.).child(dot).child(
        text(label)
            .font(kit.ty.text_small)
            .color(kit.c.text_muted)
            .truncate(),
    )
}

fn search_field(edit: &TextEdit, kit: &Kit) -> El {
    let input = search_input(
        edit,
        "Search the list",
        "Search  ⌘F",
        |state| &mut state.search,
        |state, _| apply_search(state),
        |_, _, _| false,
    );
    on_glass(input.width(Some(220.)).build(kit), kit)
        // Gives way in a narrow window, so that the buttons beside it stay in sight.
        .shrink()
        .min_w(140.)
        .key(SEARCH_KEY)
}

/// A search field that Escape empties. The other keys go to `on_key` first.
pub fn search_input(
    edit: &TextEdit,
    label: &str,
    placeholder: &str,
    query: fn(&mut Peekwire) -> &mut TextEdit,
    on_change: fn(&mut Peekwire, &mut Tx),
    on_key: fn(&mut Peekwire, &KeyEvent, &mut Tx) -> bool,
) -> TextInput {
    let input = TextInput::new(edit)
        .label(label)
        .placeholder(placeholder)
        .leading_icon(&glyphs::SEARCH)
        .on_edit(query)
        .on_change(on_change)
        .on_key(move |state: &mut Peekwire, event, tx| {
            let clears = event.key == Key::Escape && !query(state).text.is_empty();
            if clears {
                query(state).clear();
                on_change(state, tx);
            }
            clears || on_key(state, event, tx)
        });
    if edit.text.is_empty() {
        input
    } else {
        input.clear_button()
    }
}

fn apply_search(state: &mut Peekwire) {
    let search = state.search.text.trim().to_string();
    state.update_filter(|filter| filter.search = search);
}

/// Connects or disconnects the simulators, whichever is possible now.
pub fn simulator_button(status: &SimulatorStatus, kit: &Kit) -> El {
    let (label, connect, help) = match status {
        SimulatorStatus::Switching => {
            return Button::new("Please wait…")
                .control_size(ControlSize::Regular)
                .icon(&icons::PHONE)
                .disabled(true)
                .build(kit);
        }
        SimulatorStatus::Connected { .. } | SimulatorStatus::Waiting => {
            ("Disconnect", false, "Stop using Peekwire's proxy")
        }
        SimulatorStatus::Disconnected | SimulatorStatus::Failed(_) => (
            "Connect Simulator",
            true,
            "Record requests from simulators and emulators",
        ),
    };
    let mut button = Button::new(label)
        .control_size(ControlSize::Regular)
        .icon(&icons::PHONE)
        .help(help);
    if connect {
        button = accented(button, kit);
    }
    button
        .on_press(move |state: &mut Peekwire| state.switch_simulator(connect))
        .build(kit)
}
