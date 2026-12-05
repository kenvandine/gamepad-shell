// Gamepad Shell - first-boot setup: steps and persisted progress
//
// The pure half of the out-of-box experience (the widgets live in the
// binary crate's oobe_ui.rs): which step comes after which, and the two
// com.ubuntu.Gamepad keys that record progress.
//
//   Language -> Keyboard -> Network -> Timezone -> Pin -> Tutorial -> Done
//
// Network is passed over, in both directions, while the device is already
// online (Ethernet, or Wi-Fi that was set up before). Timezone always
// shows - geoip_manager may already have guessed it once Network is
// online, but it is worth a glance (or a correction) either way, and
// there is always a "Continue" to move past it without picking one.
// Network and Pin can both be skipped by the player; Language and
// Keyboard always have a sensible default already selected, so
// "Continue" is all they need. Tutorial is a short tour of the controls,
// touchscreen swipes and the Ubuntu Store, one `Lesson` per page; it too
// can be skipped.
//
// Choosing a language other than the one running restarts the shell (see
// language::restart_shell()) - every string, including those already
// built into the Home screen behind the setup, is then in the new
// language. `setup-step` is written before that restart so setup resumes
// at Keyboard rather than starting over.
//
// Existing installs upgrading to a shell with this setup are not sent
// through it: `migrate_existing_install()` marks setup complete if there
// is any sign the device has been used - any other setting changed from
// its default, or any of the state files the shell only writes once in
// use (app usage counts, UI scale, display layout, manual time settings).
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::path::Path;

use gio::prelude::*;

pub const COMPLETE_KEY: &str = "setup-complete";
pub const STEP_KEY: &str = "setup-step";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Language,
    Keyboard,
    Network,
    Timezone,
    Pin,
    Tutorial,
    Done,
}

impl Step {
    pub const ALL: [Step; 7] = [Step::Language, Step::Keyboard, Step::Network, Step::Timezone, Step::Pin, Step::Tutorial, Step::Done];

    /// The `setup-step` value.
    pub fn nick(self) -> &'static str {
        match self {
            Step::Language => "language",
            Step::Keyboard => "keyboard",
            Step::Network => "network",
            Step::Timezone => "timezone",
            Step::Pin => "pin",
            Step::Tutorial => "tutorial",
            Step::Done => "done",
        }
    }

    /// `None` for '' or anything unknown - the caller starts at Language.
    pub fn from_nick(nick: &str) -> Option<Step> {
        Step::ALL.into_iter().find(|step| step.nick() == nick)
    }

    /// Position among the steps, for the "Step n of m" progress dots.
    pub fn index(self) -> usize {
        Step::ALL.iter().position(|step| *step == self).expect("every step is in ALL")
    }

    fn raw_next(self) -> Option<Step> {
        Step::ALL.get(self.index() + 1).copied()
    }

    fn raw_back(self) -> Option<Step> {
        self.index().checked_sub(1).map(|i| Step::ALL[i])
    }

    fn skipped(self, online: bool) -> bool {
        self == Step::Network && online
    }

    /// The step after this one, or `None` from Done.
    pub fn next(self, online: bool) -> Option<Step> {
        let mut step = self.raw_next()?;
        while step.skipped(online) {
            step = step.raw_next()?;
        }
        Some(step)
    }

    /// The step B goes back to, or `None` from Language (and from Done:
    /// setup is finished by then, there is nothing to go back into).
    pub fn back(self, online: bool) -> Option<Step> {
        if self == Step::Done {
            return None;
        }
        let mut step = self.raw_back()?;
        while step.skipped(online) {
            step = step.raw_back()?;
        }
        Some(step)
    }

    /// Where a (re)started setup opens: the saved step, moved on past
    /// Network if that no longer applies.
    pub fn resume(saved: Option<Step>, online: bool) -> Step {
        let step = saved.unwrap_or(Step::Language);
        if step.skipped(online) {
            step.next(online).unwrap_or(Step::Done)
        } else {
            step
        }
    }
}

/// Whether first-boot setup should run, from the two keys and whether
/// the device shows signs of earlier use. Pure, for the tests below.
pub fn should_run(complete: bool, step_saved: bool, used_before: bool) -> bool {
    !complete && (step_saved || !used_before)
}

