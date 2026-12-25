//! The bar above the list that narrows it to some of the requests.

use rune::{El, col, el, icon, row, text};
use rune_kit::{
    Button, ButtonVariant, Kit, Menu, MenuEntry, MenuItem, Placement, SegmentedControl,
    SegmentedLook, glyphs,
};

use crate::{
    app::{Peekwire, separator},
    exchanges::table::Filter,
};

use super::{
    detail::tab_look,
    requests::{filter_values, value_item},
};

/// A filter that is on or off, with how to tell and how to switch it.
type Switch = (&'static str, fn(&Filter) -> bool, fn(&mut Filter));

const SWITCHES: [Switch; 3] = [
    (
        "Errors",
        |filter| filter.only_errors,
        |filter| filter.only_errors = !filter.only_errors,
    ),
    (
        "Slow > 1 s",
        |filter| filter.only_slow,
        |filter| filter.only_slow = !filter.only_slow,
    ),
    (
        "Mocked",
        |filter| filter.only_mocked,
        |filter| filter.only_mocked = !filter.only_mocked,
    ),
];
/// The columns whose values have a menu of their own, and what it is called.
const COLUMNS: [(&str, &str); 2] = [("method", "Method"), ("status", "Status")];

/// Puts the bar on top of `list`, or of what takes the list's place while nothing matches.
pub fn with_filter_bar(state: &Peekwire, list: El, kit: &Kit, overlays: &mut Vec<El>) -> El {
    let searches = !state.exchanges.filter().search.is_empty();
    col()
        .w_full()
        .h_full()
        .child(
            row()
                .w_full()
                .items_center()
                // On a second line in a narrow window.
                .flex_wrap()
                .gap(4.)
                .px(8.)
                .py(6.)
                .children(searches.then(|| search_scope(state, kit)))
                .children(searches.then(|| el().w(1.).h(14.).mx(4.).fill(kit.c.border_base)))
                .child(add_menu(state, kit, overlays))
                .children(chosen_filters(state.exchanges.filter(), kit))
                .child(el().grow(1.))
                .children(result(state, kit)),
        )
        .child(separator(kit))
        .child(list.w_full().grow(1.).min_h(0.))
}

/// Where the search above the list looks.
fn search_scope(state: &Peekwire, kit: &Kit) -> El {
    let scopes = ["URL", "Everything"];
    let selected = usize::from(state.exchanges.filter().searches_contents);
    let look = SegmentedLook {
        indicator_fill: kit.c.pressed,
        ..tab_look(kit)
    };
    SegmentedControl::new(&scopes, Some(selected))
        .key("search-scope")
        .label("Search in")
        .fit()
        .scrolls(false)
        .look(look)
        .on_pick(|state: &mut Peekwire, index, _| {
            state.update_filter(|filter| filter.searches_contents = index == 1);
        })
        .build(kit)
}

/// A button for each filter that is on, which turns it off.
fn chosen_filters(filter: &Filter, kit: &Kit) -> Vec<El> {
    let values = |column: &'static str| {
        let values = filter_values(column).iter();
        let values = values.filter(move |value| filter.has_value(column, value));
        values.map(move |value| {
            let remove = move |filter: &mut Filter| filter.toggle_value(column, value);
            chosen_filter(value, remove, kit)
        })
    };
    let switches = SWITCHES.iter().filter(|(_, is_on, _)| is_on(filter));
    values("type")
        .chain(switches.map(|(label, _, switch)| chosen_filter(label, *switch, kit)))
        .chain(COLUMNS.into_iter().flat_map(|(column, _)| values(column)))
        .collect()
}

fn chosen_filter(label: &str, remove: impl Fn(&mut Filter) + Copy + 'static, kit: &Kit) -> El {
    let (fill, ink) = (kit.c.pressed, kit.c.text_base);
    Button::new(label)
        .variant(ButtonVariant::GhostMuted)
        .skin_with(move |skin| skin.fill(fill).ink(ink))
        .trailing(icon(&glyphs::CLOSE, 12.).color(kit.c.icon_muted))
        .help("Remove this filter")
        .on_press(move |state: &mut Peekwire| state.update_filter(remove))
        .build(kit)
        .key(format!("filter-{label}"))
}

/// How many requests the filters leave, and a button that turns all of them off.
fn result(state: &Peekwire, kit: &Kit) -> Option<El> {
    let exchanges = &state.exchanges;
    exchanges.filter().is_narrowed().then(|| {
        let count = format!("{} of {}", exchanges.shown_len(), exchanges.len());
        row()
            .items_center()
            .gap(4.)
            .child(text(count).font(kit.ty.text_small).color(kit.c.text_muted))
            .child(
                Button::new("Reset")
                    .variant(ButtonVariant::GhostMuted)
                    .help("Turn off the filters in this bar")
                    .on_press(|state: &mut Peekwire| state.update_filter(Filter::widen))
                    .build(kit)
                    .key("reset-filters"),
            )
            // Without it, Rune takes this for the filter that was here before one was removed, and
            // slides it over from there.
            .key("filter-result")
    })
}

/// A button with a menu of all filters. It stays open, so that several can be chosen.
fn add_menu(state: &Peekwire, kit: &Kit, overlays: &mut Vec<El>) -> El {
    let button = Button::new("Filter")
        .variant(ButtonVariant::GhostMuted)
        .icon(&glyphs::PLUS)
        .help("Show only some of the requests")
        .on_press(|state: &mut Peekwire| state.adds_filter = !state.adds_filter)
        .build(kit)
        .key("add-filter");
    let filter = state.exchanges.filter();
    let mut menu = Menu::new("add-filter-menu")
        .trigger(button)
        .placement(Placement::BottomStart)
        .open(state.adds_filter)
        .on_close(|state: &mut Peekwire| state.adds_filter = false);
    for value in filter_values("type") {
        menu = menu.item(value_item(filter, "type", value));
    }
    menu = menu.separator();
    for (label, is_on, switch) in SWITCHES {
        menu = menu.item(
            MenuItem::new(label)
                .checked(is_on(filter))
                .close_on_select(false)
                .on_select(move |state: &mut Peekwire| state.update_filter(switch)),
        );
    }
    menu = menu.separator();
    for (column, title) in COLUMNS {
        let values = filter_values(column).iter();
        let values = values.map(|value| MenuEntry::item(value_item(filter, column, value)));
        menu = menu.item(
            MenuItem::new(title)
                .submenu(values.collect(), state.filter_column == Some(column))
                .on_submenu(move |state: &mut Peekwire, opens| {
                    if opens {
                        state.filter_column = Some(column);
                    } else if state.filter_column == Some(column) {
                        state.filter_column = None;
                    }
                }),
        );
    }
    menu.build(kit, overlays)
}
