//! The window that connects Claude Code.

use rune::{El, col, row, text};
use rune_kit::{Dialog, Kit, Switch};

use crate::app::{Change, Peekwire};

use super::android_setup::{code, paragraph, step};

impl Peekwire {
    pub fn open_claude_setup(&mut self) {
        self.shows_claude_setup = true;
    }

    /// Lets Claude Code in or shuts it out. [`Self::claude_command`] follows.
    pub fn toggle_claude(&mut self) {
        self.error = None;
        let connects = self.claude_command.is_none();
        self.ask_for(Change::ConnectClaude(connects));
    }
}

pub fn claude_setup_dialog(state: &Peekwire, kit: &Kit, overlays: &mut Vec<El>) {
    let label = "Let Claude Code connect";
    let switch = Switch::new(state.claude_command.is_some())
        .label(label)
        .hide_label()
        .disabled(state.changes.is_none())
        .on_toggle(Peekwire::toggle_claude)
        .build(kit)
        .key("claude-switch");
    let abilities = if state.settings.claude_only_reads {
        "Claude Code can then list the recorded requests and the mocks and look at them, but not \
         change anything. The settings let it make mocks too."
    } else {
        "Claude Code can then list the recorded requests, look at them, and make mocks and switch \
         them on and off. It does not ask you first. Its mocks are in the group “Claude” in the \
         sidebar, where one switch turns all of them off. The settings can limit it to reading."
    };
    let mut content = col()
        .w_full()
        .gap(20.)
        .child(paragraph(abilities, kit))
        .child(paragraph(
            "Peekwire hides cookies, passwords and tokens that it recognizes by their name. \
             Everything else that Claude Code looks at, such as names and addresses in a response, \
             is sent to Anthropic.",
            kit,
        ))
        .child(
            row()
                .w_full()
                .items_center()
                .gap(8.)
                .child(
                    text(label)
                        .font(kit.ty.ui_medium)
                        .color(kit.c.text_base)
                        .grow(1.),
                )
                .child(switch),
        );
    if let Some(command) = &state.claude_command {
        content = content.child(
            step(
                "Run this once in the Terminal",
                "Then start Claude Code again. The command has a token in it that only programs on \
                 this Mac can use. Do not share it. If Claude Code already knows another port of \
                 Peekwire, run claude mcp remove peekwire first.",
                kit,
            )
            .child(code(state, "copy-claude-command", command.clone(), kit)),
        );
    }
    let error = state.error.as_ref().map(|error| {
        text(error)
            .font(kit.ty.text_small)
            .color(kit.c.danger.fg)
            .wrap()
            .w_full()
    });
    Dialog::new("claude-setup", "Connect Claude Code")
        .open(state.shows_claude_setup)
        .width(560.)
        .fit()
        .body_padded(true)
        .body_scrollable(true)
        .child(content.children(error))
        .on_close(|state: &mut Peekwire| state.shows_claude_setup = false)
        .build(kit, overlays);
}
