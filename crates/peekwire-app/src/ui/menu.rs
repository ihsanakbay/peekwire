//! What the context menus of the table, its headers and the sidebar have in common.

use rune::{El, PointerPress, Tx};
use rune_kit::{Menu, MenuItem, context_menu, glyphs};

use crate::{app::Peekwire, exchanges::table::Source};

/// The menu that a right click on `target` opens. It is open while there is a `press`.
pub fn target_menu(key: &str, target: El, press: Option<PointerPress>) -> Menu {
    context_menu(key, target, press).on_close(|state: &mut Peekwire| state.menu = None)
}

/// An item that closes the menu, which Rune leaves to the app, and then runs `action`.
pub fn action_item(
    label: impl Into<String>,
    action: impl Fn(&mut Peekwire, &mut Tx) + 'static,
) -> MenuItem {
    MenuItem::new(label).on_select_tx(move |state: &mut Peekwire, tx: &mut Tx| {
        state.menu = None;
        state.shows_actions = false;
        action(state, tx);
    })
}

/// `text` is only made when the item is picked, because a response can be large.
pub fn copy_item(label: &str, text: impl Fn(&Peekwire) -> Option<String> + 'static) -> MenuItem {
    action_item(label, move |state, tx| {
        if let Some(text) = text(state) {
            tx.copy(text);
        }
    })
    .icon(&glyphs::COPY)
}

/// Switches whether the https requests of an app on this Mac are read.
pub fn read_item(state: &Peekwire, app: &str) -> MenuItem {
    let name = app.to_string();
    action_item(format!("Read HTTPS from {app}"), move |state, _| {
        state.toggle_reading(&name);
    })
    .icon(&glyphs::EYE)
    .checked(state.reads_app(app))
}

pub fn hide_item(what: &str, source: Source) -> MenuItem {
    action_item(format!("Hide {what}"), move |state, _| {
        state.hide(source.clone());
    })
    .icon(&glyphs::EYE_OFF)
}
