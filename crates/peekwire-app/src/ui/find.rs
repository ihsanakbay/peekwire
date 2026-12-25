//! Finding text in what the detail pane shows.

use std::ops::Range;

use rune::{El, Key, TextHighlight, Tx, row, text};
use rune_kit::{IconButton, Kit, glyphs, search::Fold};

use crate::app::Peekwire;

use super::{
    detail::INSET,
    toolbar::{capsule, search_input},
};

/// The search field of the detail pane.
pub const FIND_KEY: &str = "find";
const ACTIVE_KEY: &str = "active-match";
/// How many matches before and after the active one are coloured. Large bodies can have so many
/// that all of them would slow the window down.
const COLOURED: usize = 500;

/// Where the text was found.
struct Match {
    /// The index of the text among the ones that were searched.
    part: usize,
    range: Range<usize>,
}

/// The matches in the shown texts, one of which the user is at.
#[derive(Default)]
pub struct Matches {
    all: Vec<Match>,
    active: usize,
}

impl Matches {
    pub fn new<'a>(parts: impl IntoIterator<Item = &'a str>, query: &str) -> Self {
        let find = |(part, text)| {
            let ranges = Fold::default().find(text, query);
            ranges.into_iter().map(move |range| Match { part, range })
        };
        Self {
            all: parts.into_iter().enumerate().flat_map(find).collect(),
            active: 0,
        }
    }

    /// Goes to the next or the previous match, and from the last one to the first.
    pub fn step(&mut self, forward: bool) {
        let len = self.all.len();
        if len > 0 {
            self.active = (self.active + if forward { 1 } else { len - 1 }) % len;
        }
    }

    /// Goes to the match that `previous` was at.
    pub fn follow(&mut self, previous: &Self) {
        self.active = previous.active.min(self.all.len().saturating_sub(1));
    }

    /// The active match's text and its place in it.
    pub fn active(&self) -> Option<(usize, &Range<usize>)> {
        self.all.get(self.active).map(|it| (it.part, &it.range))
    }

    pub fn highlights(&self, part: usize, kit: &Kit) -> Vec<TextHighlight> {
        let first = self.active.saturating_sub(COLOURED);
        self.all
            .iter()
            .enumerate()
            .skip(first)
            .take(2 * COLOURED)
            .filter(|(_, it)| it.part == part)
            .map(|(index, it)| {
                let is_active = index == self.active;
                let highlight = kit.find_highlight(it.range.clone(), is_active);
                if is_active {
                    highlight.key(ACTIVE_KEY)
                } else {
                    highlight
                }
            })
            .collect()
    }

    /// Which match is the active one, as `3/12`.
    fn position(&self) -> String {
        let number = (self.active + 1).min(self.all.len());
        format!("{number}/{}", self.all.len())
    }
}

/// Scrolls to the active match.
pub fn reveal_match(state: &Peekwire, tx: &mut Tx) {
    if let Some(detail) = &state.detail
        && detail.matches.active().is_some()
    {
        tx.scroll_center_highlight_unless_visible_in(
            detail.scroll_key(),
            detail.match_key(),
            ACTIVE_KEY,
        );
    }
}

/// The search field for what the detail pane shows of `place`, and the buttons that go from match
/// to match.
pub fn find_bar(state: &Peekwire, place: &str, matches: &Matches, kit: &Kit) -> El {
    let has_matches = !matches.all.is_empty();
    let step_button = |icon, label: &str, forward| {
        IconButton::new(icon)
            .help(label)
            .disabled(!has_matches)
            .on_press(move |state: &mut Peekwire, tx: &mut Tx| state.step_match(forward, tx))
            .build(kit)
            .key(if forward {
                "next-match"
            } else {
                "previous-match"
            })
    };
    let mut input = search_input(
        &state.find,
        "Find in this text",
        &format!("Find in {place}"),
        |state| &mut state.find,
        Peekwire::find_matches,
        |state, event, tx| {
            let steps = event.key == Key::Enter;
            if steps {
                state.step_match(!event.mods.shift, tx);
            }
            steps
        },
    );
    if !state.find.text.is_empty() {
        let color = if has_matches {
            kit.c.text_muted
        } else {
            kit.c.danger.fg
        };
        let position = text(matches.position())
            .font(kit.ty.text_small)
            .color(color);
        input = input.trailing(position.key("match-position").role("status"));
    }
    row()
        .w_full()
        .items_center()
        .gap(4.)
        .px(INSET)
        .pb(12.)
        .child(
            capsule(input.width(None).build(kit), kit)
                .key(FIND_KEY)
                .grow(1.)
                .min_w(0.),
        )
        .child(step_button(&glyphs::CHEVRON_UP, "Previous Match", false))
        .child(step_button(&glyphs::CHEVRON_DOWN, "Next Match", true))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_text_in_any_case_and_goes_around() {
        let mut matches = Matches::new(["Name", "none", "a name, a NAME"], "name");

        assert_eq!(matches.position(), "1/3");
        assert_eq!(matches.active(), Some((0, &(0..4))));
        matches.step(true);
        assert_eq!(matches.active(), Some((2, &(2..6))));
        matches.step(true);
        matches.step(true);
        assert_eq!(matches.position(), "1/3");
        matches.step(false);
        assert_eq!(matches.active(), Some((2, &(10..14))));
    }

    #[test]
    fn finds_nothing_without_a_query() {
        let mut matches = Matches::new(["text"], "");

        matches.step(true);
        assert_eq!(matches.active(), None);
        assert_eq!(matches.position(), "0/0");
    }
}
