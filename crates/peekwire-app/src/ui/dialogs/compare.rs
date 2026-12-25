//! The dialog that compares the selected request with another one or with a mock.

use std::{
    hash::{DefaultHasher, Hash, Hasher},
    str,
};

use encoding_rs::Encoding;
use hudsucker::hyper::HeaderMap;
use rune::{Color, El, col, row, text};
use rune_kit::{
    Dialog, Kit, ScrollBarStyle, Select, SelectAppearance, SelectOption, SelectState,
    diff::{DiffState, DiffView, FileDiff},
};

use crate::{
    app::Peekwire,
    exchanges::{
        body_text::{body_text, charset, decode, fields_text, format_size, header_fields},
        table::{Exchange, Outcome},
    },
    proxy::{Message, Mock},
    time::date_or_time,
    ui::requests::status_text,
};

/// The most requests to choose from. The likeliest ones come first.
const MAX_CHOICES: usize = 50;
const HEADER_HEIGHT: f32 = 32.;

/// The selected request beside what it is compared with.
#[derive(Default)]
pub struct Comparison {
    pub is_open: bool,
    /// The id of the selected request, and what it is called.
    id: String,
    name: String,
    choices: Vec<SelectOption>,
    chosen: String,
    choice_list: SelectState,
    titles: Vec<&'static str>,
    diff: DiffState,
}

/// Something that a request can be compared with.
#[derive(Clone, Copy)]
enum Other<'a> {
    Exchange(&'a Exchange),
    Mock(&'a Mock),
}

impl Other<'_> {
    /// What each part of it says, in the order of `TITLES`. A mock has no request.
    fn parts(self) -> Vec<Part> {
        match self {
            Self::Mock(mock) => vec![
                match mock.body.read() {
                    Ok(body) => Part::body(&body, charset(&mock.headers)),
                    Err(error) => Part::text(&format!("Could not read the file: {error}")),
                },
                Part::head(&mock.status, &mock.headers),
            ],
            Self::Exchange(exchange) => {
                let [body, headers] = match &exchange.outcome {
                    Outcome::Response {
                        status, message, ..
                    } => [
                        Part::message_body(message),
                        Part::head(status, &message.headers),
                    ],
                    Outcome::Failed(error) => [Part::text(""), Part::text(error)],
                    Outcome::Pending
                    | Outcome::Paused { .. }
                    | Outcome::Encrypted
                    | Outcome::Rejected => [Part::text(""), Part::text("")],
                };
                let line = format!("{} {}", exchange.method, exchange.url());
                vec![
                    body,
                    headers,
                    Part::message_body(&exchange.request),
                    Part::head(&line, &exchange.request.headers),
                ]
            }
        }
    }
}

const TITLES: [&str; 4] = [
    "Response body",
    "Response headers",
    "Request body",
    "Request headers",
];

struct Part {
    text: String,
    is_json: bool,
}

impl Part {
    /// Ends with a line break, because the diff points out where one is missing.
    fn text(text: &str) -> Self {
        Self {
            text: if text.is_empty() {
                String::new()
            } else {
                format!("{text}\n")
            },
            is_json: false,
        }
    }

    fn body(body: &[u8], charset: Option<&'static Encoding>) -> Self {
        if decode(body, charset).is_none() {
            // Tells two bodies of the same size apart.
            let mut hasher = DefaultHasher::new();
            body.hash(&mut hasher);
            let size = format_size(body.len());
            return Self::text(&format!("Binary data, {size}, #{:x}", hasher.finish()));
        }
        let body = body_text(body, charset);
        Self {
            is_json: body.is_json,
            ..Self::text(&body.text)
        }
    }

    fn message_body(message: &Message) -> Self {
        match &message.body {
            Some(body) => Self::body(body, charset(&message.headers)),
            None if message.is_arriving => Self::text("Still arriving"),
            None => Self::text("Not recorded"),
        }
    }

    /// The first line of a request or a response, and its headers in alphabetical order.
    fn head(line: &impl ToString, headers: &HeaderMap) -> Self {
        let mut fields = header_fields(headers);
        fields.sort();
        Self::text(&format!("{}\n{}", line.to_string(), fields_text(&fields)))
    }
}

/// The parts that `other` or `selected` has something in, from what is only in `other` to what is
/// only in `selected`.
fn compare(other: Other, selected: &Exchange) -> (Vec<&'static str>, Vec<FileDiff>) {
    let parts = other.parts().into_iter();
    TITLES
        .into_iter()
        .zip(parts.zip(Other::Exchange(selected).parts()))
        .filter(|(_, (old, new))| !(old.text.is_empty() && new.text.is_empty()))
        .map(|(title, (old, new))| {
            // The name says how to color it.
            let name = if old.is_json || new.is_json {
                format!("{title}.json")
            } else {
                title.to_string()
            };
            (title, FileDiff::from_texts(name, &old.text, &new.text))
        })
        .unzip()
}

