//! What can be done from anywhere, for the menu bar and the window that ⌘P opens.

use hudsucker::hyper::Method;
use rune::{Icon, Tx};
use rune_kit::glyphs;
use rune_update::machine::View;

use crate::{
    app::{Peekwire, SimulatorStatus},
    exchanges::table::Source,
};

use super::icons;

pub struct Command {
    pub title: &'static str,
    pub icon: &'static Icon,
    pub run: fn(&mut Peekwire, &mut Tx),
    /// The key that does the same together with ⌘, which [`crate::app::on_key`] handles.
    pub key: Option<char>,
    /// Whether what it switches is on.
    pub is_on: bool,
}

impl Command {
    fn new(title: &'static str, icon: &'static Icon, run: fn(&mut Peekwire, &mut Tx)) -> Self {
        Self {
            title,
            icon,
            run,
            key: None,
            is_on: false,
        }
    }

    fn key(self, key: char) -> Self {
        Self {
            key: Some(key),
            ..self
        }
    }

    fn on(self, is_on: bool) -> Self {
        Self { is_on, ..self }
    }
}

/// The menu with the app's name.
pub const APP_MENU: &str = "Peekwire";
pub const HELP_MENU: &str = "Help";

impl Peekwire {
    /// Groups of commands that belong together, each with its menu in the menu bar.
    pub fn commands(&self) -> [(&'static str, Vec<Command>); 7] {
        let (title, icon) = if self.is_recording {
            ("Stop Recording", &icons::STOP)
        } else {
            ("Start Recording", &icons::START)
        };
        let recording = vec![
            Command::new(title, icon, |state, _| state.toggle_recording()).key('r'),
            Command::new("Clear", &icons::TRASH, |state, _| state.clear()).key('k'),
        ];
        let list = vec![
            Command::new("All Requests", &icons::LIST, |state, _| {
                state.reset_filter();
            }),
            Command::new("Errors", &glyphs::WARNING, |state, _| {
                state.toggle_only_errors();
            })
            .on(self.exchanges.filter().only_errors),
            Command::new("Sidebar", &icons::SIDEBAR, |state, _| {
                state.toggle_sidebar();
            })
            .on(self.shows_sidebar),
        ];
        let rules = vec![
            Command::new("New Mock…", &icons::MOCK, |state, _| {
                state.new_mock(String::new());
            }),
            Command::new("New Breakpoint…", &icons::BREAKPOINT, |state, _| {
                state.new_breakpoint(Method::GET, String::new());
            }),
            Command::new("New Slowdown…", &glyphs::CLOCK, |state, _| {
                state.new_slowdown(String::new());
            }),
            Command::new("New Reroute…", &glyphs::ARROW_RIGHT, |state, _| {
                state.new_reroute(String::new());
            }),
            Command::new("New Local Server…", &icons::LAPTOP, |state, _| {
                state.new_local_server();
            }),
        ];
        let session = vec![
            Command::new("Open Session…", &glyphs::FOLDER_OPEN, |state, tx| {
                state.open_session(tx);
            })
            .key('o'),
            Command::new("Save Session…", &icons::EXPORT, |state, tx| {
                state.export(Source::All, tx);
            })
            .key('s'),
        ];
        let mut settings = vec![
            Command::new("Settings…", &icons::SETTINGS, |state, _| {
                state.open_settings();
            })
            .key(','),
            Command::new("Connect Claude Code…", &glyphs::SPARKLE, |state, _| {
                state.show_mcp();
            }),
        ];
        if self.updates.view != View::Disabled {
            settings.push(Command::new(
                "Check for Updates…",
                &icons::UPDATE,
                |state, _| {
                    state.show_updates();
                },
            ));
        }
        let help = vec![
            Command::new("Send Feedback…", &icons::MESSAGE, |state, _| {
                state.show_feedback();
            }),
            Command::new("Release Notes", &glyphs::INFO, |state, tx| {
                state.open_releases(tx);
            }),
            Command::new("Peekwire on GitHub", &glyphs::STAR, |state, tx| {
                state.open_repository(tx);
            }),
        ];
        [
            (APP_MENU, settings),
            ("Request", recording),
            ("View", list),
            ("File", rules),
            ("File", session),
            ("Request", self.source_commands()),
            (HELP_MENU, help),
        ]
    }

    /// The commands for where the requests come from.
    fn source_commands(&self) -> Vec<Command> {
        let mut commands = Vec::new();
        match self.simulator {
            SimulatorStatus::Switching => {}
            SimulatorStatus::Connected { .. } | SimulatorStatus::Waiting => {
                commands.push(Command::new("Disconnect", &icons::PHONE, |state, _| {
                    state.switch_simulator(false);
                }));
            }
            // Without the proxy there is nothing to connect them to.
            SimulatorStatus::Disconnected | SimulatorStatus::Failed(_)
                if self.changes.is_some() =>
            {
                commands.push(Command::new(
                    "Connect Simulator",
                    &icons::PHONE,
                    |state, _| state.switch_simulator(true),
                ));
            }
            SimulatorStatus::Disconnected | SimulatorStatus::Failed(_) => {}
        }
        if self.changes.is_some() {
            let title = if self.records_mac {
                "Stop Recording This Mac"
            } else {
                "Record This Mac"
            };
            commands.push(Command::new(title, &icons::LAPTOP, |state, _| {
                state.toggle_mac();
            }));
        }
        if self.has_android_setup() {
            commands.push(Command::new(
                "Set Up Android…",
                &icons::PHONE,
                |state, _| state.open_android_setup(),
            ));
        }
        commands
    }
}