/// Developer/test override, for walking every setup screen over ssh for
/// screenshots (see tools/reset-oobe.sh): `Step::Network` normally skips
/// itself whenever the device is already online, which on a device set
/// up once for real also makes it unreachable - and turning Wi-Fi off to
/// force it on screen would cut the very ssh session being used to
/// capture it. A marker file (not a GSettings key - the same "capture
/// state a prior real setup run would never itself have written"
/// reasoning as `timezone-set-manually` et al.) disables only that one
/// skip; oobe_ui.rs still shows the Network screen's actual Wi-Fi state
/// (Connected and "Continue", if it really is connected) rather than
/// faking "offline".
const SHOW_ALL_STEPS_MARKER: &str = "oobe-show-all-steps";

pub fn show_all_steps() -> bool {
    state_dir().join(SHOW_ALL_STEPS_MARKER).exists()
}

fn state_dir() -> std::path::PathBuf {
    glib::user_state_dir().join("gamepad-shell")
}

// ------------------------------------------------------------- settings

fn settings() -> Option<gio::Settings> {
    crate::gamepad_settings::settings()
        .filter(|s| s.settings_schema().is_some_and(|schema| schema.has_key(COMPLETE_KEY) && schema.has_key(STEP_KEY)))
}

/// State files the shell writes only once the device is in use - see
/// the module doc comment.
const USE_MARKERS: &[&str] = &["usage.ini", "ui-scale", "display-layout", "timezone-set-manually", "ntp-set-manually"];

fn used_before(settings: &gio::Settings) -> bool {
    let customised = settings.settings_schema().is_some_and(|schema| {
        schema
            .list_keys()
            .iter()
            .any(|key| key != COMPLETE_KEY && key != STEP_KEY && settings.user_value(key).is_some())
    });
    let dir = state_dir();
    let device_used = std::fs::read_to_string(crate::device_settings::device_file()).is_ok_and(|text| !text.trim().is_empty());
    customised || device_used || USE_MARKERS.iter().any(|name| Path::new(&dir.join(name)).exists())
}

/// Whether the device's first-boot setup is done. Device-wide since
/// player profiles (device_settings.rs): a later player's account starts
/// with its own fresh settings, but the device is already set up. The
/// per-account key still counts, for runs without gamepadd.
fn complete(settings: &gio::Settings) -> bool {
    crate::device_settings::flag(crate::device_settings::SETUP_COMPLETE) || settings.boolean(COMPLETE_KEY)
}

fn record_complete(settings: &gio::Settings) {
    crate::gamepad_settings::logged(settings.set_boolean(COMPLETE_KEY, true));
    if let Err(error) = crate::device_settings::set_device_value(crate::device_settings::SETUP_COMPLETE, "true") {
        tracing::debug!(%error, "could not record setup as done device-wide");
    }
}

/// Decides, once at startup and before the shell writes any setting of
/// its own, whether this device still needs first-boot setup - marking
/// it complete for an existing install (see the module doc comment).
/// `false` without an installed schema: a development run should not be
/// stuck in setup it can never record finishing.
pub fn migrate_existing_install() -> bool {
    let Some(settings) = settings() else { return false };
    let step_saved = settings.user_value(STEP_KEY).is_some();
    if complete(&settings) {
        // Done device-wide, or only in this account: make sure both say
        // so (an install from before device-wide settings).
        if !settings.boolean(COMPLETE_KEY) || !crate::device_settings::flag(crate::device_settings::SETUP_COMPLETE) {
            record_complete(&settings);
        }
        return false;
    }
    let complete = false;
    let used = !step_saved && used_before(&settings);
    if should_run(complete, step_saved, used) {
        return true;
    }
    tracing::info!("existing install: marking first-boot setup as already done");
    record_complete(&settings);
    false
}

pub fn saved_step() -> Option<Step> {
    settings().and_then(|settings| Step::from_nick(&settings.string(STEP_KEY)))
}

/// Remembers `step` for a restarted shell; `false` if it can't be kept
/// (no settings schema, or the write failed).
pub fn save_step(step: Step) -> bool {
    let Some(settings) = settings() else { return false };
    match settings.set_string(STEP_KEY, step.nick()) {
        Ok(()) => true,
        Err(error) => {
            tracing::warn!(%error, "cannot save the setup step");
            false
        }
    }
}

pub fn mark_complete() {
    if let Some(settings) = settings() {
        record_complete(&settings);
        settings.reset(STEP_KEY);
    }
    // Finishing setup for real, screenshot run or not, is exactly when
    // this override has done its job - see its own doc comment.
    let _ = std::fs::remove_file(state_dir().join(SHOW_ALL_STEPS_MARKER));
}

