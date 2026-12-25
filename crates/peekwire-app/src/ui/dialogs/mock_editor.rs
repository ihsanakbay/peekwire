//! The dialog that makes and changes mocks.

use std::path::{Path, PathBuf};

use hudsucker::hyper::{
    HeaderMap, Method, StatusCode,
    header::{CONTENT_TYPE, HeaderValue},
};
use rune::{El, FileDialogOptions, TextEdit, Tx, col, row};
use rune_kit::{
    Button, Field, Kit, MenuEntry, MenuItem, Select, SelectAppearance, SelectOption, SelectState,
    Switch, TextInput, glyphs,
};

use crate::{
    app::Peekwire,
    exchanges::{
        body_text::{body_text, fields_text, header_fields},
        table::{Exchange, Outcome},
    },
    proxy::{Mock, MockBody},
    saved::{mock_groups::gather, mocks::parse_headers},
    ui::{menu::action_item, requests::response_text},
};

use super::form::{EditorDialog, Fields, MessageForm};

/// The types of the files that mocks are most often made of, by their ending.
const FILE_TYPES: [(&str, &str); 13] = [
    ("css", "text/css"),
    ("gif", "image/gif"),
    ("htm", "text/html"),
    ("html", "text/html"),
    ("jpeg", "image/jpeg"),
    ("jpg", "image/jpeg"),
    ("json", "application/json"),
    ("pdf", "application/pdf"),
    ("png", "image/png"),
    ("svg", "image/svg+xml"),
    ("txt", "text/plain"),
    ("webp", "image/webp"),
    ("xml", "application/xml"),
];

#[derive(Default)]
pub struct MockEditor {
    pub is_open: bool,
    /// The mock that is changed, as it was. Its place in the list can change meanwhile. `None`
    /// makes a new one.
    original: Option<Mock>,
    name: TextEdit,
    group: TextEdit,
    app: Option<String>,
    app_list: SelectState,
    form: MessageForm,
    /// Where the body comes from, if not from the form.
    file: Option<PathBuf>,
    hangs: bool,
}

impl MockEditor {
    fn new(mock: &Mock) -> Self {
        let (body, file) = match &mock.body {
            MockBody::Text(text) => (text.as_str(), None),
            MockBody::File(path) => ("", Some(path.clone())),
        };
        let mut editor = Self {
            is_open: true,
            original: None,
            name: TextEdit::new(&mock.name),
            group: TextEdit::new(&mock.group),
            app: mock.app.clone(),
            app_list: SelectState::default(),
            file: None,
            hangs: mock.hangs,
            form: MessageForm {
                method: mock.method.clone(),
                url: TextEdit::new(&mock.url),
                status: TextEdit::new(mock.status.as_str()),
                headers: TextEdit::new(fields_text(&header_fields(&mock.headers))),
                body: TextEdit::new(body),
                ..MessageForm::default()
            },
        };
        editor.set_file(file);
        editor
    }

    /// Has the body come from `file`, or from the form without one.
    fn set_file(&mut self, file: Option<PathBuf>) {
        self.form.body_note = file
            .as_ref()
            .map(|it| format!("Read from {} for every request", it.display()));
        self.file = file;
    }

    /// Takes `file` for the body and names its type.
    fn choose_file(&mut self, file: PathBuf) {
        if let Some(kind) = file_type(&file)
            && let Ok(mut headers) = parse_headers(&self.form.headers.text)
        {
            headers.insert(CONTENT_TYPE, HeaderValue::from_static(kind));
            self.form.headers = TextEdit::new(fields_text(&header_fields(&headers)));
        }
        self.form.body_hint = None;
        self.set_file(Some(file));
    }

