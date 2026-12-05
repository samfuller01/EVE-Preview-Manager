use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use chrono::{DateTime, Utc};

use super::{chatlog, discovery};

const CLOAK_SECONDS: i64 = 60;
const RECENT_FILE_AGE: Duration = Duration::from_secs(120);

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Jump {
    at: DateTime<Utc>,
    destination: Option<String>,
}

#[derive(Clone, Default)]
struct LogEvents {
    game_jump: Option<Jump>,
    local_jump: Option<Jump>,
    movement: Option<DateTime<Utc>>,
}

impl LogEvents {
    fn merge(&mut self, other: &Self) {
        self.game_jump = self.game_jump.take().max(other.game_jump.clone());
        self.local_jump = self.local_jump.take().max(other.local_jump.clone());
        self.movement = self.movement.max(other.movement);
    }

    fn active_jump(&self, now: DateTime<Utc>) -> Option<(DateTime<Utc>, i64)> {
        let jump = self.game_jump.as_ref().max(self.local_jump.as_ref())?;
        // Local can report the same arrival a few seconds after the game log.
        // A movement event after the jump must also clear that later report.
        let started_at = match (&self.game_jump, &self.local_jump) {
            (Some(game), Some(local))
                if (game.destination.is_none() || game.destination == local.destination)
                    && (0..=10).contains(&(local.at - game.at).num_seconds()) =>
            {
                game.at
            }
            _ => jump.at,
        };
        if self
            .movement
            .is_some_and(|at| at >= started_at && at <= now)
        {
            return None;
        }
        let elapsed = (now - jump.at).num_seconds();
        (0..CLOAK_SECONDS)
            .contains(&elapsed)
            .then_some((started_at, CLOAK_SECONDS - elapsed))
    }
}