pub fn exchange_name(exchange: &Exchange) -> String {
    format!(
        "{} {} {}",
        exchange.method,
        status_text(&exchange.outcome),
        exchange.path()
    )
}

fn mock_id(index: usize) -> String {
    format!("mock-{index}")
}

impl Peekwire {
    /// The mocks that are for `exchange`, switched on or not. None if one of them answered it.
    fn mock_choices(&self, exchange: &Exchange) -> Vec<SelectOption> {
        let mocks = self.mocks.list();
        mocks
            .iter()
            .enumerate()
            .filter(|(_, mock)| {
                let fits = mock.fits(&exchange.app, &exchange.method, &exchange.uri);
                fits && !exchange.is_mocked && !mock.hangs
            })
            .map(|(index, mock)| {
                let name = format!("Mock {} {}", mock.status.as_u16(), mock.title());
                SelectOption::new(mock_id(index), name)
            })
            .collect()
    }

    pub fn can_compare(&self) -> bool {
        self.selected().is_some_and(|(_, exchange)| {
            let mut all = self.exchanges.all().iter();
            all.any(|it| it.id != exchange.id && !it.is_connection())
                || !self.mock_choices(exchange).is_empty()
        })
    }

    /// Compares the selected request with a mock for it, or with the last one like it.
    pub fn open_comparison(&mut self) {
        let Some((_, exchange)) = self.selected() else {
            return;
        };
        let mut others: Vec<_> = self
            .exchanges
            .all()
            .iter()
            .rev()
            .filter(|it| it.id != exchange.id && !it.is_connection())
            .collect();
        let address = exchange.url_without_query();
        others.sort_by_cached_key(|it| {
            let is_same = it.method == exchange.method && it.url_without_query() == address;
            (!is_same, it.host() != exchange.host())
        });
        let mut choices = self.mock_choices(exchange);
        choices.extend(others.into_iter().take(MAX_CHOICES).map(|it| {
            let name = format!("{}  {}", date_or_time(it.started), exchange_name(it));
            SelectOption::new(it.id.to_string(), name)
        }));
        let Some(first) = choices.first().map(|it| it.id().to_string()) else {
            return;
        };
        self.comparison = Comparison {
            is_open: true,
            id: exchange.id.to_string(),
            name: format!(
                "{}  {}",
                date_or_time(exchange.started),
                exchange_name(exchange)
            ),
            choices,
            ..Comparison::default()
        };
        self.compare_with(first);
    }

    fn compare_with(&mut self, chosen: String) {
        let mocks = self.mocks.list();
        let mock = mocks
            .iter()
            .enumerate()
            .find(|(index, _)| mock_id(*index) == chosen)
            .map(|(_, mock)| Other::Mock(mock));
        let other = mock.or_else(|| self.exchanges.find(&chosen).map(Other::Exchange));
        let selected = self.exchanges.find(&self.comparison.id);
        // One of them can have been cleared while the dialog was open.
        let Some((other, selected)) = other.zip(selected) else {
            return;
        };
        let (titles, files) = compare(other, selected);
        drop(mocks);
        self.comparison.titles = titles;
        self.comparison.diff = DiffState::new(files);
        self.comparison.diff.set_wrap(true);
        self.comparison.chosen = chosen;
    }

    fn close_comparison(&mut self) {
        self.comparison.is_open = false;
    }
}

