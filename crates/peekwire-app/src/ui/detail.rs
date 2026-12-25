//! The pane that shows the selected request and its response.

use std::{borrow::Cow, ops::Range, rc::Rc};

use hudsucker::hyper::body::Bytes;
use rune::{
    Align, Color, El, GrowthSpec, ScrollSpec, Tx, col, el,
    image::{Image, ImageCache},
    row, text,
};
use rune_kit::{
    Badge, Button, CodeView, FoldRange, Kit, ScrollBar, ScrollBarStyle, SegmentedControl,
    SegmentedLook, code_editor::toggle_fold, glyphs,
};

use crate::{
    app::{Peekwire, separator},
    exchanges::{
        body_text::{body_text, fields_text, format_size, header_fields, json_folds, query_fields},
        jwt::token_fields,
        table::{Exchange, Messages, Outcome},
    },
    proxy::{Message, WebSocketMessage, address},
    time::{clock_time, date_or_time, format_elapsed},
};

use super::{
    find::{Matches, find_bar, reveal_match},
    paused::{paused_bar, paused_form, paused_side},
    request_action::{RequestAction, copy_button},
    requests::{method_color, response_text, status_color, status_text},
};

/// The room between the pane's edges and what it shows.
pub const INSET: f32 = 16.;
pub const DETAIL_KEY: &str = "detail";
/// Everything in the pane that scrolls.
pub const CONTENT_KEY: &str = "content";
const COPY_KEY: &str = "copy-content";

#[derive(Clone, Copy, PartialEq)]
pub enum Side {
    Request,
    Response,
}

impl Side {
    const ALL: [Self; 2] = [Self::Request, Self::Response];

    pub fn label(self) -> &'static str {
        match self {
            Self::Request => "Request",
            Self::Response => "Response",
        }
    }

    /// A WebSocket has messages where other responses have a body.
    pub fn sections(self, exchange: &Exchange) -> Vec<Section> {
        let mut sections = match self {
            Self::Request => vec![Section::Body, Section::Headers, Section::Query],
            Self::Response if exchange.is_websocket() => vec![Section::Messages, Section::Headers],
            Self::Response => vec![Section::Body, Section::Headers],
        };
        let has_token = self
            .message(exchange)
            .is_some_and(|it| !token_fields(it, exchange.started).is_empty());
        sections.extend(has_token.then_some(Section::Token));
        sections
    }

    /// What was sent, if it has been.
    fn message(self, exchange: &Exchange) -> Option<&Message> {
        match (self, &exchange.outcome) {
            (_, Outcome::Encrypted | Outcome::Rejected) => None,
            (Self::Request, _) => Some(&exchange.request),
            (Self::Response, Outcome::Response { message, .. }) => Some(message),
            (Self::Response, _) => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Section {
    Body,
    Headers,
    Query,
    Messages,
    /// What the JSON Web Tokens in it say.
    Token,
}

impl Section {
    pub fn label(self) -> &'static str {
        match self {
            Self::Body => "Body",
            Self::Headers => "Headers",
            Self::Query => "Query",
            Self::Messages => "Messages",
            Self::Token => "JWT",
        }
    }
}

/// The parts of an exchange the pane shows, prepared once instead of on every frame.
pub struct Detail {
    row_id: String,
    /// Which side a breakpoint holds back.
    pub paused_side: Option<Side>,
    /// Changes with the exchange and the tabs, so each text starts scrolled to the top.
    scroll_key: String,
    url: String,
    /// The app and its simulator, the time, how long it took and how large the response is.
    facts: String,
    has_response_text: bool,
    /// The parts that the selected side has.
    sections: Vec<Section>,
    is_connection: bool,
    content: Content,
    /// The body that the content was made from, if it shows one.
    body: Option<Bytes>,
    /// Which messages the content shows, counted from the first one that passed.
    messages: Range<usize>,
    /// Where the content has the text in the pane's search field.
    pub matches: Matches,
}

/// A message of a WebSocket as the pane shows it.
struct MessageRow {
    key: String,
    is_from_app: bool,
    closes: bool,
    /// When it passed and how large it is.
    facts: String,
    text: String,
}

impl MessageRow {
    fn sender(&self) -> &'static str {
        if self.is_from_app { "Sent" } else { "Received" }
    }
}

