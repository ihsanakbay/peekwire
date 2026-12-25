//! Keeps Peekwire up to date with its releases on GitHub.

use std::{env, sync::Arc, time::Duration};

use rune::AppHandle;
use rune_update::{
    config::UpdaterConfig,
    engine::UpdateEngine,
    feed::GitHubReleasesFeed,
    hooks::DefaultHooks,
    machine::View,
    macos::{MacPlatform, MacUpdateConfig, receipt::default_updates_dir},
    platform::Platform,
    service::{Answer, Ticket, UpdaterService},
    store::FileUpdateStore,
    transport::UreqTransport,
    trust::{MacTeamPolicy, TrustPolicy},
};

use crate::app::Peekwire;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const BUNDLE_ID: &str = "com.ihsanakbay.peekwire";
const REPOSITORY: (&str, &str) = ("ihsanakbay", "peekwire");
pub const REPOSITORY_PAGE: &str = "https://github.com/ihsanakbay/peekwire";

const CHECK_INTERVAL: Duration = Duration::from_secs(60 * 60);

/// Who signs the releases, and the public half of the key that signs the list of them. Only the
/// builds that are released are made with these. All others never update themselves.
const TEAM_ID: Option<&str> = option_env!("PEEKWIRE_TEAM_ID");
const PUBLIC_KEY: Option<&str> = option_env!("PEEKWIRE_UPDATE_KEY");

/// What is known about newer versions.
pub struct Updates {
    service: Option<UpdaterService>,
    pub view: View,
    /// The version that the user does not want to be told about again.
    dismissed: Option<String>,
    install: Option<Ticket>,
}

impl Default for Updates {
    fn default() -> Self {
        Self {
            service: None,
            view: View::Disabled,
            dismissed: None,
            install: None,
        }
    }
}

impl Updates {
    /// Looks for a new version now and then, and downloads it. `None` for a build that does not
    /// update itself.
    pub fn start(app: AppHandle<Peekwire>, checks: bool) -> Self {
        let service = trust().map(|trust| start(app, checks, trust));
        let view = service.as_ref().map(|it| it.snapshot().state.clone());
        Self {
            service,
            view: view.unwrap_or(View::Disabled),
            ..Self::default()
        }
    }

    /// Leaves the user alone until there is an even newer version.
    pub fn dismiss(&mut self) {
        self.dismissed = self.news().map(str::to_string).or(self.dismissed.take());
    }

    /// The version to tell the user about.
    pub fn news(&self) -> Option<&str> {
        match &self.view {
            View::Ready(version) | View::DownloadRequired(version) => Some(version),
            _ => None,
        }
        .map(String::as_str)
        .filter(|it| self.dismissed.as_deref() != Some(it))
    }
}

impl Peekwire {
    pub fn check_for_updates(&mut self) {
        self.updates.dismissed = None;
        if let Some(service) = &mut self.updates.service {
            service.check();
        }
        self.poll_updates();
    }

    pub fn toggle_update_checks(&mut self) {
        self.change_settings(|settings| settings.checks_updates = !settings.checks_updates);
        if let Some(service) = &mut self.updates.service {
            service.set_auto_check_enabled(self.settings.checks_updates);
        }
    }

    /// Quits, and starts again as the new version. Where Peekwire cannot replace itself, it opens
    /// the download in the browser instead.
    pub fn install_update(&mut self) {
        self.error = None;
        if let Some(service) = &mut self.updates.service {
            self.updates.install = Some(service.install());
        }
        self.poll_updates();
    }

    /// Picks up what the updater has done in the background.
    pub fn poll_updates(&mut self) {
        let Some(service) = &mut self.updates.service else {
            return;
        };
        service.poll();
        // The user has just asked for it.
        if let Some(attempt) = service.pending_quit_consent() {
            service.approve_quit(attempt);
        }
        let mut error = service.take_apply_error();
        let install = self.updates.install;
        if let Some(answer) = install.and_then(|it| service.take_answer(it)) {
            self.updates.install = None;
            if let Answer::Installed(Err(reason)) = answer {
                error = Some(reason);
            }
        }
        self.updates.view = service.snapshot().state.clone();
        let quits = service.take_handoff_quit();
        if let Some(error) = error {
            self.error = Some(format!("Could not install the update: {error}"));
        }
        if quits {
            self.quit_for_update();
        }
    }

