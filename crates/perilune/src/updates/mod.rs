//! Telling the user when a newer Perilune is out.

pub mod check;

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use iced::{Subscription, Task, time};
use perilune_config::{AppAction, Paths};

use crate::app::{App, Message};
use crate::dialog::Notice;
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
    /// This copy came from the Homebrew cask, so the notice says how to upgrade it.
    homebrew: bool,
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
            homebrew: running_from_homebrew(),
            ..Self::default()
        }
    }

    pub fn checking(&self) -> bool {
        self.checking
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
        match outcome(result, asked, on, &self.state, Version::current()) {
            Outcome::Announce(latest) => {
                if asked {
                    *notice = None;
                }
                self.answer = Some(announcement(latest, Version::current(), self.homebrew));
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
        *notice = Some(Notice {
            text: announcement(latest, Version::current(), self.homebrew),
            action: Some(("View Release", AppAction::ViewRelease)),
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

/// Whether this copy is the one the Homebrew cask installed, so `brew upgrade` updates it.
fn running_from_homebrew() -> bool {
    std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .is_ok_and(|exe| {
            installed_with_homebrew(&HOMEBREW_PREFIXES.map(Path::new), &exe, Path::new(CASK_APP))
        })
}

/// Whether `exe` runs from the cask's `app` while the cask is installed under a prefix.
fn installed_with_homebrew(prefixes: &[&Path], exe: &Path, app: &Path) -> bool {
    exe.starts_with(app)
        && prefixes
            .iter()
            .any(|prefix| prefix.join("Caskroom/perilune").is_dir())
}

/// What the notice says of a newer version.
fn announcement(latest: Version, current: Version, homebrew: bool) -> String {
    let told = format!("Perilune {latest} is out. You have {current}.");
    if homebrew {
        format!("{told} Run `brew upgrade --cask perilune` to update.")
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
    fn a_copy_from_homebrew_is_told_how_to_upgrade() {
        let (latest, current) = (version("0.1.8"), version("0.1.7"));
        assert_eq!(
            announcement(latest, current, false),
            "Perilune 0.1.8 is out. You have 0.1.7."
        );
        assert_eq!(
            announcement(latest, current, true),
            "Perilune 0.1.8 is out. You have 0.1.7. Run `brew upgrade --cask perilune` to update."
        );
    }

    #[test]
    fn only_the_casks_own_copy_is_told_to_use_homebrew() {
        let prefix = tempfile::tempdir().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let prefixes = [elsewhere.path(), prefix.path()];
        let app = Path::new("/Applications/Perilune.app");
        let cask_copy = app.join("Contents/MacOS/perilune");
        assert!(!installed_with_homebrew(&prefixes, &cask_copy, app));
        std::fs::create_dir_all(prefix.path().join("Caskroom/perilune/0.1.7")).unwrap();
        assert!(installed_with_homebrew(&prefixes, &cask_copy, app));
        let build = Path::new("/Users/someone/perilune/target/debug/perilune");
        assert!(
            !installed_with_homebrew(&prefixes, build, app),
            "a build elsewhere"
        );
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
