// Gamepad Shell - Ubuntu Store catalog (gamepad-game-store)
//
// Fetches and caches the curated game catalog published at
// kenvandine/gamepad-game-store (see that repo's README for the
// `catalog.json` schema), reconciles it against what snapd reports as
// actually installed (snapd_client::list_installed()), and drives
// install/remove through snapd_client's REST client - never the `snap`
// CLI, so no sudo/polkit prompt ever appears (see snapd_client.rs's own
// doc comment on the `snapd-control` trust model this relies on).
//
// Deliberately a curated catalog rather than a live Snap Store search
// (`GET /v2/find`): every entry here has actually been run on
// gamepad-shell hardware (controller input via `joystick`, Wayland
// output, on-screen legibility) - the whole point per this feature's
// design is "smaller, tested list" over "everything published", the same
// tradeoff kenvandine/nimbus-app-store makes for the Nimbus appliance.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::path::PathBuf;
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::time::Duration;

use crate::i18n::{fmt, gettext};
use crate::snapd_client;

/// Raw github-hosted catalog - override-able via
/// `GAMEPAD_SHELL_STORE_CATALOG_URL` for local testing against a fork or
/// a not-yet-merged PR branch, the same escape hatch
/// device_profile.rs's own profile-file loading gives testers.
const DEFAULT_CATALOG_URL: &str =
    "https://raw.githubusercontent.com/kenvandine/gamepad-game-store/main/catalog.json";

/// This snap's own slot name for `connect_game_interfaces()`'s `wayland`
/// connection - see snap/snapcraft.yaml's `wayland` slot.
const SHELL_SNAP_NAME: &str = "gamepad-shell";

fn catalog_url() -> String {
    std::env::var("GAMEPAD_SHELL_STORE_CATALOG_URL").unwrap_or_else(|_| DEFAULT_CATALOG_URL.to_string())
}

/// One screenshot entry from the catalog - only `url` matters to the UI,
/// `path` is catalog-repo-relative and not used at runtime.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct Screenshot {
    #[serde(default)]
    pub url: String,
}

/// One game as `catalog.json` describes it - see gamepad-game-store's
/// README for the authoritative schema; fields this UI never reads
/// (`links.store_page`, `install_flags` beyond `--classic`, ...) are
/// still captured via `#[serde(default)]` tolerance rather than named,
/// so an unfamiliar-but-harmless new field never breaks parsing.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct CatalogGame {
    pub name: String,
    pub title: String,
    pub summary: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub license: String,
    #[serde(default)]
    pub confinement: String,
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(default)]
    pub icon_url: String,
    #[serde(default)]
    pub screenshots: Vec<Screenshot>,
    #[serde(default)]
    pub publisher: String,
    #[serde(default = "default_channel")]
    pub channel: String,
    #[serde(default)]
    pub install_flags: Vec<String>,
    #[serde(default)]
    pub interfaces_to_connect: Vec<String>,
    /// Whether the Store UI offers a Remove action at all - `false` for
    /// games that ship as part of the device's seed model (see this
    /// feature's design goal: "games that were part of the model for the
    /// Ubuntu Core appliance should not be removable"). Defaults to
    /// `true` so a hand-authored catalog entry missing this field fails
    /// open toward "removable", not toward silently un-removable.
    #[serde(default = "default_true")]
    pub removable: bool,
    #[serde(default)]
    pub builtin: bool,
}

fn default_channel() -> String {
    "stable".to_string()
}

fn default_true() -> bool {
    true
}

impl CatalogGame {
    pub fn classic(&self) -> bool {
        self.install_flags.iter().any(|f| f == "--classic")
    }
}

#[derive(Debug, Clone, serde::Deserialize)]
struct Catalog {
    /// Not surfaced anywhere yet - the Store view's title is hardcoded to
    /// "Store" (see main.rs's `View::Store` arm) rather than read from
    /// the catalog, so this only exists to document the schema
    /// completely; kept rather than dropped so a future need doesn't
    /// require re-adding it and re-verifying the field name.
    #[allow(dead_code)]
    #[serde(default)]
    store_name: String,
    #[serde(default)]
    games: Vec<CatalogGame>,
}

/// Where the last-fetched catalog is cached, so the Store view has
/// something to show (and search) immediately on open, and anything at
/// all if the device is offline - refreshed in the background every time
/// the view opens (see `fetch_async()`'s caller in app_store_ui.rs).
fn cache_path() -> PathBuf {
    let base = glib::user_cache_dir();
    base.join("gamepad-shell").join("store-catalog.json")
}