enum Content {
    Code {
        text: Rc<str>,
        is_json: bool,
        /// The objects and arrays of JSON.
        folds: Vec<FoldRange>,
    },
    Fields(Vec<(String, String)>),
    Messages(Vec<MessageRow>),
    /// Appears when it is decoded.
    Image(Image),
    /// Said in place of content.
    Note(String),
}

impl Detail {
    pub fn row_id(&self) -> &str {
        &self.row_id
    }

    /// Whether `action` can be done with this exchange as it is now.
    pub fn allows(&self, action: RequestAction) -> bool {
        match action {
            RequestAction::CopyUrl | RequestAction::HideHost => true,
            RequestAction::CopyResponseBody => self.has_response_text,
            _ => !self.is_connection,
        }
    }

    pub fn scroll_key(&self) -> &str {
        &self.scroll_key
    }

    pub fn new(
        exchange: &Exchange,
        device: Option<&str>,
        side: Side,
        section: Section,
        query: &str,
        images: &ImageCache,
        previous: Option<Self>,
    ) -> Self {
        let mut facts = vec![exchange.app.clone()];
        facts.extend(device.map(str::to_string));
        facts.push(date_or_time(exchange.started));
        facts.extend(exchange.elapsed().map(format_elapsed));
        facts.extend(exchange.size().map(format_size));
        let paused_side = paused_side(exchange);
        let is_paused = paused_side == Some(side);
        let kind = if is_paused { "paused" } else { "content" };
        let scroll_key = format!(
            "{kind}-{}-{}-{}",
            exchange.id,
            side.label(),
            section.label()
        );
        let body = shown_body(exchange, side, section).filter(|_| !is_paused);
        let Messages { dropped, kept } = &exchange.messages;
        let messages = *dropped..dropped + kept.len();
        let content = || match is_paused {
            // The fields to edit are shown instead.
            true => Content::Note(String::new()),
            false => Content::new(exchange, side, section, images),
        };
        // What `previous` shows stays if it is the same, with what the user folded and the match
        // they were at.
        let (content, place) = match previous.filter(|it| it.scroll_key == scroll_key) {
            // Reading a large body again would hold up the window.
            Some(previous) if body.is_some_and(|body| previous.shows(body)) => {
                (previous.content, Some(previous.matches))
            }
            // Only the new messages are read.
            Some(previous) if previous.continues(section, &messages) => {
                let new = &kept[previous.messages.len()..];
                let content = previous.content.with(new, previous.messages.end);
                (content, Some(previous.matches))
            }
            Some(previous) => {
                let content = content();
                let texts = content.texts();
                if !texts.is_empty() && texts == previous.content.texts() {
                    (previous.content, Some(previous.matches))
                } else {
                    (content, None)
                }
            }
            None => (content(), None),
        };
        let mut matches = Matches::new(content.texts(), query);
        if let Some(place) = place {
            matches.follow(&place);
        }
        Self {
            row_id: exchange.id.to_string(),
            paused_side,
            scroll_key,
            url: exchange.url(),
            facts: facts.join("  ·  "),
            has_response_text: response_text(exchange).is_some(),
            sections: side.sections(exchange),
            is_connection: exchange.is_connection(),
            matches,
            content,
            body: body.cloned(),
            messages,
        }
    }

    /// Whether `messages` are the ones that the content shows and those that came after them.
    fn continues(&self, section: Section, messages: &Range<usize>) -> bool {
        section == Section::Messages
            && matches!(self.content, Content::Messages(_))
            && self.messages.start == messages.start
            && self.messages.end <= messages.end
    }

    /// Whether the content was made from these very bytes.
    fn shows(&self, body: &Bytes) -> bool {
        self.body
            .as_ref()
            .is_some_and(|it| it.as_ptr() == body.as_ptr() && it.len() == body.len())
    }

