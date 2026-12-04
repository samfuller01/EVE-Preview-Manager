use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use chrono::{DateTime, Utc};

use super::{chatlog, discovery};

const CLOAK_SECONDS: i64 = 60;
const RECENT_FILE_AGE: Duration = Duration::from_secs(120);

type Jump = (String, DateTime<Utc>);

struct CachedLog {
    modified: SystemTime,
    len: u64,
    jump: Option<Jump>,
}

#[derive(Default)]
pub struct JumpCloakTracker {
    root: Option<PathBuf>,
    logs: HashMap<PathBuf, CachedLog>,
    jumps: JumpSnapshot,
}

impl JumpCloakTracker {
    pub fn refresh(&mut self) {
        if self.root.is_none() {
            self.root = discovery::find_logs_root();
        }

        self.jumps.0.clear();
        let Some(root) = &self.root else { return };
        let mut previous = std::mem::take(&mut self.logs);
        for (folder, is_chat) in [("Gamelogs", false), ("Chatlogs", true)] {
            let Ok(entries) = fs::read_dir(root.join(folder)) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|ext| ext.to_str()) != Some("txt")
                    || (is_chat && !entry.file_name().to_string_lossy().starts_with("Local_"))
                {
                    continue;
                }
                let Ok(metadata) = entry.metadata() else {
                    continue;
                };
                let Ok(modified) = metadata.modified() else {
                    continue;
                };
                if !metadata.is_file() || modified.elapsed().unwrap_or_default() > RECENT_FILE_AGE {
                    continue;
                }
                let cached = match previous.remove(&path) {
                    Some(log) if log.modified == modified && log.len == metadata.len() => log,
                    _ => {
                        let Ok(jump) = read_jump(&path, is_chat) else {
                            continue;
                        };
                        CachedLog {
                            modified,
                            len: metadata.len(),
                            jump,
                        }
                    }
                };

                if let Some((listener, timestamp)) = &cached.jump {
                    self.jumps
                        .0
                        .entry(listener.to_lowercase())
                        .and_modify(|latest| *latest = (*latest).max(*timestamp))
                        .or_insert(*timestamp);
                }
                self.logs.insert(path, cached);
            }
        }
    }

    pub fn snapshot(&self) -> JumpSnapshot {
        self.jumps.clone()
    }
}

#[derive(Clone, Default)]
pub struct JumpSnapshot(HashMap<String, DateTime<Utc>>);

impl JumpSnapshot {
    pub fn remaining_seconds(&self, character: &str, now: DateTime<Utc>) -> Option<i64> {
        let jumped_at = self.0.get(&character.to_lowercase())?;
        let elapsed = (now - *jumped_at).num_seconds();
        (0..CLOAK_SECONDS)
            .contains(&elapsed)
            .then_some(CLOAK_SECONDS - elapsed)
    }
}

fn read_jump(path: &Path, is_chat: bool) -> anyhow::Result<Option<Jump>> {
    let bytes = fs::read(path)?;
    let text = if bytes.starts_with(&[0xff, 0xfe]) || bytes.get(1) == Some(&0) {
        chatlog::decode_utf16le(&bytes)?
    } else {
        String::from_utf8_lossy(&bytes).into_owned()
    };
    let Some(listener) = chatlog::listener(&text) else {
        return Ok(None);
    };
    let mut last_system = None;
    let mut latest = None;

    // EVE can append while we read. Process only complete lines.
    for line in text
        .split_inclusive('\n')
        .filter(|line| line.ends_with('\n'))
    {
        let Some((timestamp, body)) = chatlog::split_timestamped_line(line) else {
            continue;
        };
        let is_jump = if is_chat {
            let Some(system) = body.strip_prefix("EVE System > Channel changed to Local : ") else {
                continue;
            };
            // EVE's game log can omit wormhole jumps, including between known-space
            // systems. The first Local message only establishes the login system.
            last_system
                .replace(system)
                .is_some_and(|previous| previous != system)
        } else {
            body.strip_prefix("(None) Jumping from ")
                .and_then(|route| route.split_once(" to "))
                .is_some_and(|(from, to)| !from.is_empty() && !to.is_empty() && from != to)
                || body.starts_with("(notify) As you pass through the wormhole you realize that it collapses behind you.")
        };
        if is_jump {
            latest = Some(latest.map_or(timestamp, |prior: DateTime<Utc>| prior.max(timestamp)));
        }
    }
    Ok(latest.map(|timestamp| (listener.to_owned(), timestamp)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn tracks_gate_and_wormhole_jumps_for_their_own_characters() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("Gamelogs")).unwrap();
        fs::create_dir(root.path().join("Chatlogs")).unwrap();
        let game = root.path().join("Gamelogs/20260707_130000_123.txt");
        fs::write(
            &game,
            concat!(
                "  Gamelog\n  Listener: Gate Pilot\n",
                "[ 2026.07.07 13:00:00 ] (None) Jumping from Jita to Perimeter\n",
                "[ 2026.07.07 13:00:10 ] (notify) Session change already in progress.\n",
            ),
        )
        .unwrap();
        let local = root.path().join("Chatlogs/Local_20260707_130000_456.txt");
        fn write_chat(path: &Path, lines: &str) {
            let bytes: Vec<u8> = [0xff, 0xfe]
                .into_iter()
                .chain(lines.encode_utf16().flat_map(u16::to_le_bytes))
                .collect();
            fs::write(path, bytes).unwrap();
        }
        let initial = concat!(
            "  Listener: Hole Pilot\r\n",
            "\u{feff}[ 2026.07.07 13:00:01 ] EVE System > Channel changed to Local : J104632\r\n",
        );
        write_chat(&local, initial);
        let mut tracker = JumpCloakTracker {
            root: Some(root.path().to_path_buf()),
            ..Default::default()
        };
        let now = chatlog::split_timestamped_line("[ 2026.07.07 13:00:15 ] test")
            .unwrap()
            .0;
        tracker.refresh();
        assert_eq!(
            tracker.snapshot().remaining_seconds("Gate Pilot", now),
            Some(45)
        );
        assert_eq!(
            tracker.snapshot().remaining_seconds("Hole Pilot", now),
            None
        );

        write_chat(
            &local,
            &format!(
                "{initial}\u{feff}[ 2026.07.07 13:00:12 ] EVE System > Channel changed to Local : J133250\r\n"
            ),
        );
        tracker.refresh();
        assert_eq!(
            tracker.snapshot().remaining_seconds("Hole Pilot", now),
            Some(57)
        );
        assert_eq!(
            tracker.snapshot().remaining_seconds("Other Pilot", now),
            None
        );

        let mut game = fs::OpenOptions::new().append(true).open(game).unwrap();
        writeln!(
            game,
            "[ 2026.07.07 13:00:15 ] (None) Jumping from Perimeter to Jita"
        )
        .unwrap();
        tracker.refresh();
        assert_eq!(
            tracker.snapshot().remaining_seconds("Gate Pilot", now),
            Some(60)
        );
        let later = now + chrono::TimeDelta::seconds(60);
        assert_eq!(
            tracker.snapshot().remaining_seconds("Gate Pilot", later),
            None
        );
        assert_eq!(
            tracker.snapshot().remaining_seconds("Hole Pilot", later),
            None
        );
    }
}
