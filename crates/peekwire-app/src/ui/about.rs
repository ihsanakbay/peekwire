//! What the settings and the menus have about Peekwire itself.

use std::{env, path::PathBuf, sync::LazyLock};

use rune::{El, Tx};
use rune_kit::{Button, Kit};

use crate::{app::Peekwire, updates::REPOSITORY_PAGE};

use super::settings::setting;

/// The licenses of the packages in Peekwire. Only the app that is released has them.
static LICENSES: LazyLock<Option<PathBuf>> = LazyLock::new(|| {
    let program = env::current_exe().ok()?;
    let page = program.parent()?.with_file_name("Resources/licenses.html");
    page.exists().then_some(page)
});

impl Peekwire {
    pub fn open_repository(&mut self, tx: &mut Tx) {
        self.open_page(REPOSITORY_PAGE, tx);
    }

    /// Opens the list of versions with what is new in each.
    pub fn open_releases(&mut self, tx: &mut Tx) {
        self.open_page(&format!("{REPOSITORY_PAGE}/releases"), tx);
    }

    fn open_page(&mut self, url: &str, tx: &mut Tx) {
        let opened = tx.open_url(url);
        self.error = opened
            .err()
            .map(|error| format!("Could not open {url}: {error}"));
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

pub fn links(kit: &Kit) -> Vec<El> {
    let link = |label, hint, key: &str, open: fn(&mut Peekwire, &mut Tx)| {
        let button = Button::new("Open").on_press(open).build(kit).key(key);
        setting(label, Some(hint), button, kit)
    };
    let mut rows = vec![
        link(
            "Release notes",
            "See what changed in each version.",
            "settings-releases",
            Peekwire::open_releases,
        ),
        link(
            "Source code",
            "Free and open source. A star on GitHub helps others find it.",
            "settings-github",
            Peekwire::open_repository,
        ),
    ];
    if LICENSES.is_some() {
        rows.push(link(
            "Licenses",
            "Open source software used in Peekwire.",
            "settings-licenses",
            Peekwire::open_licenses,
        ));
    }
    rows
}