    /// What the fields say, or `None` while one of them makes no sense.
    fn mock(&self) -> Option<Mock> {
        let form = &self.form;
        let group = self.group.text.trim().to_string();
        // Another group has other scenarios.
        let original = self.original.as_ref().filter(|it| it.group == group);
        Some(Mock {
            is_on: self.original.as_ref().is_none_or(|it| it.is_on),
            name: self.name.text.trim().to_string(),
            scenarios: original.map_or_else(Vec::new, |it| it.scenarios.clone()),
            group,
            app: self.app.clone(),
            method: form.method.clone(),
            url: form.address()?.to_string(),
            status: form.status()?,
            headers: parse_headers(&form.headers.text).ok()?,
            body: match &self.file {
                Some(file) => MockBody::File(file.clone()),
                None => MockBody::Text(form.body.text.clone()),
            },
            hangs: self.hangs,
        })
    }
}

impl Peekwire {
    /// Starts a mock for `url` with an empty JSON response.
    pub fn new_mock(&mut self, url: String) {
        let mock = blank_mock(Method::GET, url);
        self.mock_editor = MockEditor::new(&mock);
    }

    /// Answers requests like the selected one in this way from now on.
    fn quick_mock(&mut self, preset: MockPreset) {
        let Some((_, exchange)) = self.selected() else {
            return;
        };
        let mock = preset.mock(exchange);
        self.update_mocks(|mocks| {
            // Goes to the front again instead of being there twice.
            mocks.retain(|it| {
                (&it.name, &it.method, &it.url) != (&mock.name, &mock.method, &mock.url)
            });
            mocks.insert(0, mock);
        });
    }

    /// Opens the mock for exactly this request, or starts one from what the server answered.
    pub fn mock_exchange(&mut self, id: &str) {
        let Some(exchange) = self.exchanges.find(id) else {
            return;
        };
        let (mock, loses_body) = (recorded_mock(exchange), loses_body(exchange));
        let is_same = |it: &Mock| it.method == mock.method && it.url == mock.url;
        let index = self.mocks.list().iter().position(is_same);
        match index {
            Some(index) => self.edit_mock(index),
            None => {
                self.mock_editor = MockEditor::new(&mock);
                self.mock_editor.form.body_hint = loses_body.then_some(
                    "Empty, because the response's body is not text or was not recorded.",
                );
            }
        }
    }

    pub fn edit_mock(&mut self, index: usize) {
        let mock = self.mocks.list()[index].clone();
        self.mock_editor = MockEditor {
            original: Some(mock.clone()),
            ..MockEditor::new(&mock)
        };
    }

    pub fn save_mock(&mut self) {
        let Some(mock) = self.mock_editor.mock() else {
            return;
        };
        let original = self.mock_editor.original.take();
        self.update_mocks(|mocks| {
            let is_original = |it: &Mock| {
                original.as_ref().is_some_and(|original| {
                    // Claude can switch it while it is edited.
                    let is_on = it.is_on;
                    *it == Mock {
                        is_on,
                        ..original.clone()
                    }
                })
            };
            match mocks.iter().position(is_original) {
                Some(index) => {
                    let is_on = mocks[index].is_on;
                    mocks[index] = Mock { is_on, ..mock };
                }
                // The first one that fits a request answers it, so the newest wins.
                None => mocks.insert(0, mock),
            }
        });
        self.close_mock_editor();
    }

    /// Changes the mocks. Each group stays together.
    pub fn update_mocks(&self, change: impl FnOnce(&mut Vec<Mock>)) {
        self.mocks.update(|mocks| {
            change(mocks);
            gather(mocks);
        });
    }

    /// Asks for the file that the body of the mock comes from.
    fn choose_mock_file(&mut self, tx: &mut Tx) {
        tx.open_file(FileDialogOptions::new(), |state: &mut Self, answer, _| {
            match answer {
                // The dialog can have been closed by now.
                Ok(Some(path)) if state.mock_editor.is_open => {
                    state.mock_editor.choose_file(path);
                }
                Ok(_) => {}
                Err(error) => state.error = Some(format!("Could not choose a file: {}", error.0)),
            }
        });
    }

    fn close_mock_editor(&mut self) {
        self.mock_editor = MockEditor::default();
    }
}