    /// Finds `query` in the content.
    pub fn find(&mut self, query: &str) {
        self.matches = Matches::new(self.content.texts(), query);
        self.show_match();
    }

    pub fn step_match(&mut self, forward: bool) {
        self.matches.step(forward);
        self.show_match();
    }

    /// Unfolds what hides the active match.
    fn show_match(&mut self) {
        if let Content::Code { text, folds, .. } = &mut self.content
            && let Some((_, range)) = self.matches.active()
            && folds.iter().any(|it| it.collapsed)
        {
            let line = text[..range.start].matches('\n').count();
            for fold in folds.iter_mut().filter(|it| it.contains_body_line(line)) {
                fold.collapsed = false;
            }
        }
    }

    /// The row that has the active match: a message, or else all of the content.
    pub fn match_key(&self) -> &str {
        match (&self.content, self.matches.active()) {
            (Content::Messages(rows), Some((part, _))) => &rows[part].key,
            _ => CONTENT_KEY,
        }
    }

    fn toggle_fold(&mut self, line: usize) {
        if let Content::Code { folds, .. } = &mut self.content {
            toggle_fold(folds, line);
        }
    }
}

/// The body that the Body tab of `side` shows, if it has one.
fn shown_body(exchange: &Exchange, side: Side, section: Section) -> Option<&Bytes> {
    let body = side.message(exchange)?.body.as_ref();
    body.filter(|_| section == Section::Body)
}

impl Content {
    fn new(exchange: &Exchange, side: Side, section: Section, images: &ImageCache) -> Self {
        let message = match (side, &exchange.outcome) {
            // The pane says what to do instead.
            (_, Outcome::Encrypted | Outcome::Rejected) => return Self::Note(String::new()),
            (Side::Request, _) => &exchange.request,
            (Side::Response, Outcome::Response { message, .. }) => message,
            (Side::Response, Outcome::Pending | Outcome::Paused { .. }) => {
                return Self::Note("Waiting for the response".to_string());
            }
            (Side::Response, Outcome::Failed(error)) => return Self::Note(error.clone()),
        };
        match section {
            Section::Body => Self::body(message, images),
            Section::Messages if exchange.messages.kept.is_empty() => {
                Self::Note("No messages yet".to_string())
            }
            Section::Messages => {
                let Messages { dropped, kept } = &exchange.messages;
                Self::Messages(message_rows(kept, *dropped))
            }
            Section::Headers => Self::fields(header_fields(&message.headers), "No headers"),
            Section::Query => {
                let query = exchange.uri.query().unwrap_or_default();
                Self::fields(query_fields(query), "No query parameters")
            }
            Section::Token => Self::fields(token_fields(message, exchange.started), "No tokens"),
        }
    }

    fn body(message: &Message, images: &ImageCache) -> Self {
        match &message.body {
            None if message.is_arriving => Self::Note("Still arriving".to_string()),
            None => Self::Note(
                "Not recorded: the body is a live stream, larger than 10 MB or was removed to \
                 save memory"
                    .to_string(),
            ),
            Some(body) if body.is_empty() => Self::Note("No body".to_string()),
            Some(body) if message.is_image() => Self::Image(images.load(body.to_vec())),
            Some(body) => {
                let body = body_text(body);
                let folds = if body.is_json {
                    json_folds(&body.text)
                } else {
                    Vec::new()
                };
                Self::Code {
                    text: body.text.into(),
                    is_json: body.is_json,
                    folds,
                }
            }
        }
    }

    /// The same with `messages` after the ones it shows. `first` is the number of the first one.
    fn with(mut self, messages: &[WebSocketMessage], first: usize) -> Self {
        if let Self::Messages(rows) = &mut self {
            rows.extend(message_rows(messages, first));
        }
        self
    }

    fn fields(fields: Vec<(String, String)>, empty: &str) -> Self {
        if fields.is_empty() {
            Self::Note(empty.to_string())
        } else {
            Self::Fields(fields)
        }
    }