struct CachedLog {
    modified: SystemTime,
    len: u64,
    events: Option<(String, LogEvents)>,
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
                        let Ok(events) = read_events(&path, is_chat) else {
                            continue;
                        };
                        CachedLog {
                            modified,
                            len: metadata.len(),
                            events,
                        }
                    }
                };

                if let Some((listener, events)) = &cached.events {
                    self.jumps
                        .0
                        .entry(listener.clone())
                        .or_default()
                        .merge(events);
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
pub struct JumpSnapshot(HashMap<String, LogEvents>);

impl JumpSnapshot {
    pub fn active_jump(&self, character: &str, now: DateTime<Utc>) -> Option<(DateTime<Utc>, i64)> {
        self.0.get(&character.to_lowercase())?.active_jump(now)
    }

    #[cfg(test)]
    fn remaining_seconds(&self, character: &str, now: DateTime<Utc>) -> Option<i64> {
        self.active_jump(character, now).map(|(_, seconds)| seconds)
    }
}

fn read_events(path: &Path, is_chat: bool) -> anyhow::Result<Option<(String, LogEvents)>> {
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
    let mut events = LogEvents::default();

    // EVE can append while we read. Process only complete lines.
    for line in text
        .split_inclusive('\n')
        .filter(|line| line.ends_with('\n'))
    {
        let Some((timestamp, body)) = chatlog::split_timestamped_line(line) else {
            continue;
        };
        if is_chat {
            let Some(system) = body.strip_prefix("EVE System > Channel changed to Local : ") else {
                continue;
            };
            // The first Local message establishes the login system. Later
            // changes also cover wormhole jumps omitted from the game log.
            if last_system
                .replace(system)
                .is_some_and(|previous| previous != system)
            {
                events.local_jump = events.local_jump.max(Some(Jump {
                    at: timestamp,
                    destination: Some(system.to_owned()),
                }));
            }
        } else if let Some(jump) = game_jump(timestamp, body) {
            // Game log order distinguishes motion before and after a jump
            // when both events have the same one-second timestamp.
            if events.movement == Some(timestamp) {
                events.movement = None;
            }
            events.game_jump = events.game_jump.max(Some(jump));
        } else if confirms_movement(body) {
            events.movement = events.movement.max(Some(timestamp));
        }
    }
    Ok(Some((listener.to_lowercase(), events)))
}

fn game_jump(at: DateTime<Utc>, body: &str) -> Option<Jump> {
    let destination = if body
        == "(notify) As you pass through the wormhole you realize that it collapses behind you."
    {
        None
    } else {
        let (from, to) = body
            .strip_prefix("(None) Jumping from ")?
            .split_once(" to ")?;
        if from.is_empty() || to.is_empty() || from == to {
            return None;
        }
        Some(to.to_owned())
    };
    Some(Jump { at, destination })
}

fn confirms_movement(body: &str) -> bool {
    let Some(notification) = body.strip_prefix("(notify) ") else {
        return false;
    };
    matches!(
        notification,
        "Autopilot approaching target"
            | "Cargo is too far away. Ship is on automatic approach to cargo."
            | "You cannot do that while warping."
            | "Interference from your warp prevents your systems from functioning at this time."
    ) || notification.starts_with("Autopilot warping to ")
        || notification.starts_with("Interference from the warp you are doing is preventing your sensors from getting a target lock on ")
        || notification.starts_with("Your cloak deactivates due to proximity to a nearby ")
        || (notification.starts_with("Following ") && notification.ends_with(" in warp"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn clears_only_the_moving_character_and_does_not_restart_on_late_local() {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join("Gamelogs")).unwrap();
        fs::create_dir(root.path().join("Chatlogs")).unwrap();
        let gate = root.path().join("Gamelogs/gate.txt");
        let hole = root.path().join("Gamelogs/hole.txt");
        let gate_local = root.path().join("Chatlogs/Local_gate.txt");
        let hole_local = root.path().join("Chatlogs/Local_hole.txt");
        fs::write(
            &gate,
            concat!(
                "Listener: Gate Pilot\n",
                "[ 2026.07.07 13:00:00 ] (notify) Autopilot approaching target\n",
                "[ 2026.07.07 13:00:00 ] (None) Jumping from Jita to Perimeter\n",
                "[ 2026.07.07 13:00:01 ] (notify) You are unable to align or warp to the selected object.\n",
            ),
        ).unwrap();
        fs::write(
            &hole_local,
            concat!(
                "Listener: Hole Pilot\n",
                "[ 2026.07.07 12:59:00 ] EVE System > Channel changed to Local : J104632\n",
                "[ 2026.07.07 13:00:02 ] EVE System > Channel changed to Local : J133250\n",
            ),
        )
        .unwrap();
        fs::write(&hole, "Listener: Hole Pilot\n").unwrap();
        let mut tracker = JumpCloakTracker {
            root: Some(root.path().to_path_buf()),
            ..Default::default()
        };
        let (now, _) = chatlog::split_timestamped_line("[ 2026.07.07 13:00:10 ] test").unwrap();
        tracker.refresh();
        assert_eq!(
            tracker.snapshot().remaining_seconds("Gate Pilot", now),
            Some(50)
        );
        assert_eq!(
            tracker.snapshot().remaining_seconds("Hole Pilot", now),
            Some(52)
        );

        let mut gate = fs::OpenOptions::new().append(true).open(gate).unwrap();
        writeln!(
            gate,
            "[ 2026.07.07 13:00:03 ] (notify) You cannot do that while warping."
        )
        .unwrap();
        fs::write(
            &gate_local,
            concat!(
                "Listener: Gate Pilot\n",
                "[ 2026.07.07 12:59:00 ] EVE System > Channel changed to Local : Jita\n",
                "[ 2026.07.07 13:00:04 ] EVE System > Channel changed to Local : Perimeter\n",
            ),
        )
        .unwrap();
        tracker.refresh();
        assert_eq!(
            tracker.snapshot().remaining_seconds("Gate Pilot", now),
            None
        );
        assert_eq!(
            tracker.snapshot().remaining_seconds("Hole Pilot", now),
            Some(52)
        );

        fs::OpenOptions::new()
            .append(true)
            .open(hole)
            .unwrap()
            .write_all(b"[ 2026.07.07 13:00:08 ] (notify) Following Fleet Commander in warp\n")
            .unwrap();
        writeln!(
            gate,
            "[ 2026.07.07 13:00:10 ] (None) Jumping from Perimeter to Jita"
        )
        .unwrap();
        tracker.refresh();
        assert_eq!(
            tracker.snapshot().remaining_seconds("Gate Pilot", now),
            Some(60)
        );
        assert_eq!(
            tracker.snapshot().remaining_seconds("Hole Pilot", now),
            None
        );
    }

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
