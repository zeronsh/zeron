mod animator;
mod motion;
mod presets;
mod types;

pub mod engine;

pub use animator::{OrbAnimator, crossfade};
pub use motion::{AnimationClock, AudioResponse};
pub use presets::{Resolved, resolve_preset};
pub use types::{ModeKey, OrbSize, OrbState, OrbTheme};

pub const REDUCED_MOTION_T: f32 = 0.6;
