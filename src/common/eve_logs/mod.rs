//! Reading EVE Online's on-disk chat logs to estimate remaining Jump Cloak time.
//!
//! ## Background
//!
//! When a ship jumps through a stargate or wormhole, EVE grants it a 60
//! second "Jump Cloak": the ship is invisible and invulnerable until it
//! takes an action (moving, entering warp, activating a module, etc.) or
//! the timer runs out, whichever comes first. See the [EVE University
//! wiki](https://wiki.eveuniversity.org/Cloaking#Jump_Cloak) for details.
//!
//! EVE does not write a log line for "jump cloak activated" or "jump cloak
//! broken" anywhere, so there's no direct way to read this off disk. What
//! it *does* write reliably is a new `Local_*.txt` chat log file every time
//! a character enters a new solar system — the Local channel's ID is
//! derived from the system ID, so changing systems always starts a new
//! channel/log. That system-change event happens at essentially the same
//! moment the jump completes and the Jump Cloak timer starts, so we use it
//! as our best available proxy.
//!
//! ## Accuracy caveat
//!
//! This can only ever report the *maximum possible* remaining time,
//! assuming the character has taken no action since jumping. If the alt
//! has moved, activated a module, or entered warp, the real cloak may
//! already be gone even though this still reports time left. Treat the
//! output as "at most N seconds," not a guarantee.

pub mod chatlog;
pub mod discovery;
pub mod jump_cloak;

pub use jump_cloak::{JUMP_CLOAK_DURATION, JumpCloakStatus};
