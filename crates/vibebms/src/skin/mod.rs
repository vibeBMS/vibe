//! Skins (LR2 `.lr2skin` / CSV, beatoraja JSON / Lua) for the game's
//! screens: the model, its loaders and scripting are the `vibebms_skin`
//! crate's, read through the game's files ([`install`]); [`render`] draws
//! it.

#[cfg(test)]
mod builtin_tests;
mod files;
pub mod render;

pub use files::install;
pub use vibebms_skin::*;

/// [`vibebms_skin::image_size_with`], a video measured by the video
/// decoder.
pub fn image_size(p: &std::path::Path) -> Option<(u32, u32)> {
    vibebms_skin::image_size_with(p, &crate::gfx::video::size)
}