pub fn blank_mock(method: Method, url: String) -> Mock {
    let json = HeaderValue::from_static("application/json");
    Mock {
        headers: HeaderMap::from_iter([(CONTENT_TYPE, json)]),
        ..Mock::new(method, url)
    }
}

fn file_type(file: &Path) -> Option<&'static str> {
    let ending = file.extension()?.to_str()?.to_ascii_lowercase();
    let known = FILE_TYPES.iter().find(|it| it.0 == ending);
    known.map(|it| it.1)
}

/// Whether the response had a body that a mock cannot take over.
fn loses_body(exchange: &Exchange) -> bool {
    let Outcome::Response { message, .. } = &exchange.outcome else {
        return false;
    };
    let is_empty = message.body.as_ref().is_some_and(|body| body.is_empty());
    !is_empty && response_text(exchange).is_none()
}

fn recorded_mock(exchange: &Exchange) -> Mock {
    let mut mock = blank_mock(exchange.method.clone(), exchange.url_without_query());
    if let Outcome::Response {
        status, message, ..
    } = &exchange.outcome
    {
        mock.status = *status;
        mock.headers = message.headers.clone();
        for name in Mock::TRANSFER_HEADERS {
            mock.headers.remove(name);
        }
        let body = response_text(exchange).map(|text| body_text(text.as_bytes()).text);
        mock.body = MockBody::Text(body.unwrap_or_default());
    }
    mock
}

/// A ready-made answer for the failures that are tested most.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MockPreset {
    Unauthorized,
    ServerError,
    EmptyList,
    Timeout,
}

impl MockPreset {
    pub const ALL: [Self; 4] = [
        Self::Unauthorized,
        Self::ServerError,
        Self::EmptyList,
        Self::Timeout,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Unauthorized => "Unauthorized",
            Self::ServerError => "Server Error",
            Self::EmptyList => "Empty List",
            Self::Timeout => "Timeout",
        }
    }

    /// What it answers, for the menu.
    fn answer(self) -> &'static str {
        match self {
            Self::Unauthorized => "401",
            Self::ServerError => "500",
            Self::EmptyList => "[]",
            Self::Timeout => "No answer",
        }
    }

    /// The mock that gives this answer to requests like `exchange`.
    fn mock(self, exchange: &Exchange) -> Mock {
        let (status, body) = match self {
            Self::Unauthorized => (StatusCode::UNAUTHORIZED, r#"{"error": "unauthorized"}"#),
            Self::ServerError => (
                StatusCode::INTERNAL_SERVER_ERROR,
                r#"{"error": "server_error"}"#,
            ),
            Self::EmptyList => (StatusCode::OK, "[]"),
            Self::Timeout => (StatusCode::OK, ""),
        };
        Mock {
            name: self.label().to_string(),
            status,
            body: MockBody::Text(body.to_string()),
            hangs: self == Self::Timeout,
            ..blank_mock(exchange.method.clone(), exchange.url_without_query())
        }
    }
}

/// The item that answers the selected request from now on, without a detour over the editor.
pub fn quick_mock_item(state: &Peekwire) -> MenuItem {
    let presets = MockPreset::ALL.map(|preset| {
        let item = action_item(preset.label(), move |state, _| state.quick_mock(preset));
        MenuEntry::item(item.shortcut(preset.answer()))
    });
    MenuItem::new("Quick Mock")
        .icon(&glyphs::SPARKLE)
        .submenu(presets.into(), state.shows_quick_mocks)
        .on_submenu(|state: &mut Peekwire, opens| state.shows_quick_mocks = opens)
}

