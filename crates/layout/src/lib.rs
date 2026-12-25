//! Places every photo on exactly one grid cell so that neighbours look alike.
//!
//! The method is linear assignment sorting: blur the current map, then move photos to the
//! cells whose blurred look is closest to their own, and repeat with a smaller blur.

mod arrange;
mod assign;
mod blur;
mod features;
mod island;
mod rng;

pub use arrange::{Options, arrange, extend};
pub use features::{Look, describe};
pub use island::{Cell, island};

/// Everything the layout needs to know about one photo.
#[derive(Clone, Debug)]
pub struct Photo {
    pub look: Look,
    /// Unix time, seconds.
    pub taken_at: i64,
}
