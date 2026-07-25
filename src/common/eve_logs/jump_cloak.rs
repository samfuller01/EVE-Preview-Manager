//! Estimating remaining Jump Cloak time for a character from their chat logs.
//!
//! See the [module docs](super) for how and why this works, and its
//! accuracy caveat: this reports the *maximum possible* time remaining,
//! assuming the character has taken no action since jumping. EVE never
//! logs "cloak broken early," so there's no way to detect that from disk.

use std::path::Path;
use std::time::Duration;

use anyhow::Result;
use chrono::{DateTime, Utc};

use super::chatlog::{self, Chatlog};
use super::discovery;

/// Jump Cloak Timer duration per EVE Online mechanics: 60 seconds after a
/// jump completes, or until the ship takes an action, whichever is first.
/// <https://wiki.eveuniversity.org/Cloaking#Jump_Cloak>
pub const JUMP_CLOAK_DURATION: Duration = Duration::from_secs(60);

/// Best-effort jump cloak status for one character at a point in time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JumpCloakStatus {
    pub character_name: String,
    /// Best estimate of when the character's most recent jump completed
    /// (taken from the timestamp of the "Channel changed to Local" message
    /// in their newest Local channel chat log).
    pub jumped_at: DateTime<Utc>,
    /// Time remaining on the jump cloak, assuming nothing has broken it
    /// early. `None` once the full 60 second window has elapsed.
    pub remaining: Option<Duration>,
}

impl JumpCloakStatus {
    /// Whether the jump cloak could still be active. This is an upper
    /// bound: it can be `true` even if the character has already broken
    /// their own cloak by taking an action, since that isn't observable
    /// from logs.
    pub fn is_possibly_active(&self) -> bool {
        self.remaining.is_some()
    }

    /// Seconds remaining, rounded down, for display purposes. `0` once expired.
    pub fn remaining_seconds(&self) -> u64 {
        self.remaining.map(|d| d.as_secs()).unwrap_or(0)
    }
}

/// Look up the current jump cloak status for a character by scanning their
/// most recent Local channel chat log under `logs_root`.
///
/// Returns `Ok(None)` (rather than an error) when there's simply no data to
/// work with yet -- e.g. the character hasn't changed systems since chat
/// logging was enabled, or no matching log file exists.
pub fn lookup(
    logs_root: &Path,
    character_name: &str,
    now: DateTime<Utc>,
) -> Result<Option<JumpCloakStatus>> {
    let chatlogs_dir = discovery::chatlogs_dir(logs_root);
    let Some(log_path) = discovery::find_latest_local_chatlog(&chatlogs_dir, character_name)?
    else {
        return Ok(None);
    };

    let log = chatlog::read_file(&log_path)?;
    let Some(jumped_at) = jump_timestamp(&log) else {
        return Ok(None);
    };

    Ok(Some(status_at(character_name, jumped_at, now)))
}

/// Determine the "entered system" timestamp from a parsed Local chat log:
/// prefer the first "Channel changed to Local" message, falling back to the
/// log's own "Session started" header timestamp (which is set the moment
/// the channel/log is opened, i.e. essentially the same instant) if that
/// message is missing for any reason.
fn jump_timestamp(log: &Chatlog) -> Option<DateTime<Utc>> {
    log.lines
        .iter()
        .find(|line| line.message.starts_with("Channel changed to Local"))
        .map(|line| line.timestamp)
        .or(log.header.session_started)
}

