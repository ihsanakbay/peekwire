//! What can be done with the selected request, from its context menu, the toolbar and the menu bar.

use rune::{Icon, Tx};
use rune_kit::{CopyButton, IconButtonVariant, Kit, MenuItem, glyphs};

use crate::{
    app::Peekwire,
    exchanges::{
        curl::curl_command,
        table::{Exchange, Source},
    },
};

use super::{icons, menu::action_item, requests::response_text};

#[derive(Clone, Copy, PartialEq)]
pub enum RequestAction {
    CopyUrl,
    CopyCurl,
    CopyResponseBody,
    Mock,
    Breakpoint,
    SlowDown,
    Reroute,
    Compare,
    HideHost,
}

impl RequestAction {
    pub const ALL: [Self; 9] = [
        Self::CopyUrl,
        Self::CopyCurl,
        Self::CopyResponseBody,
        Self::Mock,
        Self::Breakpoint,
        Self::SlowDown,
        Self::Reroute,
        Self::Compare,
        Self::HideHost,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::CopyUrl => "copy-url",
            Self::CopyCurl => "copy-curl",
            Self::CopyResponseBody => "copy-response-body",
            Self::Mock => "mock-response",
            Self::Breakpoint => "set-breakpoint",
            Self::SlowDown => "slow-down",
            Self::Reroute => "reroute",
            Self::Compare => "compare",
            Self::HideHost => "hide-host",
        }
    }

    pub fn label(self, selected: Option<&Exchange>) -> String {
        match self {
            Self::CopyUrl => "Copy URL".to_string(),
            Self::CopyCurl => "Copy as cURL".to_string(),
            Self::CopyResponseBody => "Copy Response Body".to_string(),
            Self::Mock => "Mock Response…".to_string(),
            Self::Breakpoint => "Breakpoint…".to_string(),
            Self::SlowDown => "Slow Down…".to_string(),
            Self::Reroute => "Reroute…".to_string(),
            Self::Compare => "Compare…".to_string(),
            Self::HideHost => format!("Hide {}", selected.map_or("Domain", Exchange::host)),
        }
    }

    pub fn icon(self) -> &'static Icon {
        match self {
            Self::CopyUrl => &icons::LINK,
            Self::CopyCurl => &icons::TERMINAL,
            Self::CopyResponseBody => &glyphs::FILE_TEXT,
            Self::Mock => &icons::MOCK,
            Self::Breakpoint => &icons::BREAKPOINT,
            Self::SlowDown => &glyphs::CLOCK,
            Self::Reroute => &glyphs::ARROW_RIGHT,
            Self::Compare => &icons::COMPARE,
            Self::HideHost => &glyphs::EYE_OFF,
        }
    }

    /// Whether a request is selected that this can be done with.
    pub fn is_available(self, state: &Peekwire) -> bool {
        state
            .selected()
            .is_some_and(|(detail, _)| detail.allows(self))
            && (self != Self::Compare || state.can_compare())
    }

    pub fn menu_item(self, state: &Peekwire) -> MenuItem {
        let label = self.label(state.selected().map(|it| it.1));
        action_item(label, move |state, tx| self.run(state, tx))
            .icon(self.icon())
            .disabled(!self.is_available(state))
    }

    pub fn run(self, state: &mut Peekwire, tx: &mut Tx) {
        let Some((_, exchange)) = state.selected() else {
            return;
        };
        let text = match self {
            Self::CopyUrl => Some(exchange.url()),
            Self::CopyCurl => Some(curl_command(exchange)),
            Self::CopyResponseBody => response_text(exchange),
            Self::Mock => {
                let id = exchange.id.to_string();
                return state.mock_exchange(&id);
            }
            Self::Breakpoint => {
                let id = exchange.id.to_string();
                return state.break_on_exchange(&id);
            }
            Self::SlowDown => {
                let id = exchange.id.to_string();
                return state.slow_down_exchange(&id);
            }
            Self::Reroute => {
                let id = exchange.id.to_string();
                return state.reroute_exchange(&id);
            }
            Self::Compare => return state.open_comparison(),
            Self::HideHost => {
                let host = exchange.host().to_string();
                return state.hide(Source::Host(host));
            }
        };
        if let Some(text) = text {
            state.copy(self.key(), text, tx);
        }
    }
}

/// An icon button that turns into a check mark for a moment after [`Peekwire::copy`] copied for
/// `key`.
pub fn copy_button(
    state: &Peekwire,
    key: &'static str,
    label: &str,
    copy: impl Fn(&mut Peekwire, &mut Tx) + 'static,
    kit: &Kit,
) -> CopyButton {
    CopyButton::on_press_tx(copy)
        .icon_variant(IconButtonVariant::Neutral)
        .label(label)
        .help(label)
        .copied_help("Copied")
        .copied_color(kit.c.success.fg)
        .copied(state.has_copied(key))
}
