//! Telling the user when a newer Perilune is out.

pub mod check;

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use iced::{Subscription, Task, time, window};
use perilune_config::{AppAction, Paths};

use crate::app::{App, Message};
use crate::dialog::Notice;
use crate::lifecycle::Adopted;
use crate::pane::Origin;
use check::{CURL, CheckState, RELEASE_PAGE, Version};

/// How often the app looks whether a day has passed since the last check, so a Mac that
/// slept through it checks soon after waking.
const TICK: Duration = Duration::from_secs(60 * 60);

/// The update check's progress, and what it has saved.
#[derive(Debug, Default)]
pub struct Updates {
    /// Where the state is saved; none if the cache folder is unusable.
    dir: Option<PathBuf>,
    /// Read once and kept here, so a save that fails cannot bring a notice back.
    state: CheckState,
    checking: bool,
    /// Someone asked, so the running check answers even when nothing is new.
    asked: bool,
    /// A newer version still to be told of, once no other notice is showing.
    waiting: Option<Version>,
    /// The cask's `brew`, when this copy came from Homebrew, so Update runs it.
    brew: Option<PathBuf>,
    /// A newer version a check found, which Update installs.
    found: Option<Version>,
    /// What Settings shows: the last answer to someone asking, or news of a version.
    answer: Option<String>,
}

impl Updates {
    pub fn load(paths: &Paths) -> Self {
        let dir = paths
            .private_cache_dir()
            .map(Path::to_path_buf)
            .inspect_err(|err| eprintln!("perilune: no cache folder for update checks: {err}"))
            .ok();
        let state = dir.as_deref().map(CheckState::load).unwrap_or_default();
        Self {
            dir,
            state,
            brew: running_brew(),
            ..Self::default()
        }
    }

    pub fn checking(&self) -> bool {
        self.checking
    }

    /// Whether Update can install a newer version a check found.
    pub fn can_install(&self) -> bool {
        self.brew.is_some() && self.found.is_some()
    }

    /// What Settings says beside Check Now: the last answer, else the version running.
    pub fn status(&self) -> String {
        self.answer
            .clone()
            .unwrap_or_else(|| format!("You have Perilune {}.", Version::current()))
    }

    /// Whether a check should start. A request made while one runs is answered by it.
    fn begin(&mut self, asked: bool, on: bool, now: u64) -> bool {
        if self.checking {
            self.asked |= asked;
            return false;
        }
        if !(asked || (on && self.state.is_due(now))) {
            return false;
        }
        self.checking = true;
        self.asked = asked;
        true
    }

    fn finish(
        &mut self,
        result: Result<Version, String>,
        on: bool,
        now: u64,
        notice: &mut Option<Notice>,
    ) {
        self.checking = false;
        let asked = std::mem::take(&mut self.asked);
        self.state.last_checked = Some(now);
        // Settings shows what is known of the latest version, told of before or not.
        if let Ok(latest) = &result {
            let current = Version::current();
            self.found = (*latest > current).then_some(*latest);
            if let Some(latest) = self.found {
                self.answer = Some(announcement(latest, current, self.brew.is_some()));
            }
        }
        match outcome(result, asked, on, &self.state, Version::current()) {
            Outcome::Announce(latest) => {
                if asked {
                    *notice = None;
                }
                self.waiting = Some(latest);
                self.show_waiting(notice);
            }
            Outcome::Say(text) => {
                self.answer = Some(text.clone());
                *notice = Some(text.into());
            }
            Outcome::Log(err) => eprintln!("perilune: checking for updates failed: {err}"),
            Outcome::Nothing => {}
        }
        self.save();
    }

    /// Once a notice has gone, tells of a version found meanwhile, unless checks are off.
    fn notice_gone(&mut self, on: bool, notice: &mut Option<Notice>) {
        if !on {
            self.waiting = None;
        }
        if self.show_waiting(notice) {
            self.save();
        }
    }

    fn show_waiting(&mut self, notice: &mut Option<Notice>) -> bool {
        if notice.is_some() {
            return false;
        }
        let Some(latest) = self.waiting.take() else {
            return false;
        };
        let action = if self.brew.is_some() {
            ("Update", AppAction::InstallUpdate)
        } else {
            ("View Release", AppAction::ViewRelease)
        };
        *notice = Some(Notice {
            text: announcement(latest, Version::current(), self.brew.is_some()),
            action: Some(action),
        });
        self.state.announced = Some(latest.to_string());
        true
    }

