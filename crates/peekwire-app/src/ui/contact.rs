//! The page of the settings for writing to the people who make Peekwire.

use std::{env, path::PathBuf, sync::LazyLock};

use rune::{El, TextEdit, Tx, col, row};
use rune_kit::{Button, Field, Kit, TextArea, TextInput};

use crate::{
    app::{Peekwire, accented},
    updates::{REPOSITORY_PAGE, VERSION},
};

use super::{dialogs::android_setup::paragraph, settings::setting};

/// GitHub fails on longer links, at the latest on one of 7000 characters.
const MAX_LINK: usize = 6000;

/// The licenses of the packages in Peekwire. Only the app that is released has them.
static LICENSES: LazyLock<Option<PathBuf>> = LazyLock::new(|| {
    let program = env::current_exe().ok()?;
    let page = program.parent()?.with_file_name("Resources/licenses.html");
    page.exists().then_some(page)
});

/// What the user is writing. It outlives the window, so that closing that loses nothing.
#[derive(Default)]
pub struct Contact {
    title: TextEdit,
    message: TextEdit,
}

impl Peekwire {
    /// Opens the message as a new issue on GitHub, where the user can still change it and send it.
    fn write_issue(&mut self, tx: &mut Tx) {
        let url = issue_url(&self.contact.title.text, &self.contact.message.text);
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

    pub fn open_repository(&mut self, tx: &mut Tx) {
        self.error = None;
        if let Err(error) = tx.open_url(REPOSITORY_PAGE) {
            self.error = Some(format!("Could not open {REPOSITORY_PAGE}: {error}"));
        }
    }

    fn open_licenses(&mut self, tx: &mut Tx) {
        self.error = None;
        if let Some(page) = &*LICENSES
            && let Err(error) = tx.open_path(page)
        {
            self.error = Some(format!("Could not open the licenses: {error}"));
        }
    }
}

/// The form for a new issue with everything filled in, and with what helps to understand a problem.
fn issue_url(title: &str, message: &str) -> String {
    let body = format!("{}\n\nPeekwire {VERSION}", message.trim());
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

pub fn links(kit: &Kit) -> Vec<El> {
    let github = Button::new("Open GitHub")
        .on_press(Peekwire::open_repository)
        .build(kit)
        .key("settings-github");
    let mut rows = vec![setting(
        "Star Peekwire",
        Some("It helps others find it."),
        github,
        kit,
    )];
    if LICENSES.is_some() {
        let show = Button::new("Show")
            .on_press(Peekwire::open_licenses)
            .build(kit)
            .key("settings-licenses");
        rows.push(setting(
            "Licenses",
            Some("Of the software that Peekwire is made with."),
            show,
            kit,
        ));
    }
    rows
}

pub fn form(state: &Peekwire, kit: &Kit) -> El {
    let title = TextInput::new(&state.contact.title)
        .label("Title")
        .width(None)
        .on_edit(|state: &mut Peekwire| &mut state.contact.title)
        .build(kit)
        .key("contact-title");
    let message = TextArea::new(&state.contact.message)
        .label("Message")
        .width(None)
        .auto_grow(6, 14)
        .return_inserts_newline(true)
        .on_edit(|state: &mut Peekwire| &mut state.contact.message)
        .build(kit)
        .key("contact-message");
    let is_empty = state.contact.message.text.trim().is_empty();
    let write = accented(Button::new("Open GitHub Issue"), kit)
        .disabled(is_empty)
        .on_press(Peekwire::write_issue)
        .build(kit)
        .key("contact-write");
    col()
        .w_full()
        .gap(14.)
        .child(Field::new().label("Title").control(title).build(kit))
        .child(Field::new().label("Message").control(message).build(kit))
        .child(
            row()
                .w_full()
                .items_center()
                .gap(16.)
                .child(
                    paragraph(
                        "You send it from GitHub, with an account there. Everyone can read it, so leave \
                         out tokens, passwords and private addresses.",
                        kit,
                    )
                    .grow(1.)
                    .min_w(0.),
                )
                .child(write),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_in_the_issue() {
        let url = issue_url(" Çöktü & kapandı ", "Bir\nİki?");

        let (page, rest) = url.split_once('?').unwrap();
        assert_eq!(page, format!("{REPOSITORY_PAGE}/issues/new"));
        let (title, body) = rest.split_once('&').unwrap();
        assert_eq!(title, "title=%C3%87%C3%B6kt%C3%BC%20%26%20kapand%C4%B1");
        let signature = format!("%0A%0APeekwire%20{VERSION}");
        assert_eq!(body, format!("body=Bir%0A%C4%B0ki%3F{signature}"));
    }
}
