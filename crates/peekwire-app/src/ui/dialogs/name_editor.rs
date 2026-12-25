//! The small dialog that names scenarios and groups of mocks.

use rune::{El, TextEdit};
use rune_kit::{Field, Kit, TextInput};

use crate::{app::Peekwire, saved::mock_groups};

use super::form::EditorDialog;

/// What gets the name.
pub enum Named {
    /// A new scenario of this group.
    NewScenario(String),
    /// The scenario of a group.
    Scenario {
        group: String,
        name: String,
    },
    Group(String),
}

#[derive(Default)]
pub struct NameEditor {
    /// `None` while the dialog is closed.
    named: Option<Named>,
    name: TextEdit,
}

impl NameEditor {
    pub fn is_open(&self) -> bool {
        self.named.is_some()
    }
}

impl Peekwire {
    pub fn edit_name(&mut self, named: Named) {
        let name = match &named {
            Named::NewScenario(_) => "",
            Named::Scenario { name, .. } | Named::Group(name) => name,
        };
        self.name_editor = NameEditor {
            name: TextEdit::new(name),
            named: Some(named),
        };
    }

    pub fn save_name(&mut self) {
        let NameEditor { named, name } = &self.name_editor;
        let name = name.text.trim();
        if name.is_empty() {
            return;
        }
        match named {
            Some(Named::NewScenario(group)) => {
                self.update_mocks(|mocks| mock_groups::save_scenario(mocks, group, name));
            }
            Some(Named::Scenario { group, name: old }) => {
                self.update_mocks(|mocks| mock_groups::rename_scenario(mocks, group, old, name));
            }
            Some(Named::Group(group)) => {
                self.update_mocks(|mocks| mock_groups::rename_group(mocks, group, name));
            }
            None => {}
        }
        self.close_name_editor();
    }

    fn close_name_editor(&mut self) {
        self.name_editor = NameEditor::default();
    }
}

pub fn name_dialog(state: &Peekwire, kit: &Kit, overlays: &mut Vec<El>) {
    let editor = &state.name_editor;
    let (title, hint) = match &editor.named {
        Some(Named::NewScenario(_)) => (
            "New Scenario",
            Some("A scenario remembers which mocks in the group are on."),
        ),
        Some(Named::Group(_)) => ("Rename Group", None),
        _ => ("Rename Scenario", None),
    };
    let name = TextInput::new(&editor.name)
        .label("Name")
        .width(None)
        .on_edit(|state: &mut Peekwire| &mut state.name_editor.name)
        .build(kit)
        .key("name");
    let mut field = Field::new().label("Name").control(name);
    if let Some(hint) = hint {
        field = field.suffix(hint);
    }
    EditorDialog {
        key: "name",
        title,
        is_open: editor.is_open(),
        can_save: !editor.name.text.trim().is_empty(),
        save: Peekwire::save_name,
        close: Peekwire::close_name_editor,
    }
    .build(field.build(kit), Vec::new(), kit, overlays);
}
