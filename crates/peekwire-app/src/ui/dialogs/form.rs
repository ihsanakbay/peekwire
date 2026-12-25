//! The fields of a request or a response, for the dialogs and for what a breakpoint holds back.

use std::str;

use hudsucker::hyper::{Method, StatusCode, Uri, body::Bytes};
use rune::{El, TextEdit, col, row, text};
use rune_kit::{
    Button, CodeEditor, Dialog, Field, Kit, Select, SelectAppearance, SelectState, TextInput,
};

use crate::{
    app::{Peekwire, accented},
    exchanges::body_text::{body_text, fields_text, format_size, header_fields},
    proxy::{Message, Mock},
    saved::mocks::parse_headers,
    ui::{find::Matches, requests::METHODS},
};

/// What the user types into the fields. Not every form shows all of them.
#[derive(Default)]
pub struct MessageForm {
    pub method: Method,
    pub method_list: SelectState,
    pub url: TextEdit,
    pub status: TextEdit,
    pub headers: TextEdit,
    pub body: TextEdit,
    /// Why the body cannot be edited, if so.
    pub body_note: Option<String>,
    /// What the user has to know about the body before editing it.
    pub body_hint: Option<&'static str>,
}

impl MessageForm {
    /// The headers and the body of `message` as text.
    pub fn new(message: &Message) -> Self {
        let mut headers = message.headers.clone();
        for name in Mock::TRANSFER_HEADERS {
            headers.remove(name);
        }
        let mut form = Self {
            headers: TextEdit::new(fields_text(&header_fields(&headers))),
            ..Self::default()
        };
        match &message.body {
            Some(body) if str::from_utf8(body).is_ok() => {
                form.body = TextEdit::new(body_text(body, None).text);
            }
            Some(body) => {
                let size = format_size(body.len());
                form.body_note = Some(format!("Sent unchanged: binary data, {size}"));
            }
            None => {
                form.body_note =
                    Some("Sent unchanged: still arriving or larger than 10 MB".to_string());
            }
        }
        form
    }

    pub fn is_same(&self, other: &Self) -> bool {
        self.method == other.method
            && self.url.text == other.url.text
            && self.status.text == other.status.text
            && self.headers.text == other.headers.text
            && self.body.text == other.body.text
    }

    /// The texts that can be searched: the headers and the body.
    pub fn searched_texts(&self) -> [&str; 2] {
        [&self.headers.text, &self.body.text]
    }

    /// The headers and the body to send, without a body if it is still the one of `original`.
    pub fn message(&self, original: &Self) -> Option<Message> {
        let is_new_body = self.body.text != original.body.text;
        Some(Message {
            headers: parse_headers(&self.headers.text).ok()?,
            body: is_new_body.then(|| Bytes::from(self.body.text.clone())),
            is_arriving: false,
        })
    }

    /// The address of a single request.
    pub fn uri(&self) -> Option<Uri> {
        let uri: Uri = self.url.text.trim().parse().ok()?;
        let is_web = matches!(uri.scheme_str(), Some("http" | "https"));
        (is_web && uri.host().is_some_and(|host| !host.is_empty())).then_some(uri)
    }

    /// An address that can have `*` in it.
    pub fn address(&self) -> Option<&str> {
        let url = self.url.text.trim();
        let is_address = ["http://", "https://", "*"]
            .iter()
            .any(|start| url.starts_with(start));
        is_address.then_some(url)
    }

    pub fn status(&self) -> Option<StatusCode> {
        let status = StatusCode::from_u16(self.status.text.trim().parse().ok()?).ok()?;
        // 1xx only announces the real response, and nothing is defined from 600 on.
        (200..600).contains(&status.as_u16()).then_some(status)
    }
}

/// Draws the fields of `form`, which `get` finds in the app's state.
pub struct Fields<'a, F> {
    /// What the keys of the fields start with.
    key: &'static str,
    form: &'a MessageForm,
    get: F,
    /// Where the headers and the body have the text that the user looks for.
    matches: Option<&'a Matches>,
    kit: &'a Kit,
}

