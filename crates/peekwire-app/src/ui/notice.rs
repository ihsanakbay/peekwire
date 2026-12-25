//! What Peekwire tells the user in the top right corner of the window.

use rune::El;
use rune_kit::{Kit, Toast, ToastRegion, glyphs};
use rune_update::machine::View;

use crate::app::{CARD_GAP, Peekwire};

use super::toolbar::TOOLBAR_HEIGHT;

/// How far it is from the edges of the pane below it.
const INSET: f32 = 12.;

/// Only one at a time, and none while a dialog wants something from the user.
pub fn notice(state: &Peekwire, kit: &Kit, overlays: &mut Vec<El>) {
    if state.has_dialog() {
        return;
    }
    let toast = update_notice(state, kit).or_else(|| star_notice(state, kit));
    let Some(toast) = toast else {
        return;
    };
    let edge = CARD_GAP + INSET;
    overlays.push(
        ToastRegion::new()
            .pin(None, Some(TOOLBAR_HEIGHT + INSET), Some(edge), None)
            .toast(toast.build(kit))
            .build(kit),
    );
}

fn update_notice(state: &Peekwire, kit: &Kit) -> Option<Toast> {
    let version = state.updates.news()?;
    let (title, description, action) = match state.updates.view {
        View::Ready(_) => (
            format!("Peekwire {version} is ready"),
            "It is installed when you quit. Restart to use it now, which empties the list of requests.",
            "Restart",
        ),
        _ => (
            format!("Peekwire {version} is out"),
            "Peekwire cannot replace itself where it is now, so you have to download it.",
            "Download",
        ),
    };
    let toast = Toast::new("update-notice", title)
        .description(description)
        .action(kit, action, true, |state: &mut Peekwire, _| {
            state.updates.dismiss();
            state.install_update();
        })
        .action(kit, "Later", false, |state: &mut Peekwire, _| {
            state.updates.dismiss();
        });
    Some(toast)
}

fn star_notice(state: &Peekwire, kit: &Kit) -> Option<Toast> {
    state.usage.asks_for_star().then(|| {
        Toast::new("star-notice", "Do you like Peekwire?")
            .description("A star on GitHub helps others find it.")
            .icon(kit, &glyphs::STAR)
            .action(kit, "Star on GitHub", true, |state: &mut Peekwire, tx| {
                state.usage.answer();
                state.open_repository(tx);
            })
            .action(kit, "No, Thanks", false, |state: &mut Peekwire, _| {
                state.usage.answer();
            })
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rune::{Env, Runtime, image::ImageCache};

    use crate::app;

    use super::*;

    fn window(change: impl FnOnce(&mut Peekwire)) -> Runtime<Peekwire> {
        let mut state = Peekwire::new(
            String::new(),
            None,
            Default::default(),
            Default::default(),
            Default::default(),
            ImageCache::new(Arc::new(|| {})),
        );
        change(&mut state);
        let mut window = Runtime::new(state, app::view, (1000., 600.), Env::new(true, 2.));
        draw(&mut window);
        window
    }

    fn draw(window: &mut Runtime<Peekwire>) {
        for _ in 0..30 {
            window.frame(1. / 60.);
        }
    }

    /// Where `label` is on the screen, unless it is on its way out.
    fn place(window: &Runtime<Peekwire>, label: &str) -> Option<[f32; 4]> {
        let elements = window.elements();
        let shown = elements
            .iter()
            .find(|it| it.text.as_deref() == Some(label) && !it.exiting);
        shown.map(|it| it.rect)
    }

    fn press(window: &mut Runtime<Peekwire>, label: &str) {
        let [x, y, width, height] = place(window, label).unwrap();
        window.pointer_down(x + width / 2., y + height / 2.);
        window.pointer_up(x + width / 2., y + height / 2.);
        draw(window);
    }

    fn use_for_days(state: &mut Peekwire) {
        for day in 0..10 {
            state.usage.count(day.to_string());
        }
    }

    #[test]
    fn asks_for_a_star_once() {
        let mut window = window(use_for_days);

        press(&mut window, "Star on GitHub");

        assert!(!window.state.usage.asks_for_star());
        assert_eq!(place(&window, "Do you like Peekwire?"), None);
        assert_eq!(window.state.error, None);
    }

    #[test]
    fn a_new_version_goes_before_the_star() {
        let mut window = window(|state| {
            use_for_days(state);
            state.updates.view = View::Ready("9.0.0".to_string());
        });
        assert!(place(&window, "Peekwire 9.0.0 is ready").is_some());
        assert_eq!(place(&window, "Do you like Peekwire?"), None);

        press(&mut window, "Later");
        assert_eq!(place(&window, "Peekwire 9.0.0 is ready"), None);
        assert!(place(&window, "Do you like Peekwire?").is_some());
    }

    #[test]
    fn does_not_cover_a_dialog() {
        let window = window(|state| {
            use_for_days(state);
            state.shows_claude_setup = true;
        });

        assert_eq!(place(&window, "Do you like Peekwire?"), None);
    }
}