pub fn mock_dialog(state: &Peekwire, kit: &Kit, overlays: &mut Vec<El>) {
    let editor = &state.mock_editor;
    let mut lists = Vec::new();
    let fields = Fields::new(
        "mock",
        &editor.form,
        |state| &mut state.mock_editor.form,
        kit,
    );
    let name = TextInput::new(&editor.name)
        .label("Name")
        .placeholder("Optional")
        .width(None)
        .on_edit(|state: &mut Peekwire| &mut state.mock_editor.name)
        .build(kit)
        .key("mock-name");
    let group = TextInput::new(&editor.group)
        .label("Group")
        .placeholder("None")
        .width(None)
        .on_edit(|state: &mut Peekwire| &mut state.mock_editor.group)
        .build(kit)
        .key("mock-group");
    let app = app_choice(state, kit, &mut lists);
    let third = |label: &str, control: El| {
        let field = Field::new().label(label).control(control).build(kit);
        field.w(0.).grow(1.).min_w(0.)
    };
    let hangs_label = "Never answer, so that the request times out";
    let hangs = Switch::new(editor.hangs)
        .label(hangs_label)
        .hide_label()
        .on_toggle(|state: &mut Peekwire| state.mock_editor.hangs = !state.mock_editor.hangs)
        .build(kit)
        .key("mock-hangs");
    let mut content = col()
        .w_full()
        .gap(12.)
        .child(
            row()
                .w_full()
                .items_start()
                .gap(8.)
                .child(third("Name", name))
                .child(third("Group", group))
                .child(third("App", app)),
        )
        .child(
            fields
                .method_and_address(&mut lists)
                .children((!editor.hangs).then(|| fields.status())),
        );
    if !editor.hangs {
        content = content.child(fields.headers()).child(
            col()
                .w_full()
                .gap(8.)
                .child(fields.body())
                .child(file_buttons(editor, kit)),
        );
    }
    let content = content.child(Field::new().label(hangs_label).control(hangs).build(kit));
    EditorDialog {
        key: "mock",
        title: match editor.original {
            Some(_) => "Edit Mock",
            None => "New Mock",
        },
        is_open: editor.is_open,
        can_save: editor.mock().is_some(),
        save: Peekwire::save_mock,
        close: Peekwire::close_mock_editor,
    }
    .build(content, lists, kit, overlays);
}

/// The apps to choose from: those with requests, and the one that the mock has now.
fn app_choice(state: &Peekwire, kit: &Kit, lists: &mut Vec<El>) -> El {
    let editor = &state.mock_editor;
    let mut apps: Vec<_> = state.exchanges.apps().keys().collect();
    apps.extend(
        editor
            .app
            .iter()
            .filter(|it| !apps.contains(it))
            .collect::<Vec<_>>(),
    );
    let any = SelectOption::new("", "Any app");
    let options = [any]
        .into_iter()
        .chain(apps.into_iter().map(|it| SelectOption::new(it, it)));
    Select::options("mock-app", options)
        .label("App")
        .appearance(SelectAppearance::Field)
        .fill()
        .current(Some(editor.app.as_deref().unwrap_or_default()))
        .open_state(&editor.app_list, |state: &mut Peekwire| {
            &mut state.mock_editor.app_list
        })
        .on_choose(|state: &mut Peekwire, app, _| {
            state.mock_editor.app = (!app.is_empty()).then(|| app.to_string());
        })
        .build(kit, lists)
}

fn file_buttons(editor: &MockEditor, kit: &Kit) -> El {
    let choose = Button::new("Use a File…")
        .icon(&glyphs::FILE)
        .on_press(|state: &mut Peekwire, tx: &mut Tx| state.choose_mock_file(tx))
        .build(kit)
        .key("mock-file");
    let remove = editor.file.is_some().then(|| {
        Button::new("Type It Here")
            .on_press(|state: &mut Peekwire| state.mock_editor.set_file(None))
            .build(kit)
            .key("mock-no-file")
    });
    row().gap(8.).child(choose).children(remove)
}

#[cfg(test)]
mod tests {
    use std::{
        sync::Arc,
        time::{Duration, SystemTime},
    };

    use hudsucker::hyper::{Uri, body::Bytes};
    use rune::image::ImageCache;

