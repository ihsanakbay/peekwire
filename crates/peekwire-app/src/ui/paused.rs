//! What the detail pane shows while a breakpoint holds back the selected request or its response.

use rune::{El, ScrollSpec, TextEdit, col, row, text};
use rune_kit::{Button, Kit, ScrollBar, ScrollBarStyle};

use crate::{
    app::{Peekwire, accented},
    exchanges::table::{Exchange, Outcome},
    proxy::{Decision, EditedRequest, EditedResponse, Paused},
    time::format_waiting,
    ui::dialogs::form::{Fields, MessageForm},
};

use super::detail::{CONTENT_KEY, Detail, INSET, Side};

/// Which side of the exchange waits for the user, if one does.
pub fn paused_side(exchange: &Exchange) -> Option<Side> {
    match &exchange.outcome {
        Outcome::Paused { paused, .. } => Some(match paused {
            Paused::Request(_) => Side::Request,
            Paused::Response { .. } => Side::Response,
        }),
        _ => None,
    }
}

/// The form of a paused exchange before any edits.
pub fn draft(exchange: &Exchange) -> Option<MessageForm> {
    let Outcome::Paused { paused, .. } = &exchange.outcome else {
        return None;
    };
    Some(match paused {
        Paused::Request(_) => MessageForm {
            method: exchange.method.clone(),
            url: TextEdit::new(exchange.url()),
            ..MessageForm::new(&exchange.request)
        },
        Paused::Response {
            status, message, ..
        } => MessageForm {
            status: TextEdit::new(status.as_str()),
            ..MessageForm::new(message)
        },
    })
}

fn edited_request(form: &MessageForm, original: &MessageForm) -> Option<EditedRequest> {
    Some(EditedRequest {
        method: form.method.clone(),
        uri: form.uri()?,
        message: form.message(original)?,
    })
}

fn edited_response(form: &MessageForm, original: &MessageForm) -> Option<EditedResponse> {
    Some(EditedResponse {
        status: form.status()?,
        message: form.message(original)?,
    })
}

impl Peekwire {
    /// Lets the selected exchange go on with what the user changed.
    fn continue_paused(&mut self) {
        let Some((id, original)) = self
            .selected()
            .and_then(|(_, exchange)| Some((exchange.id, draft(exchange)?)))
        else {
            return;
        };
        let form = self.drafts.remove(&id).unwrap_or_default();
        let paused = self.exchanges.resume(id);
        // Dropping the sender lets it go on just as it came, and so does a failed send, because
        // then the app has stopped waiting.
        if !form.is_same(&original) {
            match paused {
                Some(Paused::Request(sender)) => {
                    if let Some(edited) = edited_request(&form, &original) {
                        let _ = sender.send(Decision::Change(edited));
                    }
                }
                Some(Paused::Response { sender, .. }) => {
                    if let Some(edited) = edited_response(&form, &original) {
                        let _ = sender.send(Decision::Change(edited));
                    }
                }
                None => {}
            }
        }
        self.select_side(Side::Response);
    }

    /// Ends the selected exchange with an error.
    fn abort_paused(&mut self) {
        let Some(id) = self.selected().map(|(_, exchange)| exchange.id) else {
            return;
        };
        match self.exchanges.resume(id) {
            Some(Paused::Request(sender)) => drop(sender.send(Decision::Abort)),
            Some(Paused::Response { sender, .. }) => drop(sender.send(Decision::Abort)),
            None => {}
        }
        self.select_side(Side::Response);
    }
}

