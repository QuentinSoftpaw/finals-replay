//! App updates: the rules around Tauri's updater (which checks the latest
//! GitHub release's `latest.json`, verifies the installer's signature and
//! runs it). Updating never interrupts a game.

use std::path::PathBuf;

use crate::engine::Status;

pub const REPO_URL: &str = "https://github.com/QuentinSoftpaw/finals-replay";

/// How often to look for a new version while the app runs, after a first
/// look shortly after launch.
pub const CHECK_EVERY_S: u64 = 6 * 60 * 60;
pub const FIRST_CHECK_AFTER_S: u64 = 20;

/// Whether an update may be installed now. Installing closes the app, so it
/// waits while a game is being recorded.
pub fn can_install(status: Option<&Status>) -> Result<(), String> {
    let busy = status.is_some_and(|s| s.live.is_some() || s.recording);
    blocked(busy)
}

fn blocked(game_in_progress: bool) -> Result<(), String> {
    if game_in_progress { Err("Finish the current game first.".into()) } else { Ok(()) }
}

/// A version string as releases use it ("0.3.0", "1.0.0-beta.2").
pub fn valid_version(v: &str) -> bool {
    !v.is_empty() && v.len() <= 32 && v.starts_with(|c: char| c.is_ascii_digit()) && v.chars().all(|c| c.is_ascii_alphanumeric() || ".-+".contains(c))
}

/// The release page for a version (its notes), or None for anything that
/// isn't a plain version.
pub fn release_url(version: &str) -> Option<String> {
    let v = version.trim().trim_start_matches('v');
    valid_version(v).then(|| format!("{REPO_URL}/releases/tag/v{v}"))
}

/// Left by an update just before the installer runs, so the new version
/// opens its window even when the old one was started hidden in the tray.
pub fn marker_path() -> PathBuf {
    crate::settings::config_dir().join("updated")
}

/// True once after an update (and clears the marker).
pub fn take_marker() -> bool {
    std::fs::remove_file(marker_path()).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_for_the_game_to_end() {
        assert!(can_install(None).is_ok());
        assert!(blocked(false).is_ok());
        assert!(blocked(true).is_err());
    }

    #[test]
    fn release_links_only_for_versions() {
        assert_eq!(release_url("0.3.0").as_deref(), Some("https://github.com/QuentinSoftpaw/finals-replay/releases/tag/v0.3.0"));
        assert_eq!(release_url("v1.0.0-beta.2").as_deref(), Some("https://github.com/QuentinSoftpaw/finals-replay/releases/tag/v1.0.0-beta.2"));
        for bad in ["", "latest", "1.0/../x", "1.0 & calc", "0.3.0?x=1"] {
            assert_eq!(release_url(bad), None, "{bad}");
        }
    }
}
