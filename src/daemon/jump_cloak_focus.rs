use std::collections::HashMap;
use std::time::Duration;

use chrono::{DateTime, Utc};
use tokio::time::Instant;
use x11rb::protocol::xproto::Window;

use crate::common::eve_logs::jump_cloak::JumpSnapshot;

const FOCUS_DELAY: Duration = Duration::from_millis(1500);

struct PendingClear {
    character: String,
    jump: DateTime<Utc>,
    deadline: Instant,
}

#[derive(Default)]
pub struct JumpCloakFocus {
    selected: Option<Window>,
    pending: Option<PendingClear>,
    dismissed: HashMap<String, DateTime<Utc>>,
}

impl JumpCloakFocus {
    pub fn select(
        &mut self,
        window: Option<Window>,
        character: Option<&str>,
        jumps: &JumpSnapshot,
    ) {
        if window == self.selected {
            return;
        }

        self.selected = window;
        self.pending = character.and_then(|character| {
            let (jump, _) = jumps.active_jump(character, Utc::now())?;
            (!self.is_dismissed(character, jump)).then(|| PendingClear {
                character: character.to_owned(),
                jump,
                deadline: Instant::now() + FOCUS_DELAY,
            })
        });
    }

    pub fn focus_left(&mut self, window: Window) {
        if self.selected == Some(window) {
            self.selected = None;
            self.pending = None;
        }
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.pending.as_ref().map(|pending| pending.deadline)
    }

    pub fn dismiss(
        &mut self,
        window: Option<Window>,
        character: Option<&str>,
        jumps: &JumpSnapshot,
    ) {
        let Some(pending) = self.pending.take() else {
            return;
        };
        if self.selected == window
            && character == Some(pending.character.as_str())
            && let Some((jump, _)) = jumps.active_jump(&pending.character, Utc::now())
            && jump <= pending.jump
        {
            self.dismissed.insert(pending.character, pending.jump);
        }
    }

    pub fn remaining_seconds(
        &self,
        jumps: &JumpSnapshot,
        character: &str,
        now: DateTime<Utc>,
    ) -> Option<i64> {
        let (jump, seconds) = jumps.active_jump(character, now)?;
        (!self.is_dismissed(character, jump)).then_some(seconds)
    }

    fn is_dismissed(&self, character: &str, jump: DateTime<Utc>) -> bool {
        self.dismissed
            .get(character)
            .is_some_and(|dismissed| jump <= *dismissed)
    }
}
