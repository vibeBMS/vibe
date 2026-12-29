//! The textures frames are drawn from: made, updated, freed; images
//! loaded into them.

use super::{TexId, ATLAS, ATLAS_SIZE};

/// The textures by id, with the size of each: what scenes make their
/// images in and a frame's batch names. They are made on the GPU's device
/// ([`super::Gpu`] draws from them); without one (tests) a texture is its
/// size only, so that frames can be recorded where nothing draws them.
/// Textures that keep their pixels ([`Gfx::in_memory`]) can be drawn
/// without a GPU ([`super::soft`]).
pub struct Gfx {
    dev: Option<TexDevice>,
    pub(super) textures: Vec<Option<Texture>>,
    /// Each texture keeps its RGBA bytes too.
    keep: bool,
}

/// What textures are made with: the device and queue, and the layout and
/// sampler the pipelines bind them with.
pub(super) struct TexDevice {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub layout: wgpu::BindGroupLayout,
    pub sampler: wgpu::Sampler,
}

pub(super) struct Texture {
    /// (`None` without a device)
    pub gpu: Option<GpuTexture>,
    /// Its RGBA rows, at its own size, where pixels are kept.
    pub pixels: Option<std::cell::RefCell<Vec<u8>>>,
    pub(super) w: u32,
    pub(super) h: u32,
}

pub(super) struct GpuTexture {
    texture: wgpu::Texture,
    pub bind: wgpu::BindGroup,
}

impl Gfx {
    pub(super) fn new(dev: TexDevice) -> Gfx {
        Gfx::with(Some(dev))
    }

    /// Textures with no device: their sizes are kept, nothing is uploaded.
    #[cfg(test)]
    pub fn without_gpu() -> Gfx {
        Gfx::with(None)
    }

    /// Textures with no device that keep their pixels: what a frame drew
    /// can be drawn on the CPU ([`super::soft::rasterize`]). No image is
    /// scaled down to a GPU's largest texture.
    pub fn in_memory() -> Gfx {
        let mut g = Gfx {
            dev: None,
            textures: Vec::new(),
            keep: true,
        };
        g.make_atlas();
        g
    }

    /// From here on (right after it was made: what its textures held
    /// before is not known) each texture keeps its pixels too, so that a
    /// frame can be drawn both on the GPU and on the CPU.
    pub fn keep_pixels(&mut self) {
        self.keep = true;
        for t in self.textures.iter_mut().flatten() {
            if t.pixels.is_none() {
                t.pixels = kept_pixels(t.w, t.h);
            }
        }
        self.update_texture(ATLAS, 0, 0, 4, 4, &[255; 4 * 4 * 4]);
    }

    fn with(dev: Option<TexDevice>) -> Gfx {
        let mut g = Gfx {
            dev,
            textures: Vec::new(),
            keep: false,
        };
        g.make_atlas();
        g
    }

    fn make_atlas(&mut self) {
        // atlas: transparent (wgpu makes textures zeroed: nothing to
        // upload) with a white block in the corner
        let id = self.create_texture(ATLAS_SIZE, ATLAS_SIZE, &[]);
        debug_assert_eq!(id, ATLAS);
        self.update_texture(ATLAS, 0, 0, 4, 4, &[255; 4 * 4 * 4]);
    }

    /// The size a `w`×`h` image is stored at: scaled down to the GPU's
    /// largest texture (coordinates keep using the image's own size).
    fn stored_size(&self, w: u32, h: u32) -> (u32, u32) {
        let max =
            (self.dev.as_ref()).map_or(u32::MAX, |d| d.device.limits().max_texture_dimension_2d);
        if w <= max && h <= max {
            return (w.max(1), h.max(1));
        }
        let s = max as f64 / w.max(h) as f64;
        let f = |v: u32| ((v as f64 * s) as u32).clamp(1, max);
        (f(w), f(h))
    }

