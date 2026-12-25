//! Peekwire's own menus in the Mac's menu bar.

use rune::{App, AppHandle, MenuItem, MenuLocation, Shortcut, Tx};

use crate::app::Peekwire;

use super::{
    command::{APP_MENU, HELP_MENU},
    request_action::RequestAction,
};

/// Fills the menus, and again whenever something in them changes.
pub fn with_menu_bar(app: App<Peekwire>) -> App<Peekwire> {
    let handle = app.handle();
    let mut shown = Vec::new();
    app.on_frame_drawn(move |runtime| {
        let items = menu_items(&runtime.state, &handle);
        let look: Vec<_> = items
            .iter()
            .map(|it| {
                (
                    it.title().to_string(),
                    it.is_enabled(),
                    it.is_checked(),
                    it.key_equivalent_shortcut().is_some(),
                )
            })
            .collect();
        // Rune turns them down until the app runs, and then the next frame tries again.
        if shown != look && handle.set_menu(items).is_ok() {
            shown = look;
        }
    })
}

/// The items of all the menus.
pub fn menu_items(state: &Peekwire, app: &AppHandle<Peekwire>) -> Vec<MenuItem<Peekwire>> {
    let is_free = !state.has_dialog();
    // A dialog has the window for itself. macOS would keep the keys of disabled items from it, and
    // ⌘S saves there too.
    let with_key = |item, key| if is_free { with_key(item, key) } else { item };
    let quick_open = item("View", "Quick Open…", Peekwire::toggle_quick_open, app);
    let find = item("View", "Find", Peekwire::focus_search, app);
    let mut items = vec![with_key(quick_open, 'p'), with_key(find, 'f')];
    for (menu, commands) in state.commands() {
        start_group(&mut items, menu);
        for command in commands {
            let item = item(menu, command.title, command.run, app).checked(command.is_on);
            items.push(match command.key {
                Some(key) => with_key(item, key),
                None => item,
            });
        }
    }
    let selected = state.selected().map(|it| it.1);
    for action in RequestAction::ALL {
        if matches!(action, RequestAction::CopyUrl | RequestAction::Mock) {
            start_group(&mut items, "Request");
        }
        let run = move |state: &mut Peekwire, tx: &mut Tx| action.run(state, tx);
        let item = item("Request", action.label(selected), run, app).id(action.key());
        items.push(item.enabled(action.is_available(state)));
    }
    if !is_free {
        items = items.into_iter().map(|it| it.enabled(false)).collect();
    }
    items
}

fn item(
    menu: &str,
    title: impl Into<String>,
    run: impl Fn(&mut Peekwire, &mut Tx) + Send + Sync + 'static,
    app: &AppHandle<Peekwire>,
) -> MenuItem<Peekwire> {
    let app = app.clone();
    // What is in there opens in the window of the settings or in the browser.
    let needs_main_window = ![APP_MENU, HELP_MENU].contains(&menu);
    let action = move |state: &mut Peekwire, tx: &mut Tx| {
        // The menu bar stays when the window is closed.
        if needs_main_window {
            app.open();
        }
        run(state, tx);
    };
    let item = MenuItem::with_action(title, action);
    // Where an item goes that names no menu.
    if menu == APP_MENU {
        item
    } else {
        item.menu(menu)
    }
}

/// `key` together with ⌘ picks the item unless [`crate::app::on_key`] or a text field takes it.
fn with_key(item: MenuItem<Peekwire>, key: char) -> MenuItem<Peekwire> {
    match format!("cmd+{key}").parse::<Shortcut>() {
        Ok(shortcut) => item.key_equivalent(shortcut).keys_first(),
        Err(_) => item,
    }
}

/// Separates what follows from the items that `menu` has so far.
fn start_group(items: &mut Vec<MenuItem<Peekwire>>, menu: &str) {
    let location = MenuLocation::Named(menu.to_string());
    if items.iter().any(|it| *it.location() == location) {
        items.push(MenuItem::separator().menu(menu));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rune::{AppSpec, image::ImageCache};

    use crate::app;

    use super::*;

    fn peekwire() -> Peekwire {
        Peekwire::new(
            String::new(),
            None,
            Default::default(),
            Default::default(),
            Default::default(),
            ImageCache::new(Arc::new(|| {})),
        )
    }

    fn items(state: &Peekwire) -> Vec<MenuItem<Peekwire>> {
        let spec = AppSpec::without_init("Peekwire", (800., 600.), app::view);
        menu_items(state, &App::new(spec).handle())
    }

    #[test]
    fn leaves_the_keys_to_an_open_dialog() {
        let mut state = peekwire();
        let find = |state: &Peekwire, title: &str| {
            let item = items(state).into_iter().find(|it| it.title() == title);
            let item = item.unwrap();
            (item.is_enabled(), item.key_equivalent_shortcut().is_some())
        };

        assert_eq!(find(&state, "Save Session…"), (true, true));
        assert_eq!(find(&state, "New Mock…"), (true, false));
        // Nothing is selected.
        assert_eq!(find(&state, "Mock Response…"), (false, false));

        state.quick_open.is_open = true;
        assert_eq!(find(&state, "Save Session…"), (false, false));
        assert_eq!(find(&state, "New Mock…"), (false, false));
    }

    #[test]
    fn has_the_settings_in_the_menu_with_its_name() {
        let items = items(&peekwire());
        let settings = items.iter().find(|it| it.title() == "Settings…").unwrap();

        assert_eq!(*settings.location(), MenuLocation::App);
        assert!(settings.key_equivalent_shortcut().is_some());
    }

    /// Rune refuses items that it cannot tell apart.
    #[test]
    fn gives_every_item_its_own_id() {
        let items = items(&peekwire());
        let mut ids: Vec<_> = items.iter().filter(|it| !it.is_separator()).collect();
        let count = ids.len();
        ids.sort_by_key(|it| it.item_id());
        ids.dedup_by_key(|it| it.item_id());

        assert_eq!(ids.len(), count);
    }

    #[test]
    fn separates_the_groups_of_a_menu() {
        let state = peekwire();
        let file = MenuLocation::Named("File".to_string());
        let items = items(&state);
        let titles: Vec<_> = items
            .iter()
            .filter(|it| *it.location() == file)
            .map(MenuItem::title)
            .collect();

        let expected = [
            "New Mock…",
            "New Breakpoint…",
            "New Slowdown…",
            "New Reroute…",
            "New Local Server…",
            "",
            "Open Session…",
            "Save Session…",
        ];
        assert_eq!(titles, expected);
    }
}