    /// The texts that can be searched. A field has two: its name and its value.
    fn texts(&self) -> Vec<&str> {
        match self {
            Self::Code { text, .. } => vec![text],
            Self::Messages(rows) => rows.iter().map(|it| it.text.as_str()).collect(),
            Self::Fields(fields) => fields
                .iter()
                .flat_map(|(name, value)| [name.as_str(), value])
                .collect(),
            Self::Image(_) | Self::Note(_) => Vec::new(),
        }
    }

    fn copy(&self, tx: &mut Tx) {
        match self {
            Self::Code { text, .. } => tx.copy(text.to_string()),
            Self::Fields(fields) => tx.copy(fields_text(fields)),
            Self::Messages(rows) => {
                let texts = rows
                    .iter()
                    .map(|it| format!("{}  ·  {}\n{}", it.sender(), it.facts, it.text));
                tx.copy(texts.collect::<Vec<_>>().join("\n\n"));
            }
            Self::Image(image) => tx.copy_image(image),
            Self::Note(note) => tx.copy(note.clone()),
        }
    }
}

/// The rows of `messages`. `first` is the number of the first one, counted from the first that
/// passed.
fn message_rows(messages: &[WebSocketMessage], first: usize) -> Vec<MessageRow> {
    let rows = messages.iter().enumerate().map(|(index, message)| {
        let time = clock_time(message.at);
        let (facts, text) = match message.data.split_at_checked(2) {
            _ if !message.closes => (
                format!("{time}  ·  {}", format_size(message.data.len())),
                body_text(&message.data).text,
            ),
            // The reason is a code of two bytes and a text, or nothing at all.
            Some((code, reason)) => {
                let code = u16::from_be_bytes([code[0], code[1]]);
                let reason = String::from_utf8_lossy(reason);
                let text = format!("Closed the connection: {code} {reason}");
                (time, text.trim_end().to_string())
            }
            None => (time, "Closed the connection".to_string()),
        };
        MessageRow {
            key: format!("message-{}", first + index),
            is_from_app: message.is_from_app,
            closes: message.closes,
            facts,
            text,
        }
    });
    rows.collect()
}

pub fn detail_pane(state: &Peekwire, kit: &Kit, overlays: &mut Vec<El>) -> El {
    let Some((detail, exchange)) = state.selected() else {
        return note("Select a request to see its details", kit).key("no-detail");
    };
    let paused_side = detail.paused_side;
    let pane = col()
        .key(DETAIL_KEY)
        .on_any_press(|state: &mut Peekwire, _, press, _| {
            state.clicked_in_detail =
                (0. ..press.w).contains(&press.x) && (0. ..press.h).contains(&press.y);
        })
        .child(
            col()
                .w_full()
                .gap(12.)
                .px(INSET)
                .pt(INSET)
                .child(summary(detail, exchange, kit))
                .child(
                    text(&detail.url)
                        .font(kit.ty.text_small)
                        .color(kit.c.text_base)
                        .wrap_anywhere()
                        .max_lines(3)
                        .selectable(true),
                )
                .children(exchange.sent_to.as_ref().map(|uri| {
                    text(format!("Sent to {}", address(uri)))
                        .font(kit.ty.text_small)
                        .color(kit.c.info.fg)
                        .wrap_anywhere()
                        .max_lines(3)
                        .selectable(true)
                })),
        );
    if exchange.is_encrypted() {
        return pane.child(encrypted_note(state, &exchange.app, kit).grow(1.));
    }
    if matches!(exchange.outcome, Outcome::Rejected) {
        return pane.child(rejected_note(state, exchange, kit).grow(1.));
    }
    let pane = pane
        .children(paused_side.map(|side| paused_bar(state, exchange, side, kit)))
        .child(side_tabs(state.side, kit))
        .child(separator(kit));
    if paused_side == Some(state.side) {
        let form = paused_form(state, detail, exchange, state.side, kit, overlays);
        return pane
            .child(find_bar(state, "Headers and Body", &detail.matches, kit).pt(12.))
            .child(form.grow(1.).min_h(0.));
    }
    pane.child(section_tabs(state, detail, kit))
        .child(find_bar(state, state.section.label(), &detail.matches, kit))
        .child(content(detail, kit).grow(1.).min_h(0.))
}

