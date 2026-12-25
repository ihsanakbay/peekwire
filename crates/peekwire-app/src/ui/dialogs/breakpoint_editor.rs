//! The dialog that makes and changes breakpoints.

use hudsucker::hyper::Method;
use rune::{El, TextEdit, col};
use rune_kit::{Field, Kit, SegmentedControl};

use crate::{
    app::Peekwire,
    proxy::{Breakpoint, StopsAt},
};

use super::form::{EditorDialog, Fields, MessageForm};

const STAGES: [StopsAt; 3] = [StopsAt::Request, StopsAt::Response, StopsAt::Both];

#[derive(Default)]
pub struct BreakpointEditor {
    pub is_open: bool,
    /// The place in the list of the breakpoint that is changed. `None` makes a new one.
    index: Option<usize>,
    is_on: bool,
    form: MessageForm,
    stops_at: StopsAt,
}

impl BreakpointEditor {
    fn new(breakpoint: &Breakpoint, index: Option<usize>) -> Self {
        Self {
            is_open: true,
            index,
            is_on: breakpoint.is_on,
            form: MessageForm {
                method: breakpoint.method.clone(),
                url: TextEdit::new(&breakpoint.url),
                ..MessageForm::default()
            },
            stops_at: breakpoint.stops_at,
        }
    }

    /// What the fields say, or `None` while the address makes no sense.
    fn breakpoint(&self) -> Option<Breakpoint> {
        Some(Breakpoint {
            is_on: self.is_on,
            method: self.form.method.clone(),
            url: self.form.address()?.to_string(),
            stops_at: self.stops_at,
        })
    }
}

impl Peekwire {
    /// Starts a breakpoint for `url`.
    pub fn new_breakpoint(&mut self, method: Method, url: String) {
        let breakpoint = Breakpoint {
            is_on: true,
            method,
            url,
            stops_at: StopsAt::default(),
        };
        self.breakpoint_editor = BreakpointEditor::new(&breakpoint, None);
    }

    /// Opens the breakpoint for exactly this request, or starts one.
    pub fn break_on_exchange(&mut self, id: &str) {
        let Some(exchange) = self.exchanges.find(id) else {
            return;
        };
        let (method, url) = (exchange.method.clone(), exchange.url_without_query());
        let is_same = |it: &Breakpoint| it.method == method && it.url == url;
        let index = self.breakpoints.list().iter().position(is_same);
        match index {
            Some(index) => self.edit_breakpoint(index),
            None => self.new_breakpoint(method, url),
        }
    }

    pub fn edit_breakpoint(&mut self, index: usize) {
        let editor = BreakpointEditor::new(&self.breakpoints.list()[index], Some(index));
        self.breakpoint_editor = editor;
    }

    pub fn save_breakpoint(&mut self) {
        let Some(breakpoint) = self.breakpoint_editor.breakpoint() else {
            return;
        };
        let index = self.breakpoint_editor.index;
        self.breakpoints.update(|breakpoints| match index {
            Some(index) => breakpoints[index] = breakpoint,
            None => breakpoints.insert(0, breakpoint),
        });
        self.close_breakpoint_editor();
    }

    fn close_breakpoint_editor(&mut self) {
        self.breakpoint_editor = BreakpointEditor::default();
    }
}

pub fn breakpoint_dialog(state: &Peekwire, kit: &Kit, overlays: &mut Vec<El>) {
    let editor = &state.breakpoint_editor;
    let mut lists = Vec::new();
    let fields = Fields::new(
        "breakpoint",
        &editor.form,
        |state| &mut state.breakpoint_editor.form,
        kit,
    );
    let content = col()
        .w_full()
        .gap(12.)
        .child(fields.method_and_address(&mut lists))
        .child(stage_field(editor.stops_at, kit));
    EditorDialog {
        key: "breakpoint",
        title: match editor.index {
            Some(_) => "Edit Breakpoint",
            None => "New Breakpoint",
        },
        is_open: editor.is_open,
        can_save: editor.breakpoint().is_some(),
        save: Peekwire::save_breakpoint,
        close: Peekwire::close_breakpoint_editor,
    }
    .build(content, lists, kit, overlays);
}

fn stage_field(stops_at: StopsAt, kit: &Kit) -> El {
    let stages = SegmentedControl::new(
        &["Request", "Response", "Both"],
        STAGES.iter().position(|it| *it == stops_at),
    )
    .key("breakpoint-stage")
    .label("Stop at")
    .fit()
    .on_pick(|state: &mut Peekwire, index, _| {
        state.breakpoint_editor.stops_at = STAGES[index];
    })
    .build(kit);
    Field::new().label("Stop at").control(stages).build(kit)
}