pub fn comparison_dialog(state: &Peekwire, kit: &Kit, overlays: &mut Vec<El>) {
    let comparison = &state.comparison;
    let mut lists = Vec::new();
    let choice = Select::options("compare-with", comparison.choices.iter().cloned())
        .label("Compare with")
        .appearance(SelectAppearance::Field)
        .fill()
        .current(Some(&comparison.chosen))
        .open_state(&comparison.choice_list, |state: &mut Peekwire| {
            &mut state.comparison.choice_list
        })
        .on_choose(|state: &mut Peekwire, id, _| state.compare_with(id.to_string()))
        .build(kit, &mut lists);
    let selected = text(&comparison.name)
        .font(kit.ty.text_small)
        .color(kit.c.text_base)
        .truncate()
        // In line with the text of the field above it.
        .px(8.);
    let diff = DiffView::new(
        |state: &Peekwire| &state.comparison.diff,
        |state: &mut Peekwire| &mut state.comparison.diff,
    )
    .key("comparison")
    .header_height(HEADER_HEIGHT)
    .file_header({
        let kit = kit.clone();
        move |state, index, _| part_header(&state.comparison, index, &kit)
    })
    .scroll_bar_styled(ScrollBarStyle::from_kit(kit))
    .build(state, kit);
    let radius = kit.radius.md;
    let content = col()
        .w_full()
        .h_full()
        .child(
            col()
                .w_full()
                .gap(8.)
                .px(16.)
                .pb(12.)
                .child(side("−", kit.c.danger.fg, choice, kit))
                .child(side("+", kit.c.success.fg, selected, kit)),
        )
        .child(
            diff.grow(1.)
                .min_h(0.)
                .clip_corners([0., 0., radius, radius]),
        );
    Dialog::new("comparison-dialog", "Compare")
        .open(comparison.is_open)
        .width(860.)
        .height(640.)
        .child(content)
        .on_close(Peekwire::close_comparison)
        .build(kit, overlays);
    overlays.append(&mut lists);
}

/// One of the two that are compared, with the sign and the color of the lines that only it has.
fn side(sign: &str, color: Color, name: El, kit: &Kit) -> El {
    row()
        .w_full()
        .items_center()
        .gap(8.)
        .child(text(sign).font(kit.ty.body_medium).color(color).w(12.))
        .child(name.grow(1.).min_w(0.))
}

/// The title of a part and how many lines were removed and added.
fn part_header(comparison: &Comparison, index: usize, kit: &Kit) -> El {
    let count = |sign: &str, count: usize, color: Color| {
        (count > 0).then(|| {
            text(format!("{sign}{count}"))
                .font(kit.ty.text_small)
                .color(color)
        })
    };
    let file = &comparison.diff.files()[index];
    row()
        .w_full()
        .h_full()
        .items_center()
        .gap(8.)
        .px(16.)
        .fill(kit.c.layer_02)
        .child(
            text(comparison.titles[index])
                .font(kit.ty.text_small)
                .color(kit.c.text_base)
                .grow(1.),
        )
        .children(count("−", file.deletions(), kit.c.danger.fg))
        .children(count("+", file.additions(), kit.c.success.fg))
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    use hudsucker::hyper::{Method, StatusCode, Uri, body::Bytes};

    use super::*;
    use crate::proxy::MockBody;

    fn exchange(body: &'static [u8]) -> Exchange {
        let message = |body| Message {
            headers: HeaderMap::new(),
            body: Some(Bytes::from_static(body)),
            is_arriving: false,
        };
        Exchange {
            id: 0,
            app: "Shop".to_string(),
            device: "A-1".to_string(),
            started: SystemTime::now(),
            method: Method::GET,
            uri: Uri::from_static("https://example.com/users"),
            request: message(b""),
            is_mocked: false,
            sent_to: None,
            messages: Default::default(),
            outcome: Outcome::Response {
                status: StatusCode::OK,
                message: message(body),
                elapsed: Duration::ZERO,
            },
        }
    }

    fn changes(files: &[FileDiff]) -> Vec<(usize, usize)> {
        files
            .iter()
            .map(|it| (it.deletions(), it.additions()))
            .collect()
    }

    #[test]
    fn compares_formatted_bodies() {
        let first = exchange(br#"{"id":1,"name":"Ada"}"#);
        let second = exchange(br#"{ "id": 1, "name": "Alan" }"#);

        let (titles, files) = compare(Other::Exchange(&first), &second);
        assert_eq!(
            titles,
            ["Response body", "Response headers", "Request headers"]
        );
        assert_eq!(changes(&files), [(1, 1), (0, 0), (0, 0)]);
    }

    #[test]
    fn compares_only_the_response_with_a_mock() {
        let mock = Mock {
            status: StatusCode::NOT_FOUND,
            body: MockBody::Text("{}".into()),
            ..Mock::new(Method::GET, "https://example.com/users")
        };

        let (titles, files) = compare(Other::Mock(&mock), &exchange(b"{}"));
        assert_eq!(titles, ["Response body", "Response headers"]);
        assert_eq!(changes(&files), [(0, 0), (1, 1)]);
    }

    #[test]
    fn tells_binary_bodies_of_the_same_size_apart() {
        let (_, files) = compare(
            Other::Exchange(&exchange(b"\xff\x01")),
            &exchange(b"\xff\x02"),
        );
        assert_eq!(changes(&files)[0], (1, 1));
    }
}