fn summary(detail: &Detail, exchange: &Exchange, kit: &Kit) -> El {
    let badge = |label: String, color: Color| badge(label, color, kit);
    row()
        .w_full()
        .items_center()
        .gap(8.)
        .child(badge(
            exchange.method.to_string(),
            method_color(&exchange.method, &kit.c),
        ))
        .child(badge(
            status_text(&exchange.outcome),
            status_color(&exchange.outcome, &kit.c),
        ))
        .children(
            exchange
                .is_mocked
                .then(|| badge("Mocked".to_string(), kit.c.text_muted)),
        )
        .child(
            text(&detail.facts)
                .font(kit.ty.text_small)
                .color(kit.c.text_muted)
                .truncate(),
        )
}

fn badge(label: String, color: Color, kit: &Kit) -> El {
    Badge::new(label)
        .colors(color.alpha(0.14), color, None)
        .build(kit)
}

/// The main tabs: a line below the selected one slides from tab to tab.
fn side_tabs(selected: Side, kit: &Kit) -> El {
    let index = Side::ALL.iter().position(|it| *it == selected);
    let look = SegmentedLook {
        indicator_fill: Color::TRANSPARENT,
        hover_fill: Color::TRANSPARENT,
        ..tab_look(kit)
    };
    let line = col()
        .key("line")
        .h_full()
        .px(12.)
        .justify_end()
        .grid_cell(index.unwrap_or_default())
        .token_motion(kit.motion.control)
        .a11y_hidden()
        .child(el().w_full().h(2.).fill(kit.c.text_base));
    row().w_full().px(4.).pt(10.).child(
        tab_row(
            "sides",
            &Side::ALL.map(Side::label),
            index,
            look,
            |state, index| state.select_side(Side::ALL[index]),
            kit,
        )
        .child(line),
    )
}

/// The parts of the selected side, and the button that copies the one that is shown.
fn section_tabs(state: &Peekwire, detail: &Detail, kit: &Kit) -> El {
    let sections = detail.sections.clone();
    let look = SegmentedLook {
        indicator_fill: kit.c.pressed,
        ..tab_look(kit)
    };
    // With a fourth tab they come closer together and scroll in a narrow pane.
    let is_crowded = sections.len() > 3;
    let mut tab_kit = kit.clone();
    if let Some(metrics) = tab_kit.metrics.segmented.as_mut().filter(|_| is_crowded) {
        metrics.padding_x = 6.;
    }
    let tabs = tab_row(
        "sections",
        &sections.iter().map(|it| it.label()).collect::<Vec<_>>(),
        sections.iter().position(|it| *it == state.section),
        look,
        move |state, index| state.select_section(sections[index]),
        &tab_kit,
    );
    let copy_button = copy_button(
        state,
        COPY_KEY,
        "Copy What Is Shown",
        |state, tx| {
            if let Some(detail) = &state.detail {
                detail.content.copy(tx);
                state.confirm_copy(COPY_KEY, tx);
            }
        },
        kit,
    )
    .build(kit)
    .key(COPY_KEY);
    row()
        .w_full()
        .items_center()
        .justify_between()
        .gap(8.)
        .px(INSET)
        .py(12.)
        .child(if is_crowded {
            tabs.shrink().min_w(0.)
        } else {
            tabs
        })
        .child(copy_button)
}

/// Tabs without a box around them.
pub fn tab_look(kit: &Kit) -> SegmentedLook {
    SegmentedLook {
        track_fill: Color::TRANSPARENT,
        ..SegmentedLook::flat(kit)
    }
}

