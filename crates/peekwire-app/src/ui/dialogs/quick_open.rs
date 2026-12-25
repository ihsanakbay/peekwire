//! The window that ⌘P opens, which finds requests, domains, mocks and commands by name.

use rune::{El, Icon, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, text};
use rune_kit::{Dialog, Kit, SidebarRow, glyphs};

use crate::{
    app::Peekwire,
    exchanges::table::Source,
    proxy::THIS_MAC,
    saved::mock_groups,
    ui::{
        icons,
        request_action::RequestAction,
        toolbar::{capsule, search_input},
    },
};

use super::compare::exchange_name;

/// The key of the search field.
const FIELD_KEY: &str = "quick-open-field";
const LIST_KEY: &str = "quick-open-list";
/// How many requests it lists at most, newest first.
const MAX_REQUESTS: usize = 30;

#[derive(Default)]
pub struct QuickOpen {
    pub is_open: bool,
    query: TextEdit,
    results: Vec<Choice>,
    /// The place of the highlighted result.
    active: usize,
}

struct Choice {
    title: String,
    /// What it is, or where it belongs.
    detail: String,
    icon: &'static Icon,
    target: Target,
}

enum Target {
    Command(fn(&mut Peekwire, &mut Tx)),
    Request(RequestAction),
    Source(Source),
    /// The place of a mock in the list.
    Mock(usize),
    /// The place of a breakpoint in the list.
    Breakpoint(usize),
    /// The place of a slowdown in the list.
    Slowdown(usize),
    /// The place of a reroute in the list.
    Reroute(usize),
    /// A scenario of a group of mocks.
    Scenario {
        group: String,
        name: String,
    },
    /// The id of a recorded request.
    Exchange(u64),
}

impl Peekwire {
    pub fn toggle_quick_open(&mut self, tx: &mut Tx) {
        if self.quick_open.is_open {
            return self.close_quick_open();
        }
        self.quick_open = QuickOpen {
            is_open: true,
            results: self.quick_choices(""),
            ..QuickOpen::default()
        };
        tx.focus(FIELD_KEY, true);
    }

    fn close_quick_open(&mut self) {
        self.quick_open = QuickOpen::default();
    }

    fn update_quick_open(&mut self, tx: &mut Tx) {
        self.quick_open.results = self.quick_choices(&self.quick_open.query.text);
        self.quick_open.active = 0;
        tx.scroll_into_view_in(LIST_KEY, row_key(0));
    }

    fn step_quick_open(&mut self, forward: bool, tx: &mut Tx) {
        let count = self.quick_open.results.len();
        if count == 0 {
            return;
        }
        let step = if forward { 1 } else { count - 1 };
        let active = (self.quick_open.active + step) % count;
        self.quick_open.active = active;
        tx.scroll_into_view_in(LIST_KEY, row_key(active));
    }

    /// Goes to a result or does what it says.
    fn choose_quick(&mut self, index: usize, tx: &mut Tx) {
        if index >= self.quick_open.results.len() {
            return;
        }
        let choice = self.quick_open.results.swap_remove(index);
        self.close_quick_open();
        match choice.target {
            Target::Command(run) => run(self, tx),
            Target::Request(action) => action.run(self, tx),
            Target::Source(source) => self.update_filter(|filter| filter.source = source),
            Target::Mock(index) => self.edit_mock(index),
            Target::Breakpoint(index) => self.edit_breakpoint(index),
            Target::Slowdown(index) => self.edit_slowdown(index),
            Target::Reroute(index) => self.edit_reroute(index),
            Target::Scenario { group, name } => {
                self.update_mocks(|mocks| mock_groups::use_scenario(mocks, &group, &name));
            }
            Target::Exchange(id) => self.show_exchange(&id.to_string(), tx),
        }
    }

    /// Selects a request, and shows all of them again if the filter leaves it out.
    fn show_exchange(&mut self, id: &str, tx: &mut Tx) {
        if self.exchanges.find_shown(id).is_none() {
            self.reset_filter();
        }
        self.table.select(id);
        self.table.reveal(id, tx);
        self.refresh_detail();
    }