    use super::*;
    use crate::proxy::{Client, Event, Message};

    #[test]
    fn says_when_a_response_has_a_body_that_a_mock_cannot_have() {
        let loses = |body: Option<&'static [u8]>| {
            let message = Message {
                headers: HeaderMap::new(),
                body: body.map(Bytes::from_static),
                is_arriving: false,
            };
            loses_body(&Exchange {
                id: 0,
                app: "Shop".into(),
                device: "A-1".into(),
                started: SystemTime::now(),
                method: Method::GET,
                uri: Uri::from_static("https://example.com/logo.png"),
                request: message.clone(),
                is_mocked: false,
                sent_to: None,
                messages: Default::default(),
                outcome: Outcome::Response {
                    status: StatusCode::OK,
                    message,
                    elapsed: Duration::ZERO,
                },
            })
        };

        assert!(loses(Some(b"\x89PNG")));
        assert!(loses(None));
        assert!(!loses(Some(b"")));
        assert!(!loses(Some(b"{}")));
    }

    fn state(url: &'static str) -> Peekwire {
        let mut state = Peekwire::new(
            String::new(),
            None,
            Default::default(),
            Default::default(),
            Default::default(),
            ImageCache::new(Arc::new(|| {})),
        );
        state.handle_event(Event::Request {
            id: 0,
            client: Client {
                app: "Shop".into(),
                device: "A-1".into(),
                is_emulator: false,
            },
            method: Method::GET,
            uri: Uri::from_static(url),
            message: Message {
                headers: HeaderMap::new(),
                body: Some(Bytes::new()),
                is_arriving: false,
            },
        });
        state.table.select("0".to_string());
        state.refresh_detail();
        state
    }

    #[test]
    fn a_quick_mock_answers_right_away_and_is_there_once() {
        let mut state = state("https://example.com/users?page=2");

        state.quick_mock(MockPreset::ServerError);
        state.quick_mock(MockPreset::Timeout);
        state.quick_mock(MockPreset::ServerError);

        let mocks = state.mocks.list();
        assert_eq!(mocks.len(), 2);
        assert_eq!(mocks[0].status, StatusCode::INTERNAL_SERVER_ERROR);
        assert!(mocks[1].hangs);
        let uri = Uri::from_static("https://example.com/users");
        assert!(mocks[0].answers("Shop", &Method::GET, &uri));
    }

    #[test]
    fn saves_the_mock_that_was_opened_even_if_the_list_changed() {
        let mut state = state("https://example.com/users");
        let mock = |name: &str, scenarios: &[&str]| Mock {
            name: name.into(),
            group: "Shop".into(),
            scenarios: scenarios.iter().map(|it| it.to_string()).collect(),
            ..blank_mock(Method::GET, "*".into())
        };
        state.update_mocks(|mocks| mocks.push(mock("first", &["Guest"])));
        state.edit_mock(0);
        state.update_mocks(|mocks| {
            mocks[0].is_on = false;
            mocks.insert(0, mock("second", &[]));
        });

        state.mock_editor.name = TextEdit::new("renamed");
        state.save_mock();

        let mocks = state.mocks.list();
        let names: Vec<_> = mocks.iter().map(|it| it.name.as_str()).collect();
        assert_eq!(names, ["second", "renamed"]);
        assert_eq!(mocks[1].scenarios, ["Guest"]);
        assert!(!mocks[1].is_on);
    }

    #[test]
    fn a_file_brings_its_type() {
        let mut editor = MockEditor::new(&blank_mock(Method::GET, "*".into()));

        editor.choose_file("/tmp/Avatar.PNG".into());
        let mock = editor.mock().unwrap();
        assert_eq!(mock.headers[CONTENT_TYPE], "image/png");
        assert_eq!(mock.body, MockBody::File("/tmp/Avatar.PNG".into()));

        editor.set_file(None);
        let mock = editor.mock().unwrap();
        assert_eq!(mock.body, MockBody::Text(String::new()));
    }
}
