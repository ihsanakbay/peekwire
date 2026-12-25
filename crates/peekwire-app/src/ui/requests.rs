//! The list of requests, its context menu, and what takes its place while it is empty.

use std::{borrow::Cow, time::Duration};

use hudsucker::hyper::{Method, StatusCode};
use rune::{Align, Beat, Color, Easing, El, Sequence, col, el, icon, row, text};
use rune_kit::{Button, Cell, Kit, MenuItem, Palette, SortDir, Table, TableColumn};

use crate::{
    app::{MenuTarget, Peekwire, SimulatorStatus},
    exchanges::{
        body_text::format_size,
        table::{Exchange, Filter, Outcome},
    },
    proxy::THIS_MAC,
    time::{date_or_time, format_elapsed, format_waiting},
};

use super::{
    dialogs::mock_editor::quick_mock_item,
    find::reveal_match,
    icons,
    menu::{action_item, read_item, target_menu},
    request_action::RequestAction,
    toolbar::simulator_button,
};

pub const METHODS: &[&str] = &["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];

/// How a new request's row lights up and fades back.
const ARRIVAL: &[Beat] = &[
    Beat::new(0.).opacity(1.),
    Beat::new(0.9).opacity(0.).easing(Easing::EASE_OUT),
];
/// Rows of older requests stay calm when scrolling or a filter brings them into view.
const ARRIVAL_AGE: Duration = Duration::from_secs(1);

pub fn request_list(state: &Peekwire, kit: &Kit, overlays: &mut Vec<El>) -> El {
    let colors = kit.c;
    let table = Table::new(
        |state: &Peekwire| &state.table,
        |state: &mut Peekwire| &mut state.table,
        |state: &Peekwire| state.exchanges.shown_len(),
        |state: &Peekwire, row| Cow::Owned(state.exchanges.row_id(row)),
    )
    .name("Requests")
    .zebra(true)
    .cell(move |state: &Peekwire, row, column| {
        let exchange = state.exchanges.shown(row);
        if column == "device" {
            return Cell::text(state.device_name(&exchange.device)).muted();
        }
        cell(exchange, column, &colors)
    })
    .row(move |state: &Peekwire, row, element| {
        let id = state.exchanges.row_id(row);
        let is_new = state
            .exchanges
            .shown(row)
            .started
            .elapsed()
            .is_ok_and(|age| age < ARRIVAL_AGE);
        let element = element.children(is_new.then(|| arrival_glow(colors.success.fg)));
        element.on_secondary_press(move |state: &mut Peekwire, press, _| {
            state.table.select(id.clone());
            state.refresh_detail();
            state.menu = Some((MenuTarget::Request, press));
        })
    })
    .on_select(|state: &mut Peekwire, _, tx| {
        state.refresh_detail();
        reveal_match(state, tx);
    })
    .on_sort(|state: &mut Peekwire, column, direction, _| {
        state
            .exchanges
            .sort(column, direction == SortDir::Descending);
    })
    // The table moves the column by itself, but only when this is set.
    .on_reorder(|_: &mut Peekwire, _, _, _| {})
    .on_header_secondary_press(|state: &mut Peekwire, column, press, _| {
        state.menu = Some((MenuTarget::Column(column.to_string()), press));
    })
    .header_cell(|state: &Peekwire, column, kit| {
        let is_narrowed = state.exchanges.filter().narrows(column);
        is_narrowed.then(|| narrowed_title(column, kit))
    })
    // Keeps every column in reach when the pane is too narrow for them.
    .scroll_wide(true)
    // New requests are at the end only in the order they arrive in.
    .stick_bottom(state.table.sort() == Some(("started", SortDir::Ascending)))
    .scroll_bar(true);

    let table = columns(state.exchanges.has_several_devices())
        .into_iter()
        .fold(table, |table, column| table.column(column.sortable()))
        .build(state, kit);
    with_request_menu(state, table, kit, overlays)
}

fn arrival_glow(color: Color) -> El {
    el().key("arrival")
        .pin(Some(0.), Some(0.), Some(0.), Some(0.))
        .fill(color.alpha(0.25))
        .sequence(Sequence::new(ARRIVAL))
        .a11y_hidden()
}

/// The header of a column whose menu leaves out some of the requests.
fn narrowed_title(id: &str, kit: &Kit) -> El {
    let column = columns(false).into_iter().find(|it| it.id() == id);
    let title = column.map_or_else(String::new, |it| format!("{} •", it.title()));
    text(title).font(kit.ty.text_small).color(kit.c.info.fg)
}

/// The simulator only has a column when requests come from several.
pub fn columns(has_several_devices: bool) -> Vec<TableColumn> {
    let device = TableColumn::new("device", "Device").width(110.);
    let mut columns = vec![
        TableColumn::new("started", "Time").width(108.),
        TableColumn::new("method", "Method").width(92.),
        TableColumn::new("status", "Status").width(102.),
        TableColumn::new("host", "Host").flex(0.7).min(110.),
        TableColumn::new("path", "Path").flex(1.).min(110.),
        TableColumn::new("duration", "Duration")
            .width(100.)
            .align(Align::End),
        TableColumn::new("size", "Size")
            .width(76.)
            .align(Align::End),
    ];
    if has_several_devices {
        columns.insert(3, device);
    }
    columns
}

fn cell(exchange: &Exchange, column: &str, colors: &Palette) -> Cell {
    if column == "status" && exchange.is_mocked {
        return mocked_status(&exchange.outcome, colors);
    }
    let cell = Cell::text(cell_text(exchange, column));
    match column {
        "method" => cell.color(method_color(&exchange.method, colors)),
        "status" => cell.color(status_color(&exchange.outcome, colors)),
        "path" => cell,
        _ => cell.muted(),
    }
}

/// The status with a sign that a mock sent it.
fn mocked_status(outcome: &Outcome, colors: &Palette) -> Cell {
    let status = status_text(outcome);
    let label = format!("{status}, mocked");
    Cell::el(
        row()
            .items_center()
            .gap(4.)
            .child(text(status).color(status_color(outcome, colors)))
            .child(icon(&icons::MOCK, 12.).color(colors.icon_muted)),
    )
    .label(label)
}

fn cell_text(exchange: &Exchange, column: &str) -> String {
    match (column, &exchange.outcome) {
        ("started", _) => date_or_time(exchange.started),
        ("method", _) => exchange.method.to_string(),
        ("host", _) => exchange.host().to_string(),
        ("path", Outcome::Encrypted | Outcome::Rejected) => String::new(),
        ("path", _) => exchange.path().to_string(),
        ("status", outcome) => status_text(outcome),
        ("duration", Outcome::Paused { since, .. }) => format_waiting(since.elapsed()),
        ("duration", _) => exchange.elapsed().map(format_elapsed).unwrap_or_default(),
        ("size", _) => exchange.size().map(format_size).unwrap_or_default(),
        _ => String::new(),
    }
}

pub fn status_text(outcome: &Outcome) -> String {
    match outcome {
        Outcome::Pending => "Active".to_string(),
        Outcome::Paused { .. } => "Paused".to_string(),
        Outcome::Response { status, .. } => status.as_u16().to_string(),
        Outcome::Failed(_) => "Failed".to_string(),
        Outcome::Encrypted => "Encrypted".to_string(),
        Outcome::Rejected => "Rejected".to_string(),
    }
}

pub fn status_color(outcome: &Outcome, colors: &Palette) -> Color {
    match outcome {
        Outcome::Pending | Outcome::Encrypted => colors.text_faint,
        Outcome::Paused { .. } => colors.warning.fg,
        Outcome::Response { status, .. } if status.is_server_error() => colors.danger.fg,
        Outcome::Response { status, .. } if status.is_client_error() => colors.warning.fg,
        Outcome::Response { status, .. } if *status >= StatusCode::MULTIPLE_CHOICES => {
            colors.info.fg
        }
        Outcome::Response { .. } => colors.success.fg,
        Outcome::Failed(_) | Outcome::Rejected => colors.danger.fg,
    }
}

pub fn method_color(method: &Method, colors: &Palette) -> Color {
    match *method {
        Method::GET => colors.info.fg,
        Method::POST => colors.success.fg,
        Method::PUT | Method::PATCH => colors.warning.fg,
        Method::DELETE => colors.danger.fg,
        _ => colors.text_muted,
    }
}

/// Adds the menu of the column headers: which values the column shows and which columns there are.
/// `list` can also be what takes the table's place while nothing matches.
pub fn with_column_menu(state: &Peekwire, list: El, kit: &Kit, overlays: &mut Vec<El>) -> El {
    let (column, press) = match &state.menu {
        Some((MenuTarget::Column(column), press)) => (column.as_str(), Some(*press)),
        _ => ("", None),
    };
    let filter = state.exchanges.filter();
    let mut menu = target_menu("column-menu", list, press);
    let values = filter_values(column);
    if !values.is_empty() {
        menu = menu.group_label("Show Only");
        for value in values {
            menu = menu.item(value_item(filter, column, value));
        }
        if filter.narrows(column) {
            let id = column.to_string();
            menu = menu.item(action_item("Show All", move |state, _| {
                state.update_filter(|filter| filter.clear_values(&id));
            }));
        }
        menu = menu.separator();
    }
    menu = menu.group_label("Columns");
    // The path always stays, so that there is a header to bring the others back from.
    let shown = columns(state.exchanges.has_several_devices());
    for column in shown.into_iter().filter(|it| it.id() != "path") {
        let is_shown = !state.table.is_column_hidden(column.id());
        menu = menu.item(
            MenuItem::new(column.title())
                .checked(is_shown)
                .close_on_select(false)
                .on_select(move |state: &mut Peekwire| {
                    state.table.set_column_hidden(column.id(), is_shown);
                }),
        );
    }
    menu.separator()
        .item(action_item("Reset Columns", |state, _| {
            state.table.reset_column_order();
            for column in columns(true) {
                state.table.reset_column_width(column.id());
                state.table.show_column(column.id());
            }
        }))
        .build(kit, overlays)
}

/// Narrows the list to a value of a column, together with the others that are checked.
pub fn value_item(filter: &Filter, column: &str, value: &'static str) -> MenuItem {
    let is_checked = filter.has_value(column, value);
    let column = column.to_string();
    MenuItem::new(value)
        .checked(is_checked)
        .close_on_select(false)
        .on_select(move |state: &mut Peekwire| {
            state.update_filter(|filter| filter.toggle_value(&column, value));
        })
}

/// What a column can be filtered by.
pub fn filter_values(column: &str) -> &'static [&'static str] {
    match column {
        "type" => &["JSON", "Images"],
        "method" => METHODS,
        "status" => &["1xx", "2xx", "3xx", "4xx", "5xx", "Failed"],
        _ => &[],
    }
}