impl<'a, F> Fields<'a, F>
where
    F: for<'s> Fn(&'s mut Peekwire) -> &'s mut MessageForm + Copy + 'static,
{
    pub fn new(key: &'static str, form: &'a MessageForm, get: F, kit: &'a Kit) -> Self {
        Self {
            key,
            form,
            get,
            matches: None,
            kit,
        }
    }

    pub fn matches(mut self, matches: &'a Matches) -> Self {
        self.matches = Some(matches);
        self
    }

    /// Marks the matches in `editor`, which edits the text with the index `part`.
    fn searched(&self, editor: CodeEditor, part: usize) -> CodeEditor {
        let Some(matches) = self.matches else {
            return editor;
        };
        editor
            .text_highlights(matches.highlights(part, self.kit))
            .on_change(|state: &mut Peekwire, _| state.find_in_draft())
    }

    pub fn method(&self, overlays: &mut Vec<El>) -> El {
        let get = self.get;
        let method = Select::new(format!("{}-method", self.key), METHODS)
            .label("Method")
            .appearance(SelectAppearance::Field)
            .fill()
            .current(Some(self.form.method.as_str()))
            .open_state(&self.form.method_list, move |state: &mut Peekwire| {
                &mut get(state).method_list
            })
            .on_choose(move |state: &mut Peekwire, method, _| {
                get(state).method = method.parse().unwrap_or_default();
            })
            .build(self.kit, overlays);
        Field::new()
            .label("Method")
            .control(method)
            .build(self.kit)
            .w(110.)
    }

    /// The method beside an address that can have `*` in it.
    pub fn method_and_address(&self, overlays: &mut Vec<El>) -> El {
        row()
            .w_full()
            .items_start()
            .gap(8.)
            .child(self.method(overlays))
            .child(self.address().shrink().min_w(0.))
    }

    /// An address that can have `*` in it.
    pub fn address(&self) -> El {
        let error = (!self.form.url.text.is_empty() && self.form.address().is_none())
            .then_some("Start with https://, http:// or *");
        self.url("URL (* stands for any text)", error)
    }

    pub fn url(&self, label: &str, error: Option<&str>) -> El {
        let get = self.get;
        let url = TextInput::new(&self.form.url)
            .label("URL")
            .placeholder("https://example.com/users/*")
            .width(None)
            .invalid(error.is_some())
            .on_edit(move |state: &mut Peekwire| &mut get(state).url)
            .build(self.kit)
            .key(format!("{}-url", self.key));
        Field::new()
            .label(label)
            .control(url)
            .error_opt(error)
            .build(self.kit)
    }

    pub fn status(&self) -> El {
        let get = self.get;
        let error = self.form.status().is_none().then_some("200 to 599");
        let status = TextInput::new(&self.form.status)
            .label("Status")
            .width(None)
            .invalid(error.is_some())
            .on_edit(move |state: &mut Peekwire| &mut get(state).status)
            .build(self.kit)
            .key(format!("{}-status", self.key));
        Field::new()
            .label("Status")
            .control(status)
            .error_opt(error)
            .build(self.kit)
            .w(80.)
    }

    pub fn headers(&self) -> El {
        let get = self.get;
        let error = parse_headers(&self.form.headers.text)
            .err()
            .map(|line| format!("Not a “name: value” line: {line}"));
        let headers = CodeEditor::new(&self.form.headers)
            .label("Headers")
            .line_numbers(false)
            .wrap_anywhere(true)
            .highlight_active_line(false)
            // Grows with its text, like the body.
            .rows(5)
            .invalid(error.is_some())
            .on_edit(move |state: &mut Peekwire| &mut get(state).headers);
        let headers = self
            .searched(headers, 0)
            .build(self.kit)
            .key(format!("{}-headers", self.key));
        Field::new()
            .label("Headers")
            .control(with_edge(headers, self.kit))
            .error_opt(error)
            .build(self.kit)
    }

    pub fn body(&self) -> El {
        let get = self.get;
        let control = if let Some(note) = &self.form.body_note {
            text(note)
                .font(self.kit.ty.text_small)
                .color(self.kit.c.text_muted)
                .wrap()
        } else {
            let is_json = self.form.headers.text.contains("json");
            let body = CodeEditor::new(&self.form.body)
                .label("Body")
                .language_opt(is_json.then(|| "json".to_string()))
                .line_numbers(is_json)
                .wrap_anywhere(true)
                .highlight_active_line(false)
                // Grows with its text, so that all the room there is goes to editing it.
                .rows(13)
                .on_edit(move |state: &mut Peekwire| &mut get(state).body);
            let body = self
                .searched(body, 1)
                .build(self.kit)
                .key(format!("{}-body", self.key));
            with_edge(body, self.kit)
        };
        let mut field = Field::new().label("Body").control(control);
        if let Some(hint) = self.form.body_hint {
            field = field.prefix(hint);
        }
        field.build(self.kit)
    }
}

/// The code editor cuts off its own edge, which the other fields show.
fn with_edge(editor: El, kit: &Kit) -> El {
    let frame = col().w_full().radius(kit.radius.md);
    kit.elevate(frame.child(editor), kit.elevation.input())
}

/// A dialog that shows `fields` and saves them with a button or with ⌘S.
pub struct EditorDialog {
    /// What the keys of the dialog and its buttons start with.
    pub key: &'static str,
    pub title: &'static str,
    pub is_open: bool,
    pub can_save: bool,
    pub save: fn(&mut Peekwire),
    pub close: fn(&mut Peekwire),
}

impl EditorDialog {
    /// Goes below `lists`, which the fields open on top of it.
    pub fn build(self, fields: El, mut lists: Vec<El>, kit: &Kit, overlays: &mut Vec<El>) {
        let key = self.key;
        let buttons = row()
            .gap(8.)
            .child(
                Button::new("Cancel")
                    .on_press(self.close)
                    .build(kit)
                    .key(format!("{key}-cancel")),
            )
            .child(
                accented(Button::new("Save"), kit)
                    .shortcut("⌘S")
                    .disabled(!self.can_save)
                    .on_press(self.save)
                    .build(kit)
                    .key(format!("{key}-save")),
            );
        Dialog::new(format!("{key}-editor"), self.title)
            .open(self.is_open)
            .width(640.)
            .fit()
            .body_padded(true)
            .body_scrollable(true)
            // A stray click must not throw the edits away.
            .click_outside(false)
            .child(fields)
            .footer(buttons)
            .on_close(self.close)
            .build(kit, overlays);
        overlays.append(&mut lists);
    }
}
