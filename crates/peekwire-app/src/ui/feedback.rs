//! The page of the settings for reporting a problem or an idea on GitHub.

use std::process::Command;

use rune::{El, TextEdit, Tx, col, row, text};
use rune_kit::{Button, Field, Kit, TextArea, TextInput};

use crate::{
    app::{Peekwire, accented},
    updates::{REPOSITORY_PAGE, VERSION},
};

use super::dialogs::android_setup::paragraph;

/// GitHub fails on longer links, at the latest on one of 7000 characters.
const MAX_LINK: usize = 6000;

/// What the user is writing. It outlives the window, so that closing that loses nothing.
#[derive(Default)]
pub struct Feedback {
    title: TextEdit,
    message: TextEdit,
}

impl Peekwire {
    /// Opens the message as a new issue on GitHub, where the user can still change it and send it.
    fn write_issue(&mut self, tx: &mut Tx) {
        let feedback = &self.feedback;
        let url = issue_url(&feedback.title.text, &feedback.message.text, &versions());
        self.error = if url.len() > MAX_LINK {
            Some(
                "The message is too long for a link. Shorten it here and add the rest on GitHub."
                    .to_string(),
            )
        } else {
            let opened = tx.open_url(&url);
            opened
                .err()
                .map(|error| format!("Could not open GitHub: {error}"))
        };
    }
}

/// What helps to understand a problem.
fn versions() -> String {
    let macos = Command::new("/usr/bin/sw_vers")
        .arg("-productVersion")
        .output();
    let macos = macos.map(|it| String::from_utf8_lossy(&it.stdout).trim().to_string());
    match macos {
        Ok(macos) if !macos.is_empty() => format!("Peekwire {VERSION}, macOS {macos}"),
        _ => format!("Peekwire {VERSION}"),
    }
}

/// The form for a new issue with everything filled in.
fn issue_url(title: &str, message: &str, versions: &str) -> String {
    let body = format!("{}\n\n{versions}", message.trim());
    format!(
        "{REPOSITORY_PAGE}/issues/new?title={}&body={}",
        encode(title.trim()),
        encode(&body)
    )
}

fn encode(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                char::from(byte).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

pub fn form(state: &Peekwire, kit: &Kit) -> El {
    let title = TextInput::new(&state.feedback.title)
        .label("Title")
        .width(None)
        .on_edit(|state: &mut Peekwire| &mut state.feedback.title)
        .build(kit)
        .key("feedback-title");
    let message = TextArea::new(&state.feedback.message)
        .label("Message")
        .width(None)
        .auto_grow(6, 14)
        .return_inserts_newline(true)
        .on_edit(|state: &mut Peekwire| &mut state.feedback.message)
        .build(kit)
        .key("feedback-message");
    let is_empty = state.feedback.message.text.trim().is_empty();
    let write = accented(Button::new("Continue on GitHub"), kit)
        .disabled(is_empty)
        .on_press(Peekwire::write_issue)
        .build(kit)
        .key("feedback-write");
    let heading = text("Report a problem or share an idea")
        .font(kit.ty.ui_medium)
        .color(kit.c.text_base);
    let explanation = paragraph(
        "Write your message here, then submit it on GitHub. You need a GitHub account. Your \
         Peekwire and macOS versions are added automatically. Everyone can read it, so do not \
         include passwords, tokens or private addresses.",
        kit,
    );
    col()
        .w_full()
        .gap(14.)
        .child(col().w_full().gap(6.).child(heading).child(explanation))
        .child(Field::new().label("Title").control(title).build(kit))
        .child(Field::new().label("Message").control(message).build(kit))
        .child(row().w_full().justify_end().child(write))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_in_the_issue() {
        let url = issue_url(
            " Çöktü & kapandı ",
            "Bir\nİki?",
            "Peekwire 1.0.0, macOS 27.3",
        );

        let (page, rest) = url.split_once('?').unwrap();
        assert_eq!(page, format!("{REPOSITORY_PAGE}/issues/new"));
        let (title, body) = rest.split_once('&').unwrap();
        assert_eq!(title, "title=%C3%87%C3%B6kt%C3%BC%20%26%20kapand%C4%B1");
        let versions = "Peekwire%201.0.0%2C%20macOS%2027.3";
        assert_eq!(body, format!("body=Bir%0A%C4%B0ki%3F%0A%0A{versions}"));
    }

    #[test]
    fn knows_the_versions() {
        let versions = versions();

        assert!(versions.starts_with(&format!("Peekwire {VERSION}, macOS ")));
        assert!(versions.ends_with(|it: char| it.is_ascii_digit()));
    }
}
