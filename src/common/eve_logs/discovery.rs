//! Locating EVE Online's on-disk log directories and per-character log files.
//!
//! EVE writes `Chatlogs/` and `Gamelogs/` folders under a per-platform
//! "logs" directory. On Linux there's no single canonical path: it depends
//! on whether EVE runs natively, through Steam+Proton, through Lutris, etc.
//! [`find_default_logs_root`] probes a handful of common locations; callers
//! that know a specific path (e.g. from user-provided profile settings)
//! should pass it directly instead of relying on auto-detection.

use std::path::{Path, PathBuf};

/// Candidate locations for the EVE `logs` directory, relative to `$HOME`,
/// ordered by how likely they are on a typical Linux setup.
fn candidate_logs_dirs(home: &Path) -> Vec<PathBuf> {
    vec![
        // Native Linux client, or a Wine prefix pointed straight at $HOME/Documents
        home.join("Documents/EVE/logs"),
        // Steam + Proton, default EVE Online app id (8500)
        home.join(
            ".local/share/Steam/steamapps/compatdata/8500/pfx/drive_c/users/steamuser/My Documents/EVE/logs",
        ),
        // Flatpak Steam
        home.join(
            ".var/app/com.valvesoftware.Steam/data/Steam/steamapps/compatdata/8500/pfx/drive_c/users/steamuser/My Documents/EVE/logs",
        ),
        // Common Lutris wine-prefix layout
        home.join("Games/eve-online/drive_c/users/steamuser/My Documents/EVE/logs"),
    ]
}

/// Attempt to auto-detect the EVE logs root directory (the parent of
/// `Chatlogs/` and `Gamelogs/`). Returns the first candidate that exists
/// and actually contains a `Chatlogs` subdirectory.
pub fn find_default_logs_root() -> Option<PathBuf> {
    let home = dirs::home_dir()?;
    find_default_logs_root_under(&home)
}

/// Same as [`find_default_logs_root`], but with an explicit `$HOME` so it's
/// testable without touching the real filesystem layout of whatever machine
/// runs the tests.
fn find_default_logs_root_under(home: &Path) -> Option<PathBuf> {
    candidate_logs_dirs(home)
        .into_iter()
        .find(|dir| dir.join("Chatlogs").is_dir())
}

/// Path to the `Chatlogs` subdirectory given an EVE logs root.
pub fn chatlogs_dir(logs_root: &Path) -> PathBuf {
    logs_root.join("Chatlogs")
}

/// Find the most recently modified `Local_*.txt` chat log belonging to the
/// given character.
///
/// EVE starts a new Local channel log file every time a character enters a
/// new solar system (the channel ID is derived from the system ID), so the
/// newest `Local_*.txt` whose header `Listener:` matches `character_name`
/// tells us when that character most recently jumped.
pub fn find_latest_local_chatlog(
    chatlogs_dir: &Path,
    character_name: &str,
) -> std::io::Result<Option<PathBuf>> {
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;

    let entries = match std::fs::read_dir(chatlogs_dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err),
    };

    for entry in entries {
        let entry = entry?;
        let path = entry.path();

        let is_local_log = path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|name| name.starts_with("Local_") && name.ends_with(".txt"));
        if !is_local_log {
            continue;
        }

        // Reading + decoding a header is cheap (a few hundred bytes) next
        // to parsing a whole message body, so it's fine to do this for
        // every Local_*.txt candidate in the directory.
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let Ok(text) = super::chatlog::decode_utf16le(&bytes) else {
            continue;
        };
        let header = super::chatlog::parse_header_only(&text);
        if header.listener.as_deref() != Some(character_name) {
            continue;
        }

        let modified = entry
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(std::time::SystemTime::UNIX_EPOCH);

        let is_newer = match &best {
            Some((best_modified, _)) => modified > *best_modified,
            None => true,
        };
        if is_newer {
            best = Some((modified, path));
        }
    }

    Ok(best.map(|(_, path)| path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::eve_logs::chatlog::encode_utf16le_with_bom;
    use std::thread::sleep;
    use std::time::Duration;

    fn write_chatlog(dir: &Path, file_name: &str, listener: &str, channel: &str) {
        let contents = format!(
            "------------------------------------------------------------\r\n\
Channel Name:  {channel}\r\n\
Listener:      {listener}\r\n\
Session started: 2024.01.15 20:15:32\r\n\
------------------------------------------------------------\r\n\
[ 2024.01.15 20:15:33 ] EVE System > Channel changed to {channel} : Jita\r\n"
        );
        std::fs::write(dir.join(file_name), encode_utf16le_with_bom(&contents)).unwrap();
    }

    #[test]
    fn finds_logs_root_when_chatlogs_dir_exists() {
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(home.path().join("Documents/EVE/logs/Chatlogs")).unwrap();

        let root = find_default_logs_root_under(home.path()).unwrap();
        assert_eq!(root, home.path().join("Documents/EVE/logs"));
    }

    #[test]
    fn returns_none_when_no_candidate_exists() {
        let home = tempfile::tempdir().unwrap();
        assert!(find_default_logs_root_under(home.path()).is_none());
    }

    #[test]
    fn finds_newest_local_log_for_character() {
        let dir = tempfile::tempdir().unwrap();
        write_chatlog(dir.path(), "Local_20240115_190000.txt", "Sam Fuller", "Local");
        sleep(Duration::from_millis(10));
        write_chatlog(dir.path(), "Local_20240115_201532.txt", "Sam Fuller", "Local");

        let found = find_latest_local_chatlog(dir.path(), "Sam Fuller")
            .unwrap()
            .unwrap();
        assert_eq!(found.file_name().unwrap(), "Local_20240115_201532.txt");
    }

    #[test]
    fn ignores_logs_for_other_characters_and_channels() {
        let dir = tempfile::tempdir().unwrap();
        write_chatlog(dir.path(), "Local_20240115_190000.txt", "Someone Else", "Local");
        write_chatlog(dir.path(), "Corp_20240115_190000.txt", "Sam Fuller", "Corp");

        let found = find_latest_local_chatlog(dir.path(), "Sam Fuller").unwrap();
        assert!(found.is_none());
    }

    #[test]
    fn returns_none_when_chatlogs_dir_missing() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("does-not-exist");
        let found = find_latest_local_chatlog(&missing, "Sam Fuller").unwrap();
        assert!(found.is_none());
    }
}
