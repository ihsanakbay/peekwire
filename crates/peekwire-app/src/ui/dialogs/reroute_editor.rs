//! The dialog that makes and changes reroutes.

use hudsucker::hyper::Uri;
use rune::{El, TextEdit, col};
use rune_kit::{Field, Kit, TextInput};

use crate::{app::Peekwire, proxy::Reroute};

use super::form::EditorDialog;

#[derive(Default)]
pub struct RerouteEditor {
    pub is_open: bool,
    /// The place in the list of the reroute that is changed. `None` makes a new one.
    index: Option<usize>,
    is_on: bool,
    from: TextEdit,
    to: TextEdit,
}

impl RerouteEditor {
    fn new(reroute: &Reroute, index: Option<usize>) -> Self {
        Self {
            is_open: true,
            index,
            is_on: reroute.is_on,
            from: TextEdit::new(&reroute.from),
            to: TextEdit::new(&reroute.to),
        }
    }

    /// What the fields say, or `None` while they make no sense.
    fn reroute(&self) -> Option<Reroute> {
        Some(Reroute {
            is_on: self.is_on,
            from: start_of_address(&self.from.text)?,
            to: start_of_address(&self.to.text)?,
        })
    }
}

/// The scheme, the server and maybe the start of the path, which is what a reroute compares.
fn start_of_address(text: &str) -> Option<String> {
    let text = text.trim();
    let uri: Uri = text.parse().ok()?;
    let is_web = matches!(uri.scheme_str(), Some("http" | "https"));
    let has_host = uri.host().is_some_and(|host| !host.is_empty());
    let is_start = uri.query().is_none() && !text.contains(['*', '#']);
    (is_web && has_host && is_start).then(|| text.to_string())
}

impl Peekwire {
    /// Starts a reroute of everything that begins with `from`.
    pub fn new_reroute(&mut self, from: String) {
        let reroute = Reroute {
            is_on: true,
            from,
            to: String::new(),
        };
        self.reroute_editor = RerouteEditor::new(&reroute, None);
    }

    /// Opens the reroute that this request falls under, or starts one for its server.
    pub fn reroute_exchange(&mut self, id: &str) {
        let Some(exchange) = self.exchanges.find(id) else {
            return;
        };
        let origin = exchange.origin();
        let reroutes = self.reroutes.list();
        let index = reroutes
            .iter()
            .position(|it| it.target(&exchange.uri).is_some());
        drop(reroutes);
        match index {
            Some(index) => self.edit_reroute(index),
            None => self.new_reroute(origin),
        }
    }

    pub fn edit_reroute(&mut self, index: usize) {
        let editor = RerouteEditor::new(&self.reroutes.list()[index], Some(index));
        self.reroute_editor = editor;
    }

    pub fn save_reroute(&mut self) {
        let Some(reroute) = self.reroute_editor.reroute() else {
            return;
        };
        let index = self.reroute_editor.index;
        self.reroutes.update(|reroutes| match index {
            Some(index) => reroutes[index] = reroute,
            // The first one that fits a request counts, so the newest wins.
            None => reroutes.insert(0, reroute),
        });
        self.close_reroute_editor();
    }

    fn close_reroute_editor(&mut self) {
        self.reroute_editor = RerouteEditor::default();
    }
}

pub fn reroute_dialog(state: &Peekwire, kit: &Kit, overlays: &mut Vec<El>) {
    let editor = &state.reroute_editor;
    let from = address_field(
        "reroute-from",
        "Requests to",
        "https://api.example.com",
        &editor.from,
        |state| &mut state.reroute_editor.from,
        kit,
    );
    let to = address_field(
        "reroute-to",
        "Go to",
        "https://staging.example.com",
        &editor.to,
        |state| &mut state.reroute_editor.to,
        kit,
    );
    EditorDialog {
        key: "reroute",
        title: match editor.index {
            Some(_) => "Edit Reroute",
            None => "New Reroute",
        },
        is_open: editor.is_open,
        can_save: editor.reroute().is_some(),
        save: Peekwire::save_reroute,
        close: Peekwire::close_reroute_editor,
    }
    .build(
        col().w_full().gap(12.).child(from.build(kit)).child(
            to.suffix("The rest of the path and the query stay the same.")
                .build(kit),
        ),
        Vec::new(),
        kit,
        overlays,
    );
}

fn address_field(
    key: &'static str,
    label: &str,
    placeholder: &str,
    edit: &TextEdit,
    get: fn(&mut Peekwire) -> &mut TextEdit,
    kit: &Kit,
) -> Field {
    let is_wrong = !edit.text.is_empty() && start_of_address(&edit.text).is_none();
    let error = is_wrong.then_some("Start with https:// or http://, without * and ?");
    let input = TextInput::new(edit)
        .label(label)
        .placeholder(placeholder)
        .width(None)
        .invalid(is_wrong)
        .on_edit(get)
        .build(kit)
        .key(key);
    Field::new().label(label).control(input).error_opt(error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_only_the_start_of_an_address() {
        for start in ["https://example.com", " http://localhost:3000/api/ "] {
            assert_eq!(start_of_address(start).as_deref(), Some(start.trim()));
        }
        for other in [
            "",
            "example.com",
            "https://",
            "https://a.com/*",
            "https://a.com?b=1",
        ] {
            assert_eq!(start_of_address(other), None, "{other}");
        }
    }
}