/// Whether a given catalog game is currently installed, per the last
/// `snapd_client::list_installed()` snapshot passed in by the caller
/// (app_store_ui.rs refreshes this whenever the Store view opens, not on
/// every redraw - installs/removes are the only things that change it,
/// and both already trigger their own refresh on completion).
pub fn is_installed(installed: &[snapd_client::InstalledSnap], game: &CatalogGame) -> bool {
    installed.iter().any(|s| s.name == game.name)
}

/// Whether `game` should be offered a Remove action - the authoritative
/// check is "is this snap part of the device's model assertion" (see
/// `snapd_client::list_model_snaps()`), not the catalog's own hand-
/// authored `removable` flag: a side-loaded build of a model snap has a
/// different revision than the store's, so a catalog entry keyed on
/// "removable: false" can drift out of sync with what's actually seeded,
/// which is exactly the bug this replaces. Falls back to the catalog's
/// `removable` flag when `model_snaps` is empty - `list_model_snaps()`
/// failing (old gamepadd, no snapd, a nested dev-mode session) should
/// not silently make every seeded game removable.
pub fn is_removable(model_snaps: &[String], game: &CatalogGame) -> bool {
    if model_snaps.is_empty() {
        return game.removable;
    }
    !model_snaps.iter().any(|n| n == &game.name)
}

/// Loads whatever catalog is on disk from the last successful fetch, if
/// any - `None` on first run before any fetch has ever completed.
pub fn load_cached() -> Option<Vec<CatalogGame>> {
    let bytes = std::fs::read(cache_path()).ok()?;
    let catalog: Catalog = serde_json::from_slice(&bytes).ok()?;
    Some(catalog.games)
}

/// Result delivered back from `fetch_async()`'s background thread - see
/// that function's doc comment for why this is a channel rather than a
/// callback (the same "GTK closures are not Send" constraint
/// bluetooth_manager.rs's own channel exists for).
pub enum FetchResult {
    Ok(Vec<CatalogGame>),
    Err(String),
}

/// Fetches `catalog.json` on a background thread (blocking network I/O
/// has no business on the GTK main thread) and delivers the parsed
/// result - or an error string for a one-line banner - over the returned
/// channel. Callers drain it with a `glib::timeout_add_local` poll loop,
/// the same `CHANNEL_POLL` cadence every other manager in this codebase
/// uses for its own background-thread channel.
pub fn fetch_async() -> Receiver<FetchResult> {
    let (tx, rx): (SyncSender<FetchResult>, Receiver<FetchResult>) = sync_channel(1);
    std::thread::spawn(move || {
        let result = fetch_blocking();
        let _ = tx.send(result);
    });
    rx
}

fn fetch_blocking() -> FetchResult {
    let url = catalog_url();
    let agent = ureq_get(&url);
    match agent {
        Ok(body) => match serde_json::from_str::<Catalog>(&body) {
            Ok(catalog) => {
                if let Some(parent) = cache_path().parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let _ = std::fs::write(cache_path(), &body);
                FetchResult::Ok(catalog.games)
            }
            Err(e) => FetchResult::Err(fmt(&gettext("could not parse catalog: {error}"), &[("error", &e)])),
        },
        Err(e) => FetchResult::Err(e),
    }
}

/// Plain blocking HTTPS GET for the (small, one-shot-per-Store-visit)
/// catalog fetch - `soup3`'s async API expects a running GLib main loop,
/// which this background thread deliberately does not have (see
/// `fetch_async()`'s doc comment), so this drives libsoup's synchronous
/// `send_and_read()` instead, exactly as documented as supported off the
/// main thread for exactly this "worker thread" use case.
fn ureq_get(url: &str) -> Result<String, String> {
    use soup::prelude::*;
    let message = soup::Message::new("GET", url).map_err(|e| e.to_string())?;
    let session = soup::Session::new();
    let bytes = session
        .send_and_read(&message, gio::Cancellable::NONE)
        .map_err(|e| e.to_string())?;
    String::from_utf8(bytes.to_vec()).map_err(|e| e.to_string())
}

/// Live progress for one in-flight install/remove - polled from the
/// background thread `start_install()`/`start_remove()` spawn, drained by
/// app_store_ui.rs the same channel-polling way as `fetch_async()`.
pub enum InstallEvent {
    Progress { label: String, done: u64, total: u64 },
    Done,
    Error(String),
}

