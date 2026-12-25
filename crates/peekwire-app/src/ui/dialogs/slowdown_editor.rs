//! The dialog that makes and changes slowdowns.

use std::time::Duration;

use rune::{El, TextEdit, col, row};
use rune_kit::{Field, Kit, SegmentedControl, Switch, TextInput};

use crate::{app::Peekwire, proxy::Slowdown};

use super::form::{EditorDialog, Fields, MessageForm};

/// Mobile networks with their delay in milliseconds, there and back together, and their speed in
/// kilobits per second. The numbers are the ones of Apple's Network Link Conditioner.
const NETWORKS: [(&str, u32, u32); 3] =
    [("Edge", 840, 240), ("3G", 200, 780), ("LTE", 115, 50_000)];
/// The delay of one that is not a network, in milliseconds.
const DELAY: u32 = 3000;

#[derive(Default)]
pub struct SlowdownEditor {
    pub is_open: bool,
    /// The place in the list of the slowdown that is changed. `None` makes a new one.
    index: Option<usize>,
    is_on: bool,
    form: MessageForm,
    /// In milliseconds.
    delay: TextEdit,
    /// In kilobits per second. Empty for no limit.
    speed: TextEdit,
    cuts: bool,
}

impl SlowdownEditor {
    fn new(slowdown: &Slowdown, index: Option<usize>) -> Self {
        Self {
            is_open: true,
            index,
            is_on: slowdown.is_on,
            form: MessageForm {
                url: TextEdit::new(&slowdown.url),
                ..MessageForm::default()
            },
            delay: TextEdit::new(slowdown.delay.as_millis().to_string()),
            speed: TextEdit::new(slowdown.speed.map_or(String::new(), |it| it.to_string())),
            cuts: slowdown.cuts,
        }
    }

    fn delay(&self) -> Option<u32> {
        self.delay.text.trim().parse().ok()
    }

    /// The outer `None` stands for text that is no speed, the inner one for no limit.
    fn speed(&self) -> Option<Option<u32>> {
        match self.speed.text.trim() {
            "" => Some(None),
            speed => speed.parse().ok().filter(|it| *it > 0).map(Some),
        }
    }

    /// The place of the network that the fields describe, or the one after them for any other.
    fn network(&self) -> usize {
        let fields = (self.delay(), self.speed().flatten());
        NETWORKS
            .iter()
            .position(|(_, delay, speed)| fields == (Some(*delay), Some(*speed)))
            .unwrap_or(NETWORKS.len())
    }

    fn choose_network(&mut self, index: usize) {
        let (delay, speed) = match NETWORKS.get(index) {
            Some((_, delay, speed)) => (*delay, speed.to_string()),
            None => (DELAY, String::new()),
        };
        self.delay = TextEdit::new(delay.to_string());
        self.speed = TextEdit::new(speed);
    }

    /// What the fields say, or `None` while they make no sense.
    fn slowdown(&self) -> Option<Slowdown> {
        Some(Slowdown {
            is_on: self.is_on,
            url: self.form.address()?.to_string(),
            delay: Duration::from_millis(self.delay()?.into()),
            speed: self.speed()?,
            cuts: self.cuts,
        })
    }
}

impl Peekwire {
    /// Starts a slowdown for `url`.
    pub fn new_slowdown(&mut self, url: String) {
        let slowdown = Slowdown {
            is_on: true,
            url,
            delay: Duration::from_millis(DELAY.into()),
            speed: None,
            cuts: false,
        };
        self.slowdown_editor = SlowdownEditor::new(&slowdown, None);
    }

    /// Opens the slowdown for exactly this address, or starts one.
    pub fn slow_down_exchange(&mut self, id: &str) {
        let Some(exchange) = self.exchanges.find(id) else {
            return;
        };
        let url = exchange.url_without_query();
        let index = self.slowdowns.list().iter().position(|it| it.url == url);
        match index {
            Some(index) => self.edit_slowdown(index),
            None => self.new_slowdown(url),
        }
    }

    pub fn edit_slowdown(&mut self, index: usize) {
        let editor = SlowdownEditor::new(&self.slowdowns.list()[index], Some(index));
        self.slowdown_editor = editor;
    }

    pub fn save_slowdown(&mut self) {
        let Some(slowdown) = self.slowdown_editor.slowdown() else {
            return;
        };
        let index = self.slowdown_editor.index;
        self.slowdowns.update(|slowdowns| match index {
            Some(index) => slowdowns[index] = slowdown,
            None => slowdowns.insert(0, slowdown),
        });
        self.close_slowdown_editor();
    }

    fn close_slowdown_editor(&mut self) {
        self.slowdown_editor = SlowdownEditor::default();
    }
}