/// How long the exchange has been waiting, and the buttons that end that.
pub fn paused_bar(state: &Peekwire, exchange: &Exchange, side: Side, kit: &Kit) -> El {
    let is_valid = state.drafts.get(&exchange.id).is_some_and(|form| {
        form.message(form).is_some()
            && match side {
                Side::Request => form.uri().is_some(),
                Side::Response => form.status().is_some(),
            }
    });
    let waiting = exchange.waiting().map(format_waiting).unwrap_or_default();
    row()
        .w_full()
        .items_center()
        .gap(8.)
        .px(INSET)
        .pt(12.)
        .child(
            text(format!("Paused for {waiting}"))
                .font(kit.ty.text_small)
                .color(kit.c.warning.fg)
                .truncate()
                .grow(1.)
                .min_w(0.)
                .help("The app is waiting too. Most apps give up after 60 seconds."),
        )
        .child(
            Button::new("Abort")
                .help("End the request with an error")
                .on_press(Peekwire::abort_paused)
                .build(kit)
                .key("abort"),
        )
        .child(
            accented(Button::new("Continue"), kit)
                .help("Send it with your changes")
                .disabled(!is_valid)
                .on_press(Peekwire::continue_paused)
                .build(kit)
                .key("continue"),
        )
}

/// The fields of what is held back.
pub fn paused_form(
    state: &Peekwire,
    detail: &Detail,
    exchange: &Exchange,
    side: Side,
    kit: &Kit,
    overlays: &mut Vec<El>,
) -> El {
    let id = exchange.id;
    let Some(form) = state.drafts.get(&id) else {
        return col();
    };
    let fields = Fields::new(
        "paused",
        form,
        move |state| state.drafts.entry(id).or_default(),
        kit,
    )
    .matches(&detail.matches);
    let content = col().key(CONTENT_KEY).w_full().gap(12.).px(INSET).pb(12.);
    let content = match side {
        Side::Request => {
            let error = form
                .uri()
                .is_none()
                .then_some("Not an http:// or https:// address");
            content
                .child(fields.method(overlays))
                .child(fields.url("URL", error))
        }
        Side::Response => content.child(fields.status()),
    };
    col()
        // The next one starts at the top, with nothing focused.
        .key(detail.scroll_key())
        .scroll(ScrollSpec::default())
        .child(content.child(fields.headers()).child(fields.body()))
        .scroll_bar_styled(ScrollBarStyle::from_kit(kit))
}

#[cfg(test)]
mod tests {
    use hudsucker::hyper::{HeaderMap, body::Bytes};

    use super::*;
    use crate::proxy::Message;

    fn form(body: &'static [u8]) -> MessageForm {
        let headers = [("accept", "*/*"), ("content-length", "7")];
        MessageForm {
            url: TextEdit::new("https://example.com/users"),
            ..MessageForm::new(&Message {
                headers: headers
                    .iter()
                    .map(|(name, value)| (name.parse().unwrap(), value.parse().unwrap()))
                    .collect::<HeaderMap>(),
                body: Some(Bytes::from_static(body)),
                is_arriving: false,
            })
        }
    }

    #[test]
    fn sends_only_an_edited_body() {
        let original = form(br#"{"a":1}"#);
        let mut edited = form(br#"{"a":1}"#);
        assert!(edited.is_same(&original));

        edited.url = TextEdit::new("http://localhost:3000/users");
        let request = edited_request(&edited, &original).unwrap();
        assert_eq!(request.uri, "http://localhost:3000/users");
        assert_eq!(request.message.headers.len(), 1);
        assert_eq!(request.message.body, None);

        edited.body = TextEdit::new("{}");
        let request = edited_request(&edited, &original).unwrap();
        assert_eq!(request.message.body.unwrap(), "{}");
    }

    #[test]
    fn sends_nothing_that_makes_no_sense() {
        let original = form(b"");
        for url in ["", "/users", "example.com/users", "ftp://example.com/"] {
            let mut edited = form(b"");
            edited.url = TextEdit::new(url);
            assert!(edited_request(&edited, &original).is_none(), "{url}");
        }

        let mut edited = form(b"");
        edited.headers = TextEdit::new("no header");
        assert!(edited_request(&edited, &original).is_none());
        edited.status = TextEdit::new("200");
        assert!(edited_response(&edited, &original).is_none());
    }
}