fn with_request_menu(state: &Peekwire, table: El, kit: &Kit, overlays: &mut Vec<El>) -> El {
    let press = match &state.menu {
        Some((MenuTarget::Request, press)) => Some(*press),
        _ => None,
    };
    let mut menu = target_menu("request-menu", table, press);
    for action in RequestAction::ALL {
        if action == RequestAction::Mock {
            menu = menu.separator();
        }
        if action.is_available(state) {
            menu = menu.item(action.menu_item(state));
        }
        if action == RequestAction::Mock && action.is_available(state) {
            menu = menu.item(quick_mock_item(state));
        }
    }
    if let Some((_, exchange)) = state.selected()
        && exchange.device == THIS_MAC
    {
        menu = menu.item(read_item(state, &exchange.app));
    }
    menu.build(kit, overlays)
}

/// The response's body as it was sent, when it is text.
pub fn response_text(exchange: &Exchange) -> Option<String> {
    let Outcome::Response { message, .. } = &exchange.outcome else {
        return None;
    };
    let text = std::str::from_utf8(message.body.as_ref()?).ok()?;
    (!text.is_empty()).then(|| text.to_string())
}

/// Says why there are no requests and offers the next step.
pub fn empty_state(state: &Peekwire, kit: &Kit) -> El {
    let (title, hint, button) = if !state.exchanges.is_empty() {
        (
            "No matching requests",
            "Other requests are recorded, but the filters leave them out.",
            Some(
                Button::new("Clear Filters")
                    .on_press(Peekwire::reset_filter)
                    .build(kit),
            ),
        )
    } else if state.changes.is_none() {
        (
            "The proxy is not running",
            state.status.as_str(),
            Some(
                Button::new("Open Settings")
                    .on_press(Peekwire::open_settings)
                    .build(kit),
            ),
        )
    } else if !state.is_recording {
        (
            "Recording is stopped",
            "Requests still reach their servers, but they are not listed here.",
            Some(
                Button::new("Start Recording")
                    .icon(&icons::START)
                    .on_press(Peekwire::toggle_recording)
                    .build(kit),
            ),
        )
    } else if state.records_mac {
        (
            "Waiting for requests",
            "Use an app on this Mac and its requests show up here.",
            None,
        )
    } else if let SimulatorStatus::Connected { .. } = state.simulator {
        (
            "Waiting for requests",
            "Use an app in the simulator and its requests show up here.",
            None,
        )
    } else if let SimulatorStatus::Waiting = state.simulator {
        (
            "Start a simulator or an emulator",
            "It connects on its own once it is running.",
            None,
        )
    } else {
        (
            "Connect your simulators",
            "Connect once to see the requests of every iOS simulator and Android emulator you run, \
             also the next time you open Peekwire. Your proxy settings are restored when you \
             disconnect or quit.",
            Some(simulator_button(&state.simulator, kit)),
        )
    };
    col()
        .key("empty")
        .w_full()
        .h_full()
        .center()
        .gap(8.)
        .child(icon(&icons::PHONE, 32.).color(kit.c.text_faint))
        .child(text(title).font(kit.ty.body_medium).color(kit.c.text_base))
        .child(
            text(hint)
                .font(kit.ty.text_small)
                .color(kit.c.text_muted)
                .wrap()
                .align(Align::Center)
                .max_w(320.),
        )
        .children(button.map(|it| col().pt(8.).child(it.key("empty-action"))))
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use hudsucker::hyper::Uri;

    use super::*;
    use crate::proxy::Message;

    #[test]
    fn describes_an_exchange() {
        let message = Message {
            headers: Default::default(),
            body: None,
            is_arriving: false,
        };
        let exchange = Exchange {
            id: 0,
            app: "Shop".to_string(),
            device: "A-1".to_string(),
            started: SystemTime::now(),
            method: Method::GET,
            uri: Uri::from_static("https://example.com/users?page=2"),
            request: message.clone(),
            is_mocked: false,
            sent_to: None,
            messages: Default::default(),
            outcome: Outcome::Response {
                status: StatusCode::NOT_FOUND,
                message,
                elapsed: Duration::from_millis(42),
            },
        };

        let cells = ["method", "status", "host", "path", "duration", "size"]
            .map(|column| cell_text(&exchange, column));
        assert_eq!(
            cells,
            ["GET", "404", "example.com", "/users?page=2", "42 ms", ""]
        );
    }
}