    /// Everything that has all words of `query` in it.
    fn quick_choices(&self, query: &str) -> Vec<Choice> {
        let query = query.to_lowercase();
        let has_words = |text: &str| {
            let text = text.to_lowercase();
            query.split_whitespace().all(|word| text.contains(word))
        };

        let commands = self.commands().into_iter().flat_map(|(_, it)| it);
        let mut choices: Vec<_> = commands
            .map(|it| Choice {
                title: it.title.to_string(),
                detail: it.key.map_or(String::new(), |key| {
                    format!("⌘{}", key.to_ascii_uppercase())
                }),
                icon: it.icon,
                target: Target::Command(it.run),
            })
            .collect();
        choices.extend(self.sources());
        // After the sources: a domain's name should not lead to hiding it.
        choices.extend(self.request_actions());
        choices.extend(
            self.mocks
                .list()
                .iter()
                .enumerate()
                .map(|(index, it)| Choice {
                    title: it.title().to_string(),
                    detail: "Mock".to_string(),
                    icon: &icons::MOCK,
                    target: Target::Mock(index),
                }),
        );
        let mocks = self.mocks.list();
        for (group, _) in mock_groups::groups(&mocks) {
            let scenarios = mock_groups::scenarios(&mocks, group).into_iter();
            choices.extend(scenarios.map(|name| Choice {
                title: format!("{group}: {name}"),
                detail: "Scenario".to_string(),
                icon: &glyphs::CHECK,
                target: Target::Scenario {
                    group: group.to_string(),
                    name,
                },
            }));
        }
        drop(mocks);
        choices.extend(
            self.breakpoints
                .list()
                .iter()
                .enumerate()
                .map(|(index, it)| Choice {
                    title: format!("{} {}", it.method, it.url),
                    detail: "Breakpoint".to_string(),
                    icon: &icons::BREAKPOINT,
                    target: Target::Breakpoint(index),
                }),
        );
        choices.extend(
            self.slowdowns
                .list()
                .iter()
                .enumerate()
                .map(|(index, it)| Choice {
                    title: it.url.clone(),
                    detail: "Slowdown".to_string(),
                    icon: &glyphs::CLOCK,
                    target: Target::Slowdown(index),
                }),
        );
        choices.extend(
            self.reroutes
                .list()
                .iter()
                .enumerate()
                .map(|(index, it)| Choice {
                    title: format!("{} → {}", it.from, it.to),
                    detail: "Reroute".to_string(),
                    icon: &glyphs::ARROW_RIGHT,
                    target: Target::Reroute(index),
                }),
        );
        choices.retain(|it| has_words(&format!("{} {}", it.title, it.detail)));

        let found = self.exchanges.of_source(&Source::All).rev();
        choices.extend(
            found
                .filter(|it| has_words(&format!("{} {}", exchange_name(it), it.url())))
                .take(MAX_REQUESTS)
                .map(|it| Choice {
                    title: exchange_name(it),
                    detail: it.host().to_string(),
                    icon: &icons::LIST,
                    target: Target::Exchange(it.id),
                }),
        );
        choices
    }

    /// The simulators, apps and domains that the sidebar lists.
    fn sources(&self) -> Vec<Choice> {
        let exchanges = &self.exchanges;
        let devices = exchanges
            .has_several_devices()
            .then(|| exchanges.devices().keys())
            .into_iter()
            .flatten()
            .map(|udid| Choice {
                title: self.device_name(udid).to_string(),
                detail: "Device".to_string(),
                icon: icons::device(udid == THIS_MAC),
                target: Target::Source(Source::Device(udid.clone())),
            });
        let apps = exchanges.apps().keys().map(|name| Choice {
            title: name.clone(),
            detail: "App".to_string(),
            icon: icons::device(exchanges.is_mac_app(name)),
            target: Target::Source(Source::App(name.clone())),
        });
        let domains = exchanges.hosts().keys().map(|name| Choice {
            title: name.clone(),
            detail: "Domain".to_string(),
            icon: &icons::GLOBE,
            target: Target::Source(Source::Host(name.clone())),
        });
        devices.chain(apps).chain(domains).collect()
    }

    /// What can be done with the selected request.
    fn request_actions(&self) -> impl Iterator<Item = Choice> {
        let selected = self.selected().map(|it| it.1);
        RequestAction::ALL
            .into_iter()
            .filter(|it| it.is_available(self))
            .map(move |it| Choice {
                title: it.label(selected),
                detail: "Selected request".to_string(),
                icon: it.icon(),
                target: Target::Request(it),
            })
    }
}

fn row_key(index: usize) -> String {
    format!("quick-{index}")
}

fn on_field_key(state: &mut Peekwire, event: &KeyEvent, tx: &mut Tx) -> bool {
    match event.key {
        Key::Down => state.step_quick_open(true, tx),
        Key::Up => state.step_quick_open(false, tx),
        Key::Enter => state.choose_quick(state.quick_open.active, tx),
        _ => return false,
    }
    true
}

pub fn quick_open_dialog(state: &Peekwire, kit: &Kit, overlays: &mut Vec<El>) {
    let QuickOpen {
        is_open,
        query,
        results,
        active,
    } = &state.quick_open;
    let field = search_input(
        query,
        "Search everything",
        "Requests, domains, mocks and commands",
        |state| &mut state.quick_open.query,
        Peekwire::update_quick_open,
        on_field_key,
    );
    let rows = results.iter().enumerate().map(|(index, it)| {
        SidebarRow::new(&it.title)
            .icon(it.icon)
            .detail(&it.detail)
            .selected(index == *active)
            // The arrow keys belong to the search field.
            .select_only()
            .on_select(move |state: &mut Peekwire, tx| state.choose_quick(index, tx))
            .build(kit)
            .key(row_key(index))
    });
    let mut list = col()
        .key(LIST_KEY)
        .role("list")
        .label("Results")
        .w_full()
        .grow(1.)
        .min_h(0.)
        .px(8.)
        .pb(8.)
        .gap(2.)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .children(rows);
    if results.is_empty() {
        list = list.items_center().justify_center().child(
            text("Nothing found")
                .font(kit.ty.text_small)
                .color(kit.c.text_muted),
        );
    }
    let content = col()
        .w_full()
        .h_full()
        .gap(12.)
        .child(
            col().w_full().px(12.).pt(12.).child(
                capsule(field.width(None).build(kit), kit)
                    .key(FIELD_KEY)
                    .w_full(),
            ),
        )
        .child(list);
    Dialog::new("quick-open", "Quick Open")
        .open(*is_open)
        .width(560.)
        .height(420.)
        .header(false)
        .child(content)
        .on_close(Peekwire::close_quick_open)
        .build(kit, overlays);
}