fn tab_row(
    key: &str,
    labels: &[&str],
    selected: Option<usize>,
    look: SegmentedLook,
    select: impl Fn(&mut Peekwire, usize) + Clone + 'static,
    kit: &Kit,
) -> El {
    SegmentedControl::new(labels, selected)
        .key(key)
        .fit()
        .scrolls(labels.len() > 3)
        .look(look)
        .as_tabs()
        .on_pick(move |state: &mut Peekwire, index, tx| {
            select(state, index);
            reveal_match(state, tx);
        })
        .build(kit)
}

fn content(detail: &Detail, kit: &Kit) -> El {
    let content = match &detail.content {
        Content::Note(message) => return note(message, kit).key("note"),
        Content::Code {
            text,
            is_json,
            folds,
        } => CodeView::shared(text.clone())
            .label("Body")
            .language_opt(is_json.then(|| "json".to_string()))
            .line_numbers(*is_json)
            .wrap_anywhere(true)
            .style(kit.ty.mono.lh(20.))
            .padding(INSET, 12.)
            .plain()
            .text_highlights(detail.matches.highlights(0, kit))
            .folds(folds)
            .on_fold_toggle(|state: &mut Peekwire, line, _| {
                if let Some(detail) = &mut state.detail {
                    detail.toggle_fold(line);
                }
            })
            .build(kit),
        Content::Fields(fields) => field_list(fields, &detail.matches, kit),
        Content::Messages(rows) => message_list(rows.len(), kit),
        Content::Image(image) => match (image.error(), image.intrinsic_size()) {
            (Some(error), _) => {
                return note(&format!("Could not show the image: {error}"), kit).key("note");
            }
            (None, None) => return note("Loading the image", kit).key("note"),
            (None, Some(size)) => picture(image, size, kit),
        },
    };
    col()
        .key(&detail.scroll_key)
        .scroll(ScrollSpec::default())
        .child(content.key(CONTENT_KEY))
        .scroll_bar_styled(ScrollBarStyle::from_kit(kit))
}

/// The image in its own size, or as wide as the pane if that is less.
fn picture(image: &Image, [width, height]: [f32; 2], kit: &Kit) -> El {
    let picture = el()
        .key("image")
        .role("img")
        .label("Image")
        .w_full()
        .max_w(width)
        .aspect_ratio(width / height)
        .pixels(image.pixels());
    let size = text(format!("{width} × {height}"))
        .font(kit.ty.text_small)
        .color(kit.c.text_muted);
    col()
        .w_full()
        .items_center()
        .gap(12.)
        .px(INSET)
        .py(12.)
        .child(picture)
        .child(size)
}

fn field_list(fields: &[(String, String)], matches: &Matches, kit: &Kit) -> El {
    let cell = |content: &str, part: usize, color: Color| {
        text(content)
            .text_highlights(matches.highlights(part, kit))
            .font(kit.ty.text_small)
            .color(color)
            .wrap_anywhere()
            .selectable(true)
    };
    col()
        .w_full()
        .px(INSET)
        .children(fields.iter().enumerate().map(|(index, (name, value))| {
            col()
                .w_full()
                .child(
                    row()
                        .w_full()
                        .items_start()
                        .gap(12.)
                        .py(10.)
                        .child(cell(name, 2 * index, kit.c.text_muted).w(140.))
                        .child(
                            cell(value, 2 * index + 1, kit.c.text_base)
                                .grow(1.)
                                .min_w(0.),
                        ),
                )
                .child(separator(kit))
        }))
}

/// Only the messages in view are built, since a WebSocket can have thousands.
fn message_list(count: usize, kit: &Kit) -> El {
    fn message(state: &Peekwire, index: usize) -> Option<(&MessageRow, &Matches)> {
        let detail = state.detail.as_ref()?;
        match &detail.content {
            Content::Messages(rows) => Some((rows.get(index)?, &detail.matches)),
            _ => None,
        }
    }
    let kit = kit.clone();
    col()
        .w_full()
        .px(INSET)
        .growth(GrowthSpec::default())
        .virtual_rows(
            count,
            72.,
            |state: &Peekwire, index| {
                Cow::Borrowed(message(state, index).map_or("", |(it, _)| &it.key))
            },
            move |state: &Peekwire, index| match message(state, index) {
                Some((message, matches)) => message_row(message, index, matches, &kit),
                None => el(),
            },
        )
}