/// Rewrites a raw error from gamepadd's Store API into something a
/// controller-only user (or whoever's on the other end of a support
/// request) can actually act on.
///
/// Two real cases show up here in practice, confirmed against an actual
/// device (see this feature's design notes / commit history for the raw
/// `nc`/`curl` transcripts this diagnosis is based on, not just reading
/// snapd's source):
///
/// - `"could not reach gamepadd"` (this module's own `SnapdError::Connect`
///   text) - gamepadd isn't running or the shell's `dbus-gamepadd-client`
///   plug isn't connected. Since install/remove now happen inside
///   gamepadd (a real-root system daemon - see `gamepadd/src/snapd_client.rs`'s
///   own module doc comment for why: snapd's `authenticatedAccess` check
///   on `POST /v2/snaps/{name}` requires peer UID 0, a macaroon user, or
///   polkit, and `snapd-control` alone does *not* satisfy it for a
///   non-root process, confirmed live), this is the new most-likely
///   failure mode from the shell's point of view.
/// - a literal `"access denied"` from snapd itself - now only reachable
///   if gamepadd's own AppArmor confinement is missing the
///   `snapd-control` rule, i.e. that plug (declared snap-wide, but
///   consumed by the `gamepadd` app since the architecture fix) has not
///   been connected. Still worth calling out by name since the fix is
///   the same one-line `snap connect` command as before.
pub fn explain_snapd_error(raw: &str) -> String {
    if raw.to_ascii_lowercase().contains("access denied") {
        fmt(
            &gettext(
                "{error} — the snapd-control interface is not connected yet. Run `snap connect gamepad-shell:snapd-control` once during device setup, then try again.",
            ),
            &[("error", &raw)],
        )
    } else {
        raw.to_string()
    }
}

/// `explain_snapd_error()` for a client-side failure. "gamepadd is
/// unreachable" is recognized by its variant, not its (translated) text.
pub fn explain_snapd_failure(error: &snapd_client::SnapdError) -> String {
    match error {
        snapd_client::SnapdError::Connect(_) => fmt(
            &gettext(
                "{error} — the gamepadd service isn't responding. Check that it's running (`systemctl status snap.gamepad-shell.gamepadd`) and try again.",
            ),
            &[("error", error)],
        ),
        snapd_client::SnapdError::Call(raw) => explain_snapd_error(raw),
    }
}

/// Installs `game`, then best-effort connects `wayland`, `x11` and
/// `joystick` (always, regardless of what the catalog entry lists) plus
/// anything else the catalog entry lists, once the install change is
/// ready - see `connect_game_interfaces()`. Runs entirely on a
/// background thread; the returned channel is how the UI shows the
/// progress bar this feature's design calls for.
pub fn start_install(game: CatalogGame) -> Receiver<InstallEvent> {
    let (tx, rx) = sync_channel(8);
    std::thread::spawn(move || run_install(&game, &tx));
    rx
}

fn run_install(game: &CatalogGame, tx: &SyncSender<InstallEvent>) {
    let change_id = match snapd_client::start_install(&game.name, &game.channel, game.classic()) {
        Ok(id) => id,
        Err(e) => {
            let _ = tx.send(InstallEvent::Error(explain_snapd_failure(&e)));
            return;
        }
    };

    loop {
        match snapd_client::poll_change(&change_id) {
            Ok(progress) => {
                if let Some(err) = progress.err {
                    let _ = tx.send(InstallEvent::Error(explain_snapd_error(&err)));
                    return;
                }
                let _ = tx.send(InstallEvent::Progress {
                    label: progress.label,
                    done: progress.done,
                    total: progress.total,
                });
                if progress.ready {
                    break;
                }
            }
            Err(e) => {
                let _ = tx.send(InstallEvent::Error(explain_snapd_failure(&e)));
                return;
            }
        }
        std::thread::sleep(Duration::from_millis(400));
    }

    connect_game_interfaces(game);
    let _ = tx.send(InstallEvent::Done);
}

/// `snap connect <game>:wayland gamepad-shell:wayland`,
/// `snap connect <game>:x11 gamepad-shell:x11` (Xwayland, spawned by the
/// gamepad-compositor - see snapcraft.yaml's `x11` slot) and
/// `snap connect <game>:joystick` (core's own slot - unspecified target
/// resolves to it, same as a bare `snap connect foo:joystick` on the
/// command line) - see this feature's design goal on always wiring these
/// after install. `wayland`, `joystick` and `x11` are always attempted
/// regardless of what the remote catalog.json entry lists, since a game
/// missing `x11` there (as supertux's entry originally did) would
/// otherwise fail SDL's UDEV init at launch - see this repo's own
/// debugging history. Best-effort: a game snap that does not declare a
/// given plug (unlikely for `wayland`, plausible for a game with no
/// physical-controller support) fails that one connection harmlessly -
/// see snapd_client::connect_interface()'s own doc comment.
fn connect_game_interfaces(game: &CatalogGame) {
    let mut interfaces: Vec<String> = vec!["wayland".to_string(), "joystick".to_string(), "x11".to_string()];
    for iface in &game.interfaces_to_connect {
        if !interfaces.contains(iface) {
            interfaces.push(iface.clone());
        }
    }

    for iface in &interfaces {
        let result = match iface.as_str() {
            "wayland" => snapd_client::connect_interface(&game.name, "wayland", SHELL_SNAP_NAME, "wayland"),
            "x11" => snapd_client::connect_interface(&game.name, "x11", SHELL_SNAP_NAME, "x11"),
            "joystick" => snapd_client::connect_interface(&game.name, "joystick", "core", "joystick"),
            other => snapd_client::connect_interface(&game.name, other, "core", other),
        };
        if let Err(e) = result {
            tracing::debug!(game = %game.name, interface = %iface, error = %e, "interface connect failed (best-effort)");
        }
    }
}