    fn save(&self) {
        if let Some(dir) = &self.dir
            && let Err(err) = self.state.save(dir)
        {
            eprintln!("perilune: saving the update check failed: {err}");
        }
    }
}

/// Where Homebrew installs on Apple silicon and on Intel Macs.
const HOMEBREW_PREFIXES: [&str; 2] = ["/opt/homebrew", "/usr/local"];

/// Where the cask puts the app.
const CASK_APP: &str = "/Applications/Perilune.app";

/// The `brew` that updates this copy, if the Homebrew cask installed it. Debug builds
/// take `PERILUNE_BREW` instead, so a sandboxed app can try Update with a stand-in.
fn running_brew() -> Option<PathBuf> {
    if cfg!(debug_assertions)
        && let Some(brew) = std::env::var_os("PERILUNE_BREW")
    {
        return Some(brew.into());
    }
    let exe = std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .ok()?;
    cask_brew(&HOMEBREW_PREFIXES.map(Path::new), &exe, Path::new(CASK_APP))
}

/// The `brew` of the prefix the cask is installed under, if `exe` runs from its `app`.
fn cask_brew(prefixes: &[&Path], exe: &Path, app: &Path) -> Option<PathBuf> {
    if !exe.starts_with(app) {
        return None;
    }
    prefixes
        .iter()
        .find(|prefix| prefix.join("Caskroom/perilune").is_dir())
        .map(|prefix| prefix.join("bin/brew"))
}

/// What Update types into its new tab. Updating first fetches the tap, which brew's own
/// auto-update may have skipped for a day. The prefixes have no spaces to quote.
fn upgrade_command(brew: &Path) -> String {
    let brew = brew.display();
    format!("{brew} update && {brew} upgrade --cask perilune")
}

/// What the notice says of a newer version.
fn announcement(latest: Version, current: Version, homebrew: bool) -> String {
    let told = format!("Perilune {latest} is out. You have {current}.");
    if homebrew {
        format!("{told} Update installs it with brew in a new tab.")
    } else {
        told
    }
}

pub fn subscription(app: &App) -> Subscription<Message> {
    if app.config.app.check_for_updates {
        time::every(TICK).map(|_| Message::UpdateTick)
    } else {
        Subscription::none()
    }
}

/// What a finished check leads to.
#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    /// Tell of this version; when asked, in place of any notice showing.
    Announce(Version),
    Say(String),
    Log(String),
    Nothing,
}