    /// A `w`×`h` texture holding `rgba` (transparent when `rgba` is shorter).
    pub fn create_texture(&mut self, w: u32, h: u32, rgba: &[u8]) -> TexId {
        let (sw, sh) = self.stored_size(w, h);
        if (sw, sh) != (w, h) && w > 0 && h > 0 {
            log::warn!("{w}x{h} image is larger than the GPU allows; scaled to {sw}x{sh}");
        }
        let gpu = self.dev.as_ref().map(|d| d.texture(sw, sh));
        let pixels = if self.keep { kept_pixels(w, h) } else { None };
        let t = Texture { gpu, pixels, w, h };
        let id = match self.textures.iter().position(|t| t.is_none()) {
            Some(i) => {
                self.textures[i] = Some(t);
                i
            }
            None => {
                self.textures.push(Some(t));
                self.textures.len() - 1
            }
        };
        self.update_texture(id, 0, 0, w, h, rgba);
        id
    }

    pub fn update_texture(&self, id: TexId, x: u32, y: u32, w: u32, h: u32, rgba: &[u8]) {
        if let Some(Some(t)) = self.textures.get(id) {
            t.keep(x, y, w, h, rgba);
        }
        let (Some(dev), Some(Some(t @ Texture { gpu: Some(gt), .. }))) =
            (&self.dev, self.textures.get(id))
        else {
            return;
        };
        let Some(n) = byte_len(w, h).filter(|n| w > 0 && h > 0 && rgba.len() >= *n) else {
            return;
        };
        let stored = gt.texture.size();
        let scaled;
        let (w, h, rgba) = if (stored.width, stored.height) == (t.w, t.h) {
            (w, h, rgba)
        } else if (x, y, w, h) == (0, 0, t.w, t.h) {
            // a whole image larger than the GPU allows
            let px = &rgba[..n];
            let Some(img) = image::ImageBuffer::<image::Rgba<u8>, _>::from_raw(w, h, px) else {
                return;
            };
            let (sw, sh) = (stored.width, stored.height);
            scaled = image::imageops::resize(&img, sw, sh, image::imageops::FilterType::Triangle);
            (sw, sh, scaled.as_raw().as_slice())
        } else {
            return;
        };
        dev.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &gt.texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x, y, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(w * 4),
                rows_per_image: Some(h),
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
    }

    pub fn texture_size(&self, id: TexId) -> Option<(u32, u32)> {
        self.textures
            .get(id)
            .and_then(|t| t.as_ref())
            .map(|t| (t.w, t.h))
    }

    pub fn free_texture(&mut self, id: TexId) {
        if id != ATLAS {
            if let Some(t) = self.textures.get_mut(id) {
                *t = None;
            }
        }
    }
}

/// The bytes of a `w`×`h` RGBA image, if they can be counted.
fn byte_len(w: u32, h: u32) -> Option<usize> {
    (w as usize).checked_mul(h as usize)?.checked_mul(4)
}

/// The largest texture whose pixels are kept (bytes): 1 GiB, an image of
/// 16384×16384. One larger is drawn on the GPU only.
const KEPT_MAX: usize = 1 << 30;

/// Zeroed pixels of a `w`×`h` texture, if it is not too large to keep.
fn kept_pixels(w: u32, h: u32) -> Option<std::cell::RefCell<Vec<u8>>> {
    let n = byte_len(w, h).filter(|n| *n <= KEPT_MAX)?;
    Some(vec![0; n].into())
}

impl Texture {
    /// `rgba` (`w`×`h`) written at (`x`, `y`) into the pixels it keeps,
    /// as far as it reaches.
    fn keep(&self, x: u32, y: u32, w: u32, h: u32, rgba: &[u8]) {
        let Some(px) = &self.pixels else {
            return;
        };
        let short = byte_len(w, h).is_none_or(|n| rgba.len() < n);
        if w == 0 || h == 0 || short || x >= self.w || y >= self.h {
            return;
        }
        let mut px = px.borrow_mut();
        let cols = (w.min(self.w.saturating_sub(x)) as usize) * 4;
        for row in 0..h.min(self.h.saturating_sub(y)) {
            let from = row as usize * w as usize * 4;
            let to = ((y + row) as usize * self.w as usize + x as usize) * 4;
            px[to..to + cols].copy_from_slice(&rgba[from..from + cols]);
        }
    }
}

impl TexDevice {
    /// A texture of `w`×`h` on the device, and its binding.
    fn texture(&self, w: u32, h: u32) -> GpuTexture {
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&Default::default());
        let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        GpuTexture { texture, bind }
    }
}