/// Removes `game` - callers (app_store_ui.rs) must only offer this once
/// `is_removable()` returns `true`; nothing below re-checks that, matching
/// snapd_client::start_remove()'s own doc comment on where that policy
/// boundary lives.
pub fn start_remove(game: CatalogGame) -> Receiver<InstallEvent> {
    let (tx, rx) = sync_channel(8);
    std::thread::spawn(move || {
        let change_id = match snapd_client::start_remove(&game.name) {
            Ok(id) => id,
            Err(e) => {
                let _ = tx.send(InstallEvent::Error(explain_snapd_failure(&e)));
                return;
            }
        };
        loop {
            match snapd_client::poll_change(&change_id) {
                Ok(progress) => {
                    if let Some(err) = progress.err {
                        let _ = tx.send(InstallEvent::Error(explain_snapd_error(&err)));
                        return;
                    }
                    let _ = tx.send(InstallEvent::Progress {
                        label: progress.label,
                        done: progress.done,
                        total: progress.total,
                    });
                    if progress.ready {
                        break;
                    }
                }
                Err(e) => {
                    let _ = tx.send(InstallEvent::Error(explain_snapd_failure(&e)));
                    return;
                }
            }
            std::thread::sleep(Duration::from_millis(400));
        }
        let _ = tx.send(InstallEvent::Done);
    });
    rx
}

/// Whether snapd is reachable at all - gates whether the Store view even
/// offers install/remove (see snapd_client::is_available()'s own doc
/// comment for when it is not, e.g. a nested dev-mode session).
pub fn snapd_available() -> bool {
    snapd_client::is_available()
}

/// Search relevance score for `query` against one catalog game - lower
/// is better (like a sort key), `None` means "does not match at all" and
/// the caller filters it out entirely. Name beats summary beats
/// description per this feature's design; within each field, an exact
/// match beats a prefix match beats a plain substring match. This is a
/// synchronous, in-memory scan over the (small, dozens-not-thousands)
/// cached catalog - fast enough to re-run on every keystroke with no
/// separate index needed, per this feature's "search should be quick"
/// goal.
pub fn search_score(game: &CatalogGame, query: &str) -> Option<u32> {
    let query = query.trim().to_ascii_lowercase();
    if query.is_empty() {
        return Some(0);
    }

    let fields: [(&str, u32); 3] = [
        (&game.title, 0),
        (&game.summary, 100),
        (&game.description, 200),
    ];

    for (field, field_base) in fields {
        let field_lower = field.to_ascii_lowercase();
        if field_lower == query {
            return Some(field_base);
        }
        if field_lower.starts_with(&query) {
            return Some(field_base + 10);
        }
        if field_lower.contains(&query) {
            return Some(field_base + 20);
        }
    }
    None
}

