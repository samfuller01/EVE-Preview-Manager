use crate::common::eve_logs::JumpCloakStatus;
use crate::config::profile::Profile;
use eframe::egui;
use std::path::PathBuf;
use std::time::Instant;

mod editor;
mod list;
mod modals;

/// How often we re-read a character's chat log from disk to refresh their
/// jump cloak estimate. Chat logs only change on system changes (at most a
/// few times a minute even for an active multiboxer), so this just bounds
/// how stale the displayed countdown can get, not how often we touch disk.
const JUMP_CLOAK_REFRESH_INTERVAL: std::time::Duration = std::time::Duration::from_secs(1);

/// State for character management UI
pub struct CharactersState {
    pub(crate) show_add_characters_popup: bool,
    pub(crate) character_selections: std::collections::HashMap<String, bool>,
    pub(crate) expanded_rows: std::collections::HashMap<String, bool>,
    pub(crate) cached_overrides: std::collections::HashMap<String, CachedOverrides>,
    pub(crate) selected_cycle_group_index: usize,
    pub(crate) renaming_group_idx: Option<usize>,
    pub(crate) rename_buffer: String,

    /// Auto-detected EVE logs root (parent of `Chatlogs/`/`Gamelogs/`), if found.
    /// Resolved once at startup since it doesn't change without a reinstall.
    eve_logs_root: Option<PathBuf>,
    /// Per-character jump cloak status, refreshed at most every
    /// [`JUMP_CLOAK_REFRESH_INTERVAL`] to avoid re-reading chat logs every frame.
    jump_cloak_cache: std::collections::HashMap<String, (Instant, Option<JumpCloakStatus>)>,
}

#[derive(Debug, Default, Clone)]
pub struct CachedOverrides {
    pub(crate) active_border_color: Option<String>,
    pub(crate) inactive_border_color: Option<String>,
    pub(crate) active_border_size: Option<u16>,
    pub(crate) inactive_border_size: Option<u16>,
    pub(crate) text_color: Option<String>,
}

impl CharactersState {
    pub fn new() -> Self {
        Self {
            show_add_characters_popup: false,
            character_selections: std::collections::HashMap::new(),
            expanded_rows: std::collections::HashMap::new(),
            cached_overrides: std::collections::HashMap::new(),
            selected_cycle_group_index: 0,
            renaming_group_idx: None,
            rename_buffer: String::new(),
            eve_logs_root: crate::common::eve_logs::discovery::find_default_logs_root(),
            jump_cloak_cache: std::collections::HashMap::new(),
        }
    }

    pub fn load_from_profile(&mut self, _profile: &Profile) {
        self.cached_overrides.clear();
    }

    /// Best-effort jump cloak status for `character_name`, estimated from
    /// their EVE chat logs (see [`crate::common::eve_logs`] for how and why
    /// this is an estimate, not ground truth). Reads are throttled to
    /// [`JUMP_CLOAK_REFRESH_INTERVAL`] and cached in between so this is
    /// cheap to call every frame from the UI.
    ///
    /// Returns `None` if no EVE logs directory could be found, or no jump
    /// has been observed yet for this character.
    pub(crate) fn jump_cloak_status(&mut self, character_name: &str) -> Option<JumpCloakStatus> {
        let logs_root = self.eve_logs_root.as_ref()?;

        if let Some((checked_at, status)) = self.jump_cloak_cache.get(character_name) {
            if checked_at.elapsed() < JUMP_CLOAK_REFRESH_INTERVAL {
                return status.clone();
            }
        }

        let status = crate::common::eve_logs::jump_cloak::lookup(
            logs_root,
            character_name,
            chrono::Utc::now(),
        )
        .unwrap_or_else(|err| {
            tracing::warn!(
                character = character_name,
                error = %err,
                "Failed to read EVE chat logs for jump cloak estimate"
            );
            None
        });

        self.jump_cloak_cache
            .insert(character_name.to_string(), (Instant::now(), status.clone()));
        status
    }
}

impl Default for CharactersState {
    fn default() -> Self {
        Self::new()
    }
}

pub fn ui(
    ui: &mut egui::Ui,
    profile: &mut Profile,
    state: &mut CharactersState,
    hotkey_state: &mut crate::manager::components::hotkey_settings::HotkeySettingsState,
) -> bool {
    let mut changed = false;

    if state.selected_cycle_group_index >= profile.cycle_groups.len() {
        state.selected_cycle_group_index = 0;
    }

    render_two_column_layout(ui, profile, state, hotkey_state, &mut changed);

    if state.show_add_characters_popup {
        modals::render_add_characters_modal(ui.ctx(), profile, state, &mut changed);
    }

    if hotkey_state.is_dialog_open() {
        changed |= crate::manager::components::hotkey_settings::render_key_capture_modal(
            ui,
            profile,
            hotkey_state,
        );
    }

    changed
}

fn render_two_column_layout(
    ui: &mut egui::Ui,
    profile: &mut Profile,
    state: &mut CharactersState,
    hotkey_state: &mut crate::manager::components::hotkey_settings::HotkeySettingsState,
    changed: &mut bool,
) {
    let spacing = ui.spacing().item_spacing.x;
    let total_width = ui.available_width() - spacing;
    let left_width = total_width * 0.4;
    let right_width = total_width * 0.6;

    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(
            egui::vec2(left_width, ui.available_height()),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                editor::render_character_editor_column(ui, profile, state, hotkey_state, changed);
            },
        );
        ui.allocate_ui_with_layout(
            egui::vec2(right_width, ui.available_height()),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                list::render_cycle_group_column(ui, profile, state, hotkey_state, changed);
            },
        );
    });
}
