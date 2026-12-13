//! Minimal, fast 2D renderer on wgpu: one textured-quad pipeline, batched by
//! texture. Works on Vulkan / Metal / DX12 / GL(ES).

mod anim;
mod batch;
mod capture;
mod device;
mod draw;
mod font;
mod image;
mod jobs;
#[cfg(desktop)]
mod offscreen;
pub mod soft;
pub mod text;
mod texture;
pub mod theme;
pub mod video;

pub use self::image::{key_black, load_picture, load_picture_bytes, Picture, MAX_SET_BYTES};
pub use anim::{Animation, ImageTex};
pub use batch::{Batch, Blend, SdfStyle};
pub use device::{available_backends, Fallback, Gpu};
pub use draw::Draw;
pub use jobs::ImageJobs;
#[cfg(desktop)]
pub use offscreen::Offscreen;
pub use texture::Gfx;
// (a skin's model is measured and coloured in these)
pub use vibebms_skin::geom::{mix, mix_opaque, rgba, with_alpha, Color, Rect};

/// Memory is short (the web, phones): the images and frames kept have
/// smaller budgets.
const SMALL: bool = cfg!(small_device);

pub type TexId = usize;
/// Texture 0 is the glyph atlas; its top-left 4x4 pixels are opaque white.
pub const ATLAS: TexId = 0;
pub const WHITE_UV: [f32; 4] = [0.5 / 2048.0, 0.5 / 2048.0, 1.5 / 2048.0, 1.5 / 2048.0];
pub const ATLAS_SIZE: u32 = 2048;