/// Filters and sorts `games` for `query` - empty query returns every game
/// sorted alphabetically by title (this feature's "default view is an
/// alphabetical browse" goal); a non-empty query returns only matches,
/// best `search_score()` first, title ties broken alphabetically.
pub fn filter_and_sort<'a>(games: &'a [CatalogGame], query: &str) -> Vec<&'a CatalogGame> {
    if query.trim().is_empty() {
        let mut all: Vec<&CatalogGame> = games.iter().collect();
        all.sort_by(|a, b| a.title.to_ascii_lowercase().cmp(&b.title.to_ascii_lowercase()));
        return all;
    }

    let mut scored: Vec<(u32, &CatalogGame)> = games
        .iter()
        .filter_map(|g| search_score(g, query).map(|score| (score, g)))
        .collect();
    scored.sort_by(|(score_a, a), (score_b, b)| {
        score_a.cmp(score_b).then_with(|| a.title.to_ascii_lowercase().cmp(&b.title.to_ascii_lowercase()))
    });
    scored.into_iter().map(|(_, g)| g).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(name: &str, title: &str, summary: &str, description: &str) -> CatalogGame {
        CatalogGame {
            name: name.to_string(),
            title: title.to_string(),
            summary: summary.to_string(),
            description: description.to_string(),
            version: String::new(),
            license: String::new(),
            confinement: String::new(),
            categories: vec![],
            icon_url: String::new(),
            screenshots: vec![],
            publisher: String::new(),
            channel: "stable".to_string(),
            install_flags: vec![],
            interfaces_to_connect: vec![],
            removable: true,
            builtin: false,
        }
    }

    #[test]
    fn empty_query_sorts_alphabetically() {
        let games = vec![
            game("zeta", "Zeta Quest", "", ""),
            game("antsy", "Antsy Alien Attack Pico", "", ""),
        ];
        let result = filter_and_sort(&games, "");
        assert_eq!(result[0].name, "antsy");
        assert_eq!(result[1].name, "zeta");
    }

    #[test]
    fn name_match_beats_description_match() {
        let games = vec![
            game("has-desc", "Some Game", "summary", "mentions antsy somewhere"),
            game("antsy-alien-attack-pico", "Antsy Alien Attack Pico", "shoot em up", ""),
        ];
        let result = filter_and_sort(&games, "antsy");
        assert_eq!(result[0].name, "antsy-alien-attack-pico");
        assert_eq!(result[1].name, "has-desc");
    }

    #[test]
    fn non_matching_query_excludes_game() {
        let games = vec![game("a", "Alpha", "summary", "description")];
        assert!(filter_and_sort(&games, "zzz-no-match").is_empty());
    }

    #[test]
    fn removable_defaults_true_when_absent_from_json() {
        let json = r#"{"name":"foo","title":"Foo","summary":"s"}"#;
        let parsed: CatalogGame = serde_json::from_str(json).unwrap();
        assert!(parsed.removable);
        assert!(!parsed.builtin);
        assert_eq!(parsed.channel, "stable");
    }

    #[test]
    fn is_removable_checks_model_snaps_over_catalog_flag() {
        let model_snaps = vec!["pc-kernel".to_string(), "seeded-game".to_string()];
        let seeded = game("seeded-game", "Seeded Game", "", "");
        let mut catalog_says_removable = game("seeded-game", "Seeded Game", "", "");
        catalog_says_removable.removable = true;
        assert!(!is_removable(&model_snaps, &seeded));
        assert!(!is_removable(&model_snaps, &catalog_says_removable));

        let not_seeded = game("other-game", "Other Game", "", "");
        assert!(is_removable(&model_snaps, &not_seeded));
    }

    #[test]
    fn is_removable_falls_back_to_catalog_flag_when_model_unavailable() {
        let mut not_removable = game("foo", "Foo", "", "");
        not_removable.removable = false;
        assert!(!is_removable(&[], &not_removable));

        let removable = game("bar", "Bar", "", "");
        assert!(is_removable(&[], &removable));
    }

    #[test]
    fn builtin_non_removable_game_parses() {
        let json = r#"{"name":"foo","title":"Foo","summary":"s","removable":false,"builtin":true}"#;
        let parsed: CatalogGame = serde_json::from_str(json).unwrap();
        assert!(!parsed.removable);
        assert!(parsed.builtin);
    }

    #[test]
    fn explain_snapd_error_adds_connect_hint_for_access_denied() {
        let explained = explain_snapd_error("access denied");
        assert!(explained.contains("access denied"));
        assert!(explained.contains("snap connect gamepad-shell:snapd-control"));
    }

    #[test]
    fn explain_snapd_error_leaves_other_messages_untouched() {
        assert_eq!(explain_snapd_error("snap not found"), "snap not found");
    }

    #[test]
    fn explain_snapd_failure_adds_gamepadd_hint_when_daemon_unreachable() {
        let explained = explain_snapd_failure(&snapd_client::SnapdError::Connect("timed out".into()));
        assert!(explained.contains("timed out"));
        assert!(explained.contains("systemctl status snap.gamepad-shell.gamepadd"));
        // Only the variant counts - a snapd message quoting the phrase is not a connect failure.
        assert_eq!(explain_snapd_error("could not reach gamepadd"), "could not reach gamepadd");
    }

    #[test]
    fn explain_snapd_failure_passes_call_errors_through_the_raw_explainer() {
        let explained = explain_snapd_failure(&snapd_client::SnapdError::Call("access denied".into()));
        assert!(explained.contains("snap connect gamepad-shell:snapd-control"));
    }
}