fn status_at(
    character_name: &str,
    jumped_at: DateTime<Utc>,
    now: DateTime<Utc>,
) -> JumpCloakStatus {
    let elapsed = (now - jumped_at).to_std().unwrap_or(Duration::ZERO);
    let remaining = JUMP_CLOAK_DURATION.checked_sub(elapsed);
    JumpCloakStatus {
        character_name: character_name.to_string(),
        jumped_at,
        remaining,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::common::eve_logs::chatlog::{ChatlogHeader, ChatlogLine, encode_utf16le_with_bom};
    use chrono::TimeZone;

    fn sample_log(jumped_at: DateTime<Utc>) -> Chatlog {
        Chatlog {
            header: ChatlogHeader {
                channel_name: Some("Local".to_string()),
                listener: Some("Sam Fuller".to_string()),
                session_started: Some(jumped_at),
            },
            lines: vec![ChatlogLine {
                timestamp: jumped_at,
                sender: "EVE System".to_string(),
                message: "Channel changed to Local : Jita".to_string(),
            }],
        }
    }

    #[test]
    fn reports_remaining_time_within_window() {
        let jumped_at = Utc.with_ymd_and_hms(2024, 1, 15, 20, 15, 32).unwrap();
        let now = jumped_at + chrono::Duration::seconds(20);

        let status = status_at("Sam Fuller", jumped_at, now);

        assert_eq!(status.remaining, Some(Duration::from_secs(40)));
        assert_eq!(status.remaining_seconds(), 40);
        assert!(status.is_possibly_active());
    }

    #[test]
    fn reports_expired_after_sixty_seconds() {
        let jumped_at = Utc.with_ymd_and_hms(2024, 1, 15, 20, 15, 32).unwrap();
        let now = jumped_at + chrono::Duration::seconds(90);

        let status = status_at("Sam Fuller", jumped_at, now);

        assert_eq!(status.remaining, None);
        assert_eq!(status.remaining_seconds(), 0);
        assert!(!status.is_possibly_active());
    }

    #[test]
    fn reports_full_duration_at_the_instant_of_jump() {
        let jumped_at = Utc.with_ymd_and_hms(2024, 1, 15, 20, 15, 32).unwrap();

        let status = status_at("Sam Fuller", jumped_at, jumped_at);

        assert_eq!(status.remaining, Some(JUMP_CLOAK_DURATION));
    }

    #[test]
    fn extracts_jump_timestamp_from_channel_change_line() {
        let jumped_at = Utc.with_ymd_and_hms(2024, 1, 15, 20, 15, 33).unwrap();
        let log = sample_log(jumped_at);

        assert_eq!(jump_timestamp(&log), Some(jumped_at));
    }

    #[test]
    fn falls_back_to_session_started_header_when_no_channel_change_line() {
        let jumped_at = Utc.with_ymd_and_hms(2024, 1, 15, 20, 15, 33).unwrap();
        let log = Chatlog {
            header: ChatlogHeader {
                channel_name: Some("Local".to_string()),
                listener: Some("Sam Fuller".to_string()),
                session_started: Some(jumped_at),
            },
            lines: vec![],
        };

        assert_eq!(jump_timestamp(&log), Some(jumped_at));
    }

    #[test]
    fn lookup_returns_none_when_no_matching_log_exists() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("Chatlogs")).unwrap();

        let result = lookup(dir.path(), "Sam Fuller", Utc::now()).unwrap();
        assert!(result.is_none());
    }

    #[test]
    fn lookup_end_to_end_against_a_real_file_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let chatlogs_dir = dir.path().join("Chatlogs");
        std::fs::create_dir_all(&chatlogs_dir).unwrap();

        let contents = "------------------------------------------------------------\r\n\
Channel Name:  Local\r\n\
Listener:      Sam Fuller\r\n\
Session started: 2024.01.15 20:15:32\r\n\
------------------------------------------------------------\r\n\
[ 2024.01.15 20:15:33 ] EVE System > Channel changed to Local : Jita\r\n";
        std::fs::write(
            chatlogs_dir.join("Local_20240115_201532.txt"),
            encode_utf16le_with_bom(contents),
        )
        .unwrap();

        let jumped_at = Utc.with_ymd_and_hms(2024, 1, 15, 20, 15, 33).unwrap();
        let now = jumped_at + chrono::Duration::seconds(10);

        let status = lookup(dir.path(), "Sam Fuller", now).unwrap().unwrap();
        assert_eq!(status.character_name, "Sam Fuller");
        assert_eq!(status.jumped_at, jumped_at);
        assert_eq!(status.remaining, Some(Duration::from_secs(50)));
    }
}