pub fn slowdown_dialog(state: &Peekwire, kit: &Kit, overlays: &mut Vec<El>) {
    let editor = &state.slowdown_editor;
    let fields = Fields::new(
        "slowdown",
        &editor.form,
        |state| &mut state.slowdown_editor.form,
        kit,
    );
    let cuts_label = "Cut the connection after the delay";
    let cuts = Switch::new(editor.cuts)
        .label(cuts_label)
        .hide_label()
        .on_toggle(|state: &mut Peekwire| {
            state.slowdown_editor.cuts = !state.slowdown_editor.cuts;
        })
        .build(kit)
        .key("slowdown-cuts");
    let content = col()
        .w_full()
        .gap(12.)
        .child(fields.address())
        .child(network_field(editor, kit))
        .child(delay_and_speed(editor, kit))
        .child(Field::new().label(cuts_label).control(cuts).build(kit));
    EditorDialog {
        key: "slowdown",
        title: match editor.index {
            Some(_) => "Edit Slowdown",
            None => "New Slowdown",
        },
        is_open: editor.is_open,
        can_save: editor.slowdown().is_some(),
        save: Peekwire::save_slowdown,
        close: Peekwire::close_slowdown_editor,
    }
    .build(content, Vec::new(), kit, overlays);
}

/// What `slowdown` does, in a few words.
pub fn effect(slowdown: &Slowdown) -> String {
    let delay = slowdown.delay;
    let network = NETWORKS.iter().find(|(_, network_delay, speed)| {
        delay == Duration::from_millis((*network_delay).into()) && slowdown.speed == Some(*speed)
    });
    match (network, slowdown.speed) {
        _ if slowdown.cuts && delay.is_zero() => "Cut".to_string(),
        _ if slowdown.cuts => format!("Cut after {delay:?}"),
        (Some((name, ..)), _) => name.to_string(),
        (None, Some(speed)) if delay.is_zero() => format!("{speed} kbit/s"),
        (None, Some(speed)) => format!("{delay:?}, {speed} kbit/s"),
        (None, None) if delay.is_zero() => "No delay".to_string(),
        (None, None) => format!("{delay:?}"),
    }
}

fn network_field(editor: &SlowdownEditor, kit: &Kit) -> El {
    let [edge, three_g, lte] = NETWORKS.map(|it| it.0);
    let networks = SegmentedControl::new(&[edge, three_g, lte, "Custom"], Some(editor.network()))
        .key("slowdown-network")
        .label("Network")
        .fit()
        .on_pick(|state: &mut Peekwire, index, _| state.slowdown_editor.choose_network(index))
        .build(kit);
    Field::new().label("Network").control(networks).build(kit)
}

fn delay_and_speed(editor: &SlowdownEditor, kit: &Kit) -> El {
    let delay_error = editor.delay().is_none().then_some("Enter a whole number");
    let delay = TextInput::new(&editor.delay)
        .label("Delay (ms)")
        .width(None)
        .invalid(delay_error.is_some())
        .on_edit(|state: &mut Peekwire| &mut state.slowdown_editor.delay)
        .build(kit)
        .key("slowdown-delay");
    let speed_error = editor
        .speed()
        .is_none()
        .then_some("Enter 1 or more, or leave it empty");
    let speed = TextInput::new(&editor.speed)
        .label("Download speed (kbit/s)")
        .placeholder("No limit")
        .width(None)
        .invalid(speed_error.is_some())
        // Nothing is downloaded then.
        .disabled(editor.cuts)
        .on_edit(|state: &mut Peekwire| &mut state.slowdown_editor.speed)
        .build(kit)
        .key("slowdown-speed");
    let half = |field: Field| field.build(kit).w(0.).grow(1.).min_w(0.);
    row()
        .w_full()
        .items_start()
        .gap(8.)
        .child(half(
            Field::new()
                .label("Delay (ms)")
                .control(delay)
                .error_opt(delay_error),
        ))
        .child(half(
            Field::new()
                .label("Download speed (kbit/s)")
                .control(speed)
                .error_opt(speed_error),
        ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor(delay: &str, speed: &str) -> SlowdownEditor {
        SlowdownEditor {
            form: MessageForm {
                url: TextEdit::new("*"),
                ..MessageForm::default()
            },
            delay: TextEdit::new(delay),
            speed: TextEdit::new(speed),
            ..SlowdownEditor::default()
        }
    }

    #[test]
    fn a_network_fills_in_its_delay_and_speed() {
        let mut editor = editor("3000", "");
        assert_eq!(editor.network(), 3);

        editor.choose_network(0);

        let slowdown = editor.slowdown().unwrap();
        assert_eq!(slowdown.delay, Duration::from_millis(840));
        assert_eq!(slowdown.speed, Some(240));
        assert_eq!(editor.network(), 0);
        editor.speed = TextEdit::new("300");
        assert_eq!(editor.network(), 3);
    }

    #[test]
    fn says_what_it_does() {
        let effect_of = |delay, speed| effect(&editor(delay, speed).slowdown().unwrap());

        assert_eq!(effect_of("3000", ""), "3s");
        assert_eq!(effect_of("840", "240"), "Edge");
        assert_eq!(effect_of("1500", "240"), "1.5s, 240 kbit/s");
        assert_eq!(effect_of("0", "240"), "240 kbit/s");
        let cuts = SlowdownEditor {
            cuts: true,
            ..editor("840", "240")
        };
        assert_eq!(effect(&cuts.slowdown().unwrap()), "Cut after 840ms");
    }

    #[test]
    fn takes_only_numbers() {
        assert_eq!(editor("0", " ").slowdown().unwrap().speed, None);
        assert!(editor("", "").slowdown().is_none());
        assert!(editor("3 s", "").slowdown().is_none());
        assert!(editor("0", "0").slowdown().is_none());
        assert!(editor("0", "fast").slowdown().is_none());
    }
}