/// Who sent the message and when, and below that what it says.
fn message_row(message: &MessageRow, part: usize, matches: &Matches, kit: &Kit) -> El {
    let (sender_color, text_color) = match (message.is_from_app, message.closes) {
        (_, true) => (kit.c.text_muted, kit.c.text_muted),
        (true, false) => (kit.c.info.fg, kit.c.text_base),
        (false, false) => (kit.c.success.fg, kit.c.text_base),
    };
    let heading = row()
        .w_full()
        .items_center()
        .gap(8.)
        .child(badge(message.sender().to_string(), sender_color, kit))
        .child(
            text(&message.facts)
                .font(kit.ty.text_small)
                .color(kit.c.text_muted)
                .truncate(),
        );
    let says = text(&message.text)
        .text_highlights(matches.highlights(part, kit))
        .font(kit.ty.mono.lh(20.))
        .color(text_color)
        .wrap_anywhere()
        .selectable(true);
    col()
        .w_full()
        .child(col().w_full().gap(8.).py(12.).child(heading).child(says))
        .child(separator(kit))
}

/// Offers to read the https requests of an app on this Mac.
fn encrypted_note(state: &Peekwire, app: &str, kit: &Kit) -> El {
    if state.reads_app(app) {
        let message = format!(
            "This connection was encrypted. Peekwire reads the next ones that {app} opens. Quit \
             {app} and open it again if nothing shows up."
        );
        return note(&message, kit);
    }
    let name = app.to_string();
    let message = format!(
        "This connection is encrypted. To see its requests, let Peekwire read the HTTPS of {app}. \
         The first time, macOS asks for your password to trust Peekwire's certificate.\n\n\
         Some apps accept only their own certificates. They cannot connect until you turn this off \
         again."
    );
    note(&message, kit).gap(16.).child(
        Button::new(format!("Read HTTPS of {app}"))
            .icon(&glyphs::EYE)
            .on_press(move |state: &mut Peekwire| state.toggle_reading(&name))
            .build(kit)
            .key("read-https"),
    )
}

/// Explains why the requests of a connection are missing, and offers what helps against it.
fn rejected_note(state: &Peekwire, exchange: &Exchange, kit: &Kit) -> El {
    let app = &exchange.app;
    let what = format!(
        "{app} closed this connection right after it saw Peekwire's certificate, most likely \
         because it does not accept it. Its requests did not reach the server."
    );
    if state.is_to_set_up(&exchange.device) {
        let message = format!("{what}\n\nThis emulator and your app have to be set up first.");
        return note(&message, kit).gap(16.).child(
            Button::new("Set Up Android…")
                .on_press(Peekwire::open_android_setup)
                .build(kit)
                .key("set-up-android"),
        );
    }
    let pinning = "Some apps accept only their own certificates (certificate pinning).";
    if state.exchanges.is_mac_app(app) && state.reads_app(app) {
        let name = app.clone();
        let message = format!(
            "{what}\n\n{pinning} {app} can connect again when Peekwire stops reading its HTTPS."
        );
        return note(&message, kit).gap(16.).child(
            Button::new(format!("Stop Reading HTTPS of {app}"))
                .icon(&glyphs::EYE_OFF)
                .on_press(move |state: &mut Peekwire| state.toggle_reading(&name))
                .build(kit)
                .key("stop-reading-https"),
        );
    }
    let message = format!(
        "{what}\n\n{pinning} If it is your own app, turn pinning off in debug builds. If it was \
         already open when you connected, open it again."
    );
    note(&message, kit)
}

fn note(message: &str, kit: &Kit) -> El {
    col().center().padding(24.).child(
        text(message)
            .font(kit.ty.text_small)
            .color(kit.c.text_muted)
            .wrap()
            .align(Align::Center),
    )
}