/// A check someone asked for always answers; an automatic one speaks only of a version
/// not yet told of, and not at all once checks are turned off.
fn outcome(
    result: Result<Version, String>,
    asked: bool,
    on: bool,
    state: &CheckState,
    current: Version,
) -> Outcome {
    match result {
        Ok(latest) if asked && latest > current => Outcome::Announce(latest),
        _ if !(asked || on) => Outcome::Nothing,
        Ok(latest) if state.worth_announcing(latest, current) => Outcome::Announce(latest),
        Ok(_) if asked => Outcome::Say(format!("Perilune {current} is the latest version.")),
        Ok(_) => Outcome::Nothing,
        Err(err) if asked => Outcome::Say(format!("Could not check for updates: {err}")),
        Err(err) => Outcome::Log(err),
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

impl App {
    /// Checks if one is due and checks are on; `asked` checks at once and always answers.
    pub fn check_for_updates(&mut self, asked: bool) -> Task<Message> {
        if !self
            .updates
            .begin(asked, self.config.app.check_for_updates, now())
        {
            return Task::none();
        }
        Task::perform(
            async {
                tokio::task::spawn_blocking(|| check::check(Path::new(CURL)))
                    .await
                    .unwrap_or_else(|err| Err(format!("the check stopped: {err}")))
            },
            Message::UpdateChecked,
        )
    }

    pub fn on_update_checked(&mut self, result: Result<Version, String>) {
        let on = self.config.app.check_for_updates;
        self.updates.finish(result, on, now(), &mut self.notice);
    }

    /// Every way of putting the notice away comes here, so a version found meanwhile is
    /// told of next.
    pub fn dismiss_notice(&mut self) {
        self.notice = None;
        let on = self.config.app.check_for_updates;
        self.updates.notice_gone(on, &mut self.notice);
    }

    /// Turning checks on checks if one is due; turning them off forgets a version waiting.
    pub fn on_update_setting(&mut self, was_on: bool) -> Task<Message> {
        match (was_on, self.config.app.check_for_updates) {
            (false, true) => self.check_for_updates(false),
            (true, false) => {
                self.updates.waiting = None;
                Task::none()
            }
            _ => Task::none(),
        }
    }

    /// Updates a Homebrew copy in a new tab of `window`, or of a new window, where brew's
    /// progress and any question it asks show. Other copies get the release page.
    pub fn install_update(&mut self, window: Option<window::Id>) -> Task<Message> {
        let Some(brew) = &self.updates.brew else {
            self.view_release();
            return Task::none();
        };
        let mut options = self.spawn_options(None);
        options.typed_command = Some(upgrade_command(brew));
        // Started once, so the buttons offering it go rather than start brew twice.
        self.updates.found = None;
        let offered = self.notice.as_ref().and_then(|notice| notice.action);
        if offered.is_some_and(|(_, action)| action == AppAction::InstallUpdate) {
            self.dismiss_notice();
        }
        // A window still opening has no tabs yet, and the pane queued for it would
        // replace the new tab.
        let window = window.filter(|window| {
            self.windows
                .get(window)
                .is_some_and(|state| !state.tabs.is_empty())
        });
        let Some(window) = window else {
            let pane = self.start_pane(Origin::New(Box::new(options)), None);
            self.pending_adopt.push_back(Adopted::Pane(pane));
            return self.open_window();
        };
        // A floating pane over the window would hide brew and take its keys.
        self.close_floating(window);
        let pane = self.spawn_pane(window, options);
        if let Some(state) = self.windows.get_mut(&window) {
            state.add_tab(pane);
        }
        self.save_layout();
        window::gain_focus(window)
    }

    pub fn view_release(&mut self) {
        if let Err(err) = crate::input::open_link(RELEASE_PAGE, false) {
            self.notice = Some(format!("Could not open the release page: {err}").into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_000_000;

    fn version(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    fn told_of(text: &str) -> CheckState {
        CheckState {
            last_checked: Some(1),
            announced: Some(text.into()),
        }
    }

    fn other() -> Option<Notice> {
        Some("Something else.".into())
    }

    fn says(notice: &Option<Notice>) -> &str {
        notice.as_ref().map_or("", |notice| notice.text.as_str())
    }

    #[test]
    fn an_asked_check_always_answers() {
        let current = version("0.1.5");
        let none = CheckState::default();
        assert_eq!(
            outcome(
                Ok(version("0.1.6")),
                true,
                false,
                &told_of("0.1.6"),
                current
            ),
            Outcome::Announce(version("0.1.6"))
        );
        assert_eq!(
            outcome(Ok(current), true, false, &none, current),
            Outcome::Say("Perilune 0.1.5 is the latest version.".into())
        );
        assert_eq!(
            outcome(Err("offline".into()), true, true, &none, current),
            Outcome::Say("Could not check for updates: offline".into())
        );
    }

    #[test]
    fn an_automatic_check_speaks_only_of_news() {
        let current = version("0.1.5");
        let none = CheckState::default();
        assert_eq!(
            outcome(Ok(version("0.1.6")), false, true, &none, current),
            Outcome::Announce(version("0.1.6"))
        );
        assert_eq!(
            outcome(
                Ok(version("0.1.6")),
                false,
                true,
                &told_of("0.1.6"),
                current
            ),
            Outcome::Nothing
        );
        assert_eq!(
            outcome(Ok(version("0.1.4")), false, true, &none, current),
            Outcome::Nothing
        );
        assert_eq!(
            outcome(Err("offline".into()), false, true, &none, current),
            Outcome::Log("offline".into())
        );
        assert_eq!(
            outcome(Ok(version("0.1.6")), false, false, &none, current),
            Outcome::Nothing
        );
    }

    #[test]
    fn checks_start_when_due_or_asked_and_never_twice() {
        let mut updates = Updates::default();
        updates.state.last_checked = Some(NOW);
        assert!(!updates.begin(false, true, NOW));
        assert!(!updates.begin(false, false, NOW + 2 * check::CHECK_EVERY.as_secs()));
        assert!(updates.begin(false, true, NOW + check::CHECK_EVERY.as_secs()));
        assert!(!updates.begin(true, true, NOW));
        let mut notice = None;
        updates.finish(Ok(Version::current()), true, NOW, &mut notice);
        assert!(
            says(&notice).ends_with("is the latest version."),
            "{notice:?}"
        );
        assert_eq!(updates.state.last_checked, Some(NOW));
        assert!(updates.begin(true, false, NOW));
    }

    #[test]
    fn a_version_found_behind_another_notice_waits_for_it() {
        let mut updates = Updates::default();
        let mut notice = other();
        assert!(updates.begin(false, true, NOW));
        updates.finish(Ok(version("999.0.0")), true, NOW, &mut notice);
        assert_eq!(says(&notice), "Something else.");
        let mut notice = None;
        updates.notice_gone(true, &mut notice);
        assert!(
            says(&notice).starts_with("Perilune 999.0.0 is out."),
            "{notice:?}"
        );
        assert_eq!(updates.state.announced.as_deref(), Some("999.0.0"));
        let mut notice = None;
        assert!(updates.begin(false, true, NOW + check::CHECK_EVERY.as_secs()));
        updates.finish(Ok(version("999.0.0")), true, NOW, &mut notice);
        assert_eq!(notice, None);
    }

    #[test]
    fn asking_puts_the_news_in_place_of_another_notice() {
        let mut updates = Updates::default();
        updates.state.announced = Some("999.0.0".into());
        let mut notice = other();
        assert!(updates.begin(true, false, NOW));
        updates.finish(Ok(version("999.0.0")), false, NOW, &mut notice);
        assert!(
            says(&notice).starts_with("Perilune 999.0.0 is out."),
            "{notice:?}"
        );
    }

    #[test]
    fn settings_shows_what_an_asked_check_found() {
        let mut updates = Updates::default();
        let current = Version::current();
        assert_eq!(updates.status(), format!("You have Perilune {current}."));
        let mut notice = None;
        assert!(updates.begin(true, true, NOW));
        assert!(updates.checking());
        updates.finish(Ok(current), true, NOW, &mut notice);
        assert!(!updates.checking());
        assert_eq!(
            updates.status(),
            format!("Perilune {current} is the latest version.")
        );
        assert!(updates.begin(true, true, NOW));
        updates.finish(Err("offline".into()), true, NOW, &mut notice);
        assert_eq!(updates.status(), "Could not check for updates: offline");
        assert!(updates.begin(true, true, NOW));
        updates.finish(Ok(version("999.0.0")), true, NOW, &mut notice);
        assert_eq!(
            updates.status(),
            format!("Perilune 999.0.0 is out. You have {current}.")
        );
    }

    #[test]
    fn settings_hears_of_news_from_an_automatic_check_only() {
        let mut updates = Updates::default();
        let current = Version::current();
        let mut notice = other();
        assert!(updates.begin(false, true, NOW));
        updates.finish(Ok(current), true, NOW, &mut notice);
        assert_eq!(updates.status(), format!("You have Perilune {current}."));
        assert!(updates.begin(false, true, NOW + check::CHECK_EVERY.as_secs()));
        updates.finish(Ok(version("999.0.0")), true, NOW, &mut notice);
        assert_eq!(says(&notice), "Something else.", "the news waits its turn");
        assert!(
            updates.status().starts_with("Perilune 999.0.0 is out."),
            "{}",
            updates.status()
        );
    }

    #[test]
    fn a_copy_from_homebrew_is_told_what_update_runs() {
        let (latest, current) = (version("0.1.8"), version("0.1.7"));
        assert_eq!(
            announcement(latest, current, false),
            "Perilune 0.1.8 is out. You have 0.1.7."
        );
        assert_eq!(
            announcement(latest, current, true),
            "Perilune 0.1.8 is out. You have 0.1.7. Update installs it with brew in a new tab."
        );
        assert_eq!(
            upgrade_command(Path::new("/opt/homebrew/bin/brew")),
            "/opt/homebrew/bin/brew update && /opt/homebrew/bin/brew upgrade --cask perilune"
        );
    }

    #[test]
    fn only_the_casks_own_copy_is_updated_with_its_brew() {
        let prefix = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let prefixes = [elsewhere.path(), prefix.path()];
        let app = Path::new("/Applications/Perilune.app");
        let cask_copy = app.join("Contents/MacOS/perilune");
        assert_eq!(cask_brew(&prefixes, &cask_copy, app), None);
        std::fs::create_dir_all(prefix.path().join("Caskroom/perilune/0.1.7")).unwrap();
        assert_eq!(
            cask_brew(&prefixes, &cask_copy, app),
            Some(prefix.path().join("bin/brew"))
        );
        let build = Path::new("/Users/someone/perilune/target/debug/perilune");
        assert_eq!(cask_brew(&prefixes, build, app), None, "a build elsewhere");
    }

    #[test]
    fn news_offers_update_to_a_homebrew_copy_and_the_release_page_to_others() {
        let found = |brew: Option<PathBuf>| {
            let mut updates = Updates {
                brew,
                ..Updates::default()
            };
            assert!(!updates.can_install(), "nothing found yet");
            let mut notice = None;
            assert!(updates.begin(true, true, NOW));
            updates.finish(Ok(version("999.0.0")), true, NOW, &mut notice);
            (
                updates.can_install(),
                notice.and_then(|notice| notice.action),
            )
        };
        assert_eq!(
            found(None),
            (false, Some(("View Release", AppAction::ViewRelease)))
        );
        assert_eq!(
            found(Some("/opt/homebrew/bin/brew".into())),
            (true, Some(("Update", AppAction::InstallUpdate)))
        );
    }

    #[test]
    fn news_told_of_before_still_shows_in_settings() {
        let mut updates = Updates {
            brew: Some("/opt/homebrew/bin/brew".into()),
            state: told_of("999.0.0"),
            ..Updates::default()
        };
        let mut notice = None;
        assert!(updates.begin(false, true, NOW + check::CHECK_EVERY.as_secs()));
        updates.finish(Ok(version("999.0.0")), true, NOW, &mut notice);
        assert_eq!(notice, None, "told of once already");
        assert!(updates.can_install());
        assert!(
            updates.status().starts_with("Perilune 999.0.0 is out."),
            "{}",
            updates.status()
        );
    }

    #[test]
    fn a_withdrawn_release_takes_update_away() {
        let mut updates = Updates {
            brew: Some("/opt/homebrew/bin/brew".into()),
            ..Updates::default()
        };
        let mut notice = None;
        assert!(updates.begin(true, true, NOW));
        updates.finish(Ok(version("999.0.0")), true, NOW, &mut notice);
        assert!(updates.can_install());
        assert!(updates.begin(true, true, NOW));
        updates.finish(Err("offline".into()), true, NOW, &mut notice);
        assert!(updates.can_install(), "a failed check knows no better");
        assert!(updates.begin(true, true, NOW));
        updates.finish(Ok(Version::current()), true, NOW, &mut notice);
        assert!(!updates.can_install());
        assert!(updates.status().ends_with("is the latest version."));
    }

    #[test]
    fn being_up_to_date_offers_no_update() {
        let mut updates = Updates {
            brew: Some("/opt/homebrew/bin/brew".into()),
            ..Updates::default()
        };
        let mut notice = None;
        assert!(updates.begin(true, true, NOW));
        updates.finish(Ok(Version::current()), true, NOW, &mut notice);
        assert!(!updates.can_install());
    }

    #[test]
    fn turning_checks_off_forgets_a_waiting_version() {
        let mut updates = Updates::default();
        let mut notice = other();
        assert!(updates.begin(false, true, NOW));
        updates.finish(Ok(version("999.0.0")), true, NOW, &mut notice);
        let mut notice = None;
        updates.notice_gone(false, &mut notice);
        assert_eq!(notice, None);
        updates.notice_gone(true, &mut notice);
        assert_eq!(notice, None);
    }
}