/// One page of the Tutorial step, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lesson {
    /// D-pad, A, B, X, Y, LB/RB on the Home screen.
    Buttons,
    /// The Guide button and its chords (or, on a handheld whose
    /// touchscreen replaces them, what is left of it).
    Guide,
    /// Touchscreen edge swipes.
    Gestures,
    /// Installing games from the Ubuntu Store.
    Store,
}

impl Lesson {
    pub const ALL: [Lesson; 4] = [Lesson::Buttons, Lesson::Guide, Lesson::Gestures, Lesson::Store];
}

/// Where a Tutorial page turn lands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageTurn {
    Page(usize),
    /// Past the last page: on to the next setup step.
    NextStep,
    /// Before the first page: back to the previous setup step.
    PreviousStep,
}

/// Turning forward or back from `page` of `pages`.
pub fn turn_page(page: usize, pages: usize, forward: bool) -> PageTurn {
    if forward {
        if page + 1 < pages {
            PageTurn::Page(page + 1)
        } else {
            PageTurn::NextStep
        }
    } else if page == 0 || pages == 0 {
        PageTurn::PreviousStep
    } else {
        PageTurn::Page(page.min(pages) - 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nicks_round_trip() {
        for step in Step::ALL {
            assert_eq!(Step::from_nick(step.nick()), Some(step));
        }
        assert_eq!(Step::from_nick(""), None);
        assert_eq!(Step::from_nick("bogus"), None);
    }

    #[test]
    fn forward_offline() {
        let mut path = vec![Step::Language];
        while let Some(next) = path.last().unwrap().next(false) {
            path.push(next);
        }
        assert_eq!(path, Step::ALL);
    }

    #[test]
    fn forward_online_skips_network() {
        assert_eq!(Step::Keyboard.next(true), Some(Step::Timezone));
        assert_eq!(Step::Timezone.next(true), Some(Step::Pin));
        assert_eq!(Step::Pin.next(true), Some(Step::Tutorial));
        assert_eq!(Step::Tutorial.next(true), Some(Step::Done));
        assert_eq!(Step::Done.next(true), None);
    }

    #[test]
    fn back_navigation() {
        assert_eq!(Step::Language.back(false), None);
        assert_eq!(Step::Keyboard.back(false), Some(Step::Language));
        assert_eq!(Step::Timezone.back(false), Some(Step::Network));
        assert_eq!(Step::Timezone.back(true), Some(Step::Keyboard));
        assert_eq!(Step::Pin.back(false), Some(Step::Timezone));
        assert_eq!(Step::Pin.back(true), Some(Step::Timezone));
        assert_eq!(Step::Network.back(true), Some(Step::Keyboard));
        assert_eq!(Step::Tutorial.back(true), Some(Step::Pin));
        assert_eq!(Step::Done.back(false), None);
    }

    #[test]
    fn tutorial_pages() {
        let pages = Lesson::ALL.len();
        assert_eq!(turn_page(0, pages, true), PageTurn::Page(1));
        assert_eq!(turn_page(pages - 1, pages, true), PageTurn::NextStep);
        assert_eq!(turn_page(0, pages, false), PageTurn::PreviousStep);
        assert_eq!(turn_page(2, pages, false), PageTurn::Page(1));
        assert_eq!(turn_page(0, 0, true), PageTurn::NextStep);
        assert_eq!(turn_page(0, 0, false), PageTurn::PreviousStep);
    }

    #[test]
    fn resume() {
        assert_eq!(Step::resume(None, false), Step::Language);
        assert_eq!(Step::resume(Some(Step::Keyboard), true), Step::Keyboard);
        assert_eq!(Step::resume(Some(Step::Network), false), Step::Network);
        assert_eq!(Step::resume(Some(Step::Network), true), Step::Timezone);
    }

    #[test]
    fn run_decision() {
        // Fresh device.
        assert!(should_run(false, false, false));
        // Upgrade from a shell without setup, device already in use.
        assert!(!should_run(false, false, true));
        // Setup in progress (a language restart), even though choosing a
        // language itself changed a setting.
        assert!(should_run(false, true, true));
        // Done.
        assert!(!should_run(true, false, false));
        assert!(!should_run(true, true, true));
    }
}