    /// Has a version that was downloaded take the place of this one once Peekwire has quit.
    pub fn install_at_quit(&mut self) {
        if let Some(service) = &mut self.updates.service
            && service.quitting()
        {
            service.finish_quit();
        }
    }

    fn quit_for_update(&mut self) {
        self.save_layout();
        // Whoever waits for changes puts the Mac's proxy back once there are no more, and then
        // quits. The new version could otherwise set it before the old one has put it back.
        if self.changes.take().is_none()
            && let Some(app) = &self.app
        {
            app.quit();
        }
    }
}

fn trust() -> Option<TrustPolicy> {
    Some(TrustPolicy {
        ed25519_public_keys: vec![parse_key(PUBLIC_KEY?)?],
        // A list from before the newest one that was seen could bring back an old mistake.
        enforce_monotonic_sequence: true,
        mac_team: MacTeamPolicy::TeamId(TEAM_ID?.to_string()),
        ..TrustPolicy::default()
    })
}

/// Reads the 64 hexadecimal digits of a public key.
fn parse_key(digits: &str) -> Option<[u8; 32]> {
    let mut key = [0; 32];
    if digits.len() != 2 * key.len() || !digits.is_ascii() {
        return None;
    }
    for (index, byte) in key.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&digits[2 * index..][..2], 16).ok()?;
    }
    Some(key)
}

fn start(app: AppHandle<Peekwire>, checks: bool, trust: TrustPolicy) -> UpdaterService {
    let dir = default_updates_dir(BUNDLE_ID);
    let store = Arc::new(FileUpdateStore::new(dir.join("updater-store.json")));
    let mut config = UpdaterConfig::new("Peekwire", VERSION)
        .with_updates_dir(dir)
        .with_trust(trust);
    config.bundle_id = BUNDLE_ID.to_string();
    config.auto_check = checks;
    config.check_interval = CHECK_INTERVAL;
    config.install_on_quit = true;
    // It would open the new version with an argument that Peekwire does not know.
    config.prewarm = false;
    let (owner, repository) = REPOSITORY;
    let engine = Arc::new(UpdateEngine::new(
        config.clone(),
        Arc::new(GitHubReleasesFeed::latest_download(owner, repository)),
        Arc::new(UreqTransport::new()),
        store.clone(),
    ));
    let platform_config = config.clone();
    let make_platform = Box::new(move || {
        let platform = MacPlatform::with_engine(
            &env::current_exe().ok()?,
            platform_config,
            MacUpdateConfig::default(),
            engine,
            Arc::new(DefaultHooks),
        )?;
        Some(Arc::new(platform) as Arc<dyn Platform>)
    });
    let wake = Arc::new(move || app.update(|state, _| state.poll_updates()));
    UpdaterService::start(&config, make_platform, Some(store), None, None, Some(wake))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_only_whole_keys() {
        let mut key = [0; 32];
        (key[0], key[31]) = (0xab, 0x01);
        let digits = format!("ab{}01", "00".repeat(30));

        assert_eq!(parse_key(&digits), Some(key));
        assert_eq!(parse_key(""), None);
        assert_eq!(parse_key(&digits[2..]), None);
        assert_eq!(parse_key(&digits.replace('b', "x")), None);
    }

    #[test]
    fn tells_about_a_version_until_the_user_dismisses_it() {
        let mut updates = Updates::default();
        assert_eq!(updates.news(), None);

        updates.view = View::Ready("0.2.0".to_string());
        assert_eq!(updates.news(), Some("0.2.0"));
        updates.dismiss();
        assert_eq!(updates.news(), None);
        updates.dismiss();
        assert_eq!(updates.news(), None);
        updates.view = View::Ready("0.3.0".to_string());
        assert_eq!(updates.news(), Some("0.3.0"));
    }
}
