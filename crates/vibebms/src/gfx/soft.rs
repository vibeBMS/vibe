//! Frames drawn without a GPU: a batch's triangles filled on the CPU from
//! textures that keep their pixels ([`Gfx::in_memory`]), the way the GPU
//! draws them, for `vibebms skin render`.
//!
//! It follows `device.rs` (the five blend pipelines, the sampler, the
//! scissor) and `shader.wgsl` (`fs_main`, `fs_sdf`): a change to one of
//! those is made here too, and the other way round. The soft-vs-GPU test
//! below compares the two where a GPU (or a software one) is there.
//!
//! As the GPU does: pixel centres at +0.5 and the top-left fill rule,
//! attributes interpolated across each triangle, bilinear sampling with
//! texel centres at +0.5 clamped to the edge, the fragment's colour
//! clamped to 0..1 and blended with the 8-bit target, which every
//! fragment is rounded back to (the surface is not sRGB: blending is on
//! the stored values). Not as a GPU does: the vertices are not snapped
//! to sub-pixels, and the shading and blending are in full floats, so a
//! pixel can be a step of a colour off (a GPU's own differ as much).

use super::batch::Vertex;
use super::{Batch, Blend, Color, Gfx, SdfStyle};

/// `fs_sdf`'s edge softness (`SMOOTHING` in `shader.wgsl`).
const SMOOTHING: f32 = 0.0625;

/// `batch` drawn into a `w`×`h` frame cleared to `clear` (opaque): its
/// RGBA rows. A draw from a texture that keeps no pixels draws nothing
/// ([`undrawn`] counts them).
pub fn rasterize(gfx: &Gfx, batch: &Batch, w: u32, h: u32, clear: Color) -> Vec<u8> {
    let mut fb = Target {
        px: Vec::with_capacity(w as usize * h as usize * 4),
        w,
    };
    let bg = [unorm(clear[0]), unorm(clear[1]), unorm(clear[2]), 255];
    for _ in 0..(w as usize * h as usize) {
        fb.px.extend_from_slice(&bg);
    }
    for c in &batch.cmds {
        let Some(t) = gfx.textures.get(c.tex).and_then(|t| t.as_ref()) else {
            continue;
        };
        let Some(pixels) = &t.pixels else { continue };
        let pixels = pixels.borrow();
        let tex = Tex {
            px: &pixels,
            w: t.w,
            h: t.h,
        };
        // the scissor as `Gpu::encode` sets it
        let clip = match c.clip {
            Some([x, y, cw, ch]) => {
                let (x, y) = (x.min(w), y.min(h));
                [x, y, cw.min(w - x), ch.min(h - y)]
            }
            None => [0, 0, w, h],
        };
        if clip[2] == 0 || clip[3] == 0 {
            continue;
        }
        let shade = Shade {
            tex: &tex,
            sdf: c.sdf.and_then(|i| batch.styles.get(i as usize)),
        };
        let verts = &batch.verts[c.start as usize..(c.start + c.count) as usize];
        for [a, b, c3] in verts.as_chunks::<3>().0 {
            fb.triangle([a, b, c3], clip, &shade, c.blend);
        }
    }
    fb.px
}

/// The draws of `batch` [`rasterize`] cannot draw: of a texture there is
/// not, or one that keeps no pixels.
pub fn undrawn(gfx: &Gfx, batch: &Batch) -> usize {
    let kept = |id: super::TexId| {
        (gfx.textures.get(id))
            .and_then(|t| t.as_ref())
            .is_some_and(|t| t.pixels.is_some())
    };
    batch.cmds.iter().filter(|c| !kept(c.tex)).count()
}

/// 0..1 to the 8-bit value a UNORM target stores.
fn unorm(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

struct Tex<'a> {
    px: &'a [u8],
    w: u32,
    h: u32,
}

impl Tex<'_> {
    /// The sampler's linear filter, clamped to the edge (`device.rs`):
    /// RGBA 0..1 at `uv`. In 8-bit steps, as GPUs filter 8-bit textures:
    /// the weights in 256ths of a texel, each mix of two texels rounded to
    /// a step.
    fn sample(&self, u: f32, v: f32) -> [f32; 4] {
        let (w, h) = (self.w.max(1) as i64, self.h.max(1) as i64);
        if self.px.len() < (w * h * 4) as usize {
            return [0.0; 4];
        }
        let x = u * w as f32 - 0.5;
        let y = v * h as f32 - 0.5;
        let (x0, y0) = (x.floor(), y.floor());
        let weight = |f: f32| ((f * 256.0).round() as i32).clamp(0, 256);
        let (wx, wy) = (weight(x - x0), weight(y - y0));
        // (past the edges every texel is the edge's)
        let (x0, y0) = (
            x0.clamp(-1.0, w as f32) as i64,
            y0.clamp(-1.0, h as f32) as i64,
        );
        let at = |x: i64, y: i64| {
            let i = ((y.clamp(0, h - 1) * w + x.clamp(0, w - 1)) * 4) as usize;
            let p = &self.px[i..i + 4];
            [p[0], p[1], p[2], p[3]].map(i32::from)
        };
        let (a, b, c, d) = (
            at(x0, y0),
            at(x0 + 1, y0),
            at(x0, y0 + 1),
            at(x0 + 1, y0 + 1),
        );
        let mix = |a: i32, b: i32, w: i32| (a * 256 + (b - a) * w + 128) >> 8;
        std::array::from_fn(|k| {
            let top = mix(a[k], b[k], wx);
            let bottom = mix(c[k], d[k], wx);
            mix(top, bottom, wy) as f32 / 255.0
        })
    }
}

/// What a draw's fragments are coloured by: its texture, and its glyph
/// style when it draws distance-field glyphs.
struct Shade<'a> {
    tex: &'a Tex<'a>,
    sdf: Option<&'a SdfStyle>,
}

impl Shade<'_> {
    /// The fragment shader's colour at `uv` with vertex colour `color`.
    fn color(&self, uv: [f32; 2], color: [f32; 4]) -> [f32; 4] {
        match self.sdf {
            None => fs_main(self.tex, uv, color),
            Some(st) => fs_sdf(self.tex, st, uv, color),
        }
    }
}

/// `fs_main` in `shader.wgsl`: the texture times the vertex colour.
fn fs_main(tex: &Tex, uv: [f32; 2], color: [f32; 4]) -> [f32; 4] {
    let t = tex.sample(uv[0], uv[1]);
    std::array::from_fn(|k| t[k] * color[k])
}

/// WGSL's `smoothstep`.
fn smoothstep(low: f32, high: f32, x: f32) -> f32 {
    let t = ((x - low) / (high - low)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// WGSL's `mix` of two colours.
fn mix4(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    std::array::from_fn(|k| a[k] * (1.0 - t) + b[k] * t)
}

/// `fs_sdf` in `shader.wgsl`, line by line: the page's alpha is the
/// distance (0.5 at the glyph's edge); an outline out to
/// `outline_distance` and a shadow `shadow_offset` texels away.
fn fs_sdf(tex: &Tex, sdf: &SdfStyle, uv: [f32; 2], color: [f32; 4]) -> [f32; 4] {
    let d = tex.sample(uv[0], uv[1])[3];
    let fill = smoothstep(0.5 - SMOOTHING, 0.5 + SMOOTHING, d);
    let body = mix4(sdf.outline_color, color, fill);
    let e = sdf.outline_distance;
    let cover = smoothstep(e - SMOOTHING, e + SMOOTHING, d);
    let front = [body[0], body[1], body[2], body[3] * cover];
    let page = [tex.w as f32, tex.h as f32];
    let ds = tex.sample(
        uv[0] - sdf.shadow_offset[0] / page[0],
        uv[1] - sdf.shadow_offset[1] / page[1],
    )[3];
    let soft = sdf.shadow_smoothing.max(0.0001);
    let shade = smoothstep(0.5 - soft, 0.5 + soft, ds);
    let sc = sdf.shadow_color;
    let shadow = [sc[0], sc[1], sc[2], sc[3] * shade];
    mix4(shadow, front, front[3])
}

/// A fragment's colour `s` over the stored `d` by `blend`, as the
/// pipeline `device.rs` makes for each `Blend` does: the colour by the
/// mode, alpha always OVER.
fn blend(blend: Blend, s: [f32; 4], d: [f32; 4]) -> [f32; 4] {
    // (a UNORM target takes the fragment's colour clamped to 0..1)
    let s = s.map(|c| c.clamp(0.0, 1.0));
    let a = s[3];
    let rgb = |f: &dyn Fn(f32, f32) -> f32| [f(s[0], d[0]), f(s[1], d[1]), f(s[2], d[2])];
    let c = match blend {
        // ALPHA_BLENDING: SrcAlpha, OneMinusSrcAlpha, Add
        Blend::Alpha => rgb(&|s, d| s * a + d * (1.0 - a)),
        // SrcAlpha, One, Add
        Blend::Add => rgb(&|s, d| s * a + d),
        // SrcAlpha, One, ReverseSubtract: dst - src
        Blend::Subtract => rgb(&|s, d| d - s * a),
        // Zero, Src, Add
        Blend::Multiply => rgb(&|s, d| d * s),
        // OneMinusDst, Zero, Add
        Blend::Invert => rgb(&|s, d| s * (1.0 - d)),
    };
    // BlendComponent::OVER: One, OneMinusSrcAlpha, Add
    [c[0], c[1], c[2], a + d[3] * (1.0 - a)]
}

/// The frame being drawn: RGBA rows, `w` wide.
struct Target {
    px: Vec<u8>,
    w: u32,
}

/// Twice the signed area of (a, b, p): positive when p is on the inner
/// side of a→b of a triangle of positive area (y down).
fn edge(a: [f32; 2], b: [f32; 2], p: [f32; 2]) -> f32 {
    (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])
}

/// The top-left rule: a pixel centre on edge a→b of a triangle of
/// positive area is drawn when the edge is its top (flat, going right)
/// or one of its left ones (going up).
fn top_left(a: [f32; 2], b: [f32; 2]) -> bool {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    (dy == 0.0 && dx > 0.0) || dy < 0.0
}

impl Target {
    /// Fill triangle `v` inside `clip` (x, y, w, h).
    fn triangle(&mut self, v: [&Vertex; 3], clip: [u32; 4], shade: &Shade, mode: Blend) {
        let [mut a, mut b, c] = v;
        let mut area = edge(a.pos, b.pos, c.pos);
        if !area.is_finite() || area == 0.0 {
            return;
        }
        if area < 0.0 {
            // (either winding is drawn: no culling)
            std::mem::swap(&mut a, &mut b);
            area = -area;
        }
        let xs = [a.pos[0], b.pos[0], c.pos[0]];
        let ys = [a.pos[1], b.pos[1], c.pos[1]];
        let lo = |v: [f32; 3]| v[0].min(v[1]).min(v[2]).floor();
        let hi = |v: [f32; 3]| v[0].max(v[1]).max(v[2]).ceil();
        let (cx0, cy0) = (clip[0] as f32, clip[1] as f32);
        let (cx1, cy1) = (cx0 + clip[2] as f32, cy0 + clip[3] as f32);
        let x0 = lo(xs).max(cx0) as u32;
        let x1 = hi(xs).min(cx1).max(cx0) as u32;
        let y0 = lo(ys).max(cy0) as u32;
        let y1 = hi(ys).min(cy1).max(cy0) as u32;
        let tl = [
            top_left(b.pos, c.pos),
            top_left(c.pos, a.pos),
            top_left(a.pos, b.pos),
        ];
        let inside = |e: f32, tl: bool| e > 0.0 || (e == 0.0 && tl);
        for y in y0..y1 {
            for x in x0..x1 {
                let p = [x as f32 + 0.5, y as f32 + 0.5];
                let e = [
                    edge(b.pos, c.pos, p),
                    edge(c.pos, a.pos, p),
                    edge(a.pos, b.pos, p),
                ];
                if !(0..3).all(|k| inside(e[k], tl[k])) {
                    continue;
                }
                let l = e.map(|e| e / area);
                let lerp2 = |f: &dyn Fn(&Vertex) -> [f32; 2]| -> [f32; 2] {
                    let (fa, fb, fc) = (f(a), f(b), f(c));
                    std::array::from_fn(|k| fa[k] * l[0] + fb[k] * l[1] + fc[k] * l[2])
                };
                let uv = lerp2(&|v| v.uv);
                let color: [f32; 4] = std::array::from_fn(|k| {
                    a.color[k] * l[0] + b.color[k] * l[1] + c.color[k] * l[2]
                });
                let s = shade.color(uv, color);
                let i = (y as usize * self.w as usize + x as usize) * 4;
                let px = &mut self.px[i..i + 4];
                let d = [px[0], px[1], px[2], px[3]].map(|c| c as f32 / 255.0);
                let out = blend(mode, s, d);
                for k in 0..4 {
                    px[k] = unorm(out[k]);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gfx::{Rect, ATLAS, WHITE_UV};

    const W: u32 = 16;
    const H: u32 = 16;
    const BLACK: Color = [0.0, 0.0, 0.0, 1.0];

    fn at(px: &[u8], x: u32, y: u32) -> [u8; 4] {
        let i = ((y * W + x) * 4) as usize;
        [px[i], px[i + 1], px[i + 2], px[i + 3]]
    }

    /// A texture of `w`×`h` with `rgba`.
    fn texture(gfx: &mut Gfx, w: u32, h: u32, rgba: &[u8]) -> crate::gfx::TexId {
        gfx.create_texture(w, h, rgba)
    }

    /// Each blend mode on a grey ground, by the GPU's equations.
    #[test]
    fn blend_modes_are_the_pipelines() {
        let gfx = Gfx::in_memory();
        // ground: (0.4, 0.4, 0.4); source: (0.8, 0.2, 1.0) at alpha 0.5
        let ground = [0.4, 0.4, 0.4, 1.0];
        let src = [0.8, 0.2, 1.0, 0.5];
        let d = 102.0 / 255.0;
        let want = |f: &dyn Fn(f32) -> f32| {
            [0.8, 0.2, 1.0].map(|s| (f(s).clamp(0.0, 1.0) * 255.0).round() as u8)
        };
        let cases: [(Blend, [u8; 3]); 5] = [
            (Blend::Alpha, want(&|s| s * 0.5 + d * 0.5)),
            (Blend::Add, want(&|s| s * 0.5 + d)),
            (Blend::Subtract, want(&|s| d - s * 0.5)),
            (Blend::Multiply, want(&|s| d * s)),
            (Blend::Invert, want(&|s| s * (1.0 - d))),
        ];
        for (mode, rgb) in cases {
            let mut b = Batch::default();
            b.set_blend(mode);
            b.rect(Rect::new(0.0, 0.0, W as f32, H as f32), src);
            let px = rasterize(&gfx, &b, W, H, ground);
            assert_eq!(at(&px, 5, 5), [rgb[0], rgb[1], rgb[2], 255], "{mode:?}");
        }
        // (the subtract: 0.4 - 0.5 is 0)
        assert_eq!(cases[2].1[2], 0);
    }

    /// A quad's two triangles share their diagonal: no pixel is drawn
    /// twice (an added quad would show a line), and one on whole pixels
    /// covers exactly its pixels.
    #[test]
    fn a_quad_covers_its_pixels_once() {
        let gfx = Gfx::in_memory();
        let mut b = Batch::default();
        b.set_blend(Blend::Add);
        b.rect(Rect::new(2.0, 3.0, 9.0, 7.0), [0.25, 0.25, 0.25, 1.0]);
        let px = rasterize(&gfx, &b, W, H, BLACK);
        for y in 0..H {
            for x in 0..W {
                let inside = (2..11).contains(&x) && (3..10).contains(&y);
                let want = if inside { 64 } else { 0 };
                assert_eq!(at(&px, x, y)[0], want, "({x}, {y})");
            }
        }
    }

    /// A quad turned by 30 degrees covers its area (to the pixels along
    /// its edges), around its centre.
    #[test]
    fn a_turned_quad_covers_its_area() {
        let gfx = Gfx::in_memory();
        let (w, h) = (64u32, 64u32);
        let mut b = Batch::default();
        let r = Rect::new(20.0, 24.0, 24.0, 16.0);
        b.quad_rot(ATLAS, r, WHITE_UV, [1.0; 4], 30.0, (0.5, 0.5));
        let px = rasterize(&gfx, &b, w, h, BLACK);
        let lit: Vec<(u32, u32)> = (0..w * h)
            .map(|i| (i % w, i / w))
            .filter(|&(x, y)| px[((y * w + x) * 4) as usize] == 255)
            .collect();
        let area = 24.0 * 16.0;
        let n = lit.len() as f32;
        assert!((n - area).abs() < 0.05 * area, "{n} pixels");
        let cx = lit.iter().map(|p| p.0 as f32 + 0.5).sum::<f32>() / n;
        let cy = lit.iter().map(|p| p.1 as f32 + 0.5).sum::<f32>() / n;
        assert!(
            (cx - 32.0).abs() < 0.5 && (cy - 32.0).abs() < 0.5,
            "{cx}, {cy}"
        );
        // a corner turned: the top-left one, (20, 24) from the centre
        // (-12, -8) turned by 30 degrees, is at (25.6, 19.1)
        assert_eq!(px[((19 * w + 25) * 4) as usize], 255);
        assert_eq!(px[((24 * w + 20) * 4) as usize], 0);
    }

    /// Following draws stay inside the clip; the clip ends at the frame.
    #[test]
    fn draws_stay_in_their_clip() {
        let gfx = Gfx::in_memory();
        let mut b = Batch::default();
        b.set_clip(Some(Rect::new(4.0, 4.0, 100.0, 2.0)));
        b.rect(Rect::new(0.0, 0.0, W as f32, H as f32), [1.0; 4]);
        b.set_clip(Some(Rect::new(0.0, 0.0, 0.0, 5.0)));
        b.rect(Rect::new(0.0, 0.0, W as f32, H as f32), [1.0; 4]);
        let px = rasterize(&gfx, &b, W, H, BLACK);
        for y in 0..H {
            for x in 0..W {
                let inside = x >= 4 && (4..6).contains(&y);
                assert_eq!(at(&px, x, y)[0] == 255, inside, "({x}, {y})");
            }
        }
    }

    /// Bilinear sampling: a 2×1 texture (black, white) stretched over 8
    /// pixels is black up to its first texel's centre, white from the
    /// second's, a ramp between; the vertex colour tints it.
    #[test]
    fn images_are_sampled_bilinearly_to_the_edge() {
        let mut gfx = Gfx::in_memory();
        let t = texture(&mut gfx, 2, 1, &[0, 0, 0, 255, 255, 255, 255, 255]);
        let mut b = Batch::default();
        b.quad(
            t,
            Rect::new(0.0, 0.0, 8.0, 1.0),
            [0.0, 0.0, 1.0, 1.0],
            [1.0; 4],
        );
        b.quad(
            t,
            Rect::new(0.0, 1.0, 8.0, 1.0),
            [0.0, 0.0, 1.0, 1.0],
            [1.0, 0.5, 0.0, 1.0],
        );
        let px = rasterize(&gfx, &b, W, H, BLACK);
        let row: Vec<u8> = (0..8).map(|x| at(&px, x, 0)[0]).collect();
        // centres at 2 and 6 px: x + 0.5 - 2 over 4
        assert_eq!(row, [0, 0, 32, 96, 159, 223, 255, 255]);
        assert_eq!(at(&px, 7, 1), [255, 128, 0, 255]);
    }

    /// A distance-field glyph: the text colour inside its edge, the
    /// outline's out to its end, nothing past it; the shadow where the
    /// glyph moved by the offset is, under the glyph.
    #[test]
    fn distance_field_glyphs_have_outline_and_shadow() {
        let mut gfx = Gfx::in_memory();
        // a field of 16×1 texels: distance falling from 1 at x=0 to 0
        let field: Vec<u8> = (0..16)
            .flat_map(|x| [255, 255, 255, (255 - x * 17) as u8])
            .collect();
        let t = texture(&mut gfx, 16, 1, &field);
        let style = SdfStyle {
            outline_color: [0.0, 0.0, 1.0, 1.0],
            shadow_color: [0.0, 1.0, 0.0, 1.0],
            shadow_offset: [6.0, 0.0],
            outline_distance: 0.3,
            shadow_smoothing: 0.0625,
        };
        let mut b = Batch::default();
        b.set_sdf(Some(style));
        b.quad(
            t,
            Rect::new(0.0, 0.0, 16.0, 1.0),
            [0.0, 0.0, 1.0, 1.0],
            [1.0, 0.0, 0.0, 1.0],
        );
        let px = rasterize(&gfx, &b, W, H, BLACK);
        let d = |x: u32| 1.0 - x as f32 / 15.0;
        // inside the edge (d > 0.5 + 0.0625): red
        assert_eq!(at(&px, 2, 0), [255, 0, 0, 255]);
        assert!(d(2) > 0.5625);
        // the outline (0.3 + 0.0625 < d < 0.5 - 0.0625): blue
        assert!(d(9) > 0.3625 && d(9) < 0.4375);
        assert_eq!(at(&px, 9, 0), [0, 0, 255, 255]);
        // past the outline, where the glyph 6 texels back is: the shadow
        assert!(d(12) < 0.2375 && d(12 - 6) > 0.5625);
        assert_eq!(at(&px, 12, 0), [0, 255, 0, 255]);
        // the same against the shader's own steps
        let s = fs_sdf(
            &Tex {
                px: &field,
                w: 16,
                h: 1,
            },
            &style,
            [9.5 / 16.0, 0.5],
            [1.0, 0.0, 0.0, 1.0],
        );
        assert_eq!(s, [0.0, 0.0, 1.0, 1.0]);
    }

    /// The edge softness is the shader's.
    #[test]
    fn the_shaders_smoothing() {
        let line = format!("const SMOOTHING: f32 = {SMOOTHING};");
        assert!(include_str!("shader.wgsl").contains(&line), "{line}");
    }

    /// A draw of a texture that keeps no pixels (or is gone) is counted,
    /// and draws nothing.
    #[test]
    fn draws_it_cannot_make_are_counted() {
        let mut gfx = Gfx::in_memory();
        let t = texture(&mut gfx, 1, 1, &[255; 4]);
        gfx.free_texture(t);
        let mut b = Batch::default();
        b.quad(
            t,
            Rect::new(0.0, 0.0, 4.0, 4.0),
            [0.0, 0.0, 1.0, 1.0],
            [1.0; 4],
        );
        b.rect(Rect::new(8.0, 8.0, 4.0, 4.0), [1.0; 4]);
        assert_eq!(undrawn(&gfx, &b), 1);
        let px = rasterize(&gfx, &b, W, H, BLACK);
        assert_eq!(at(&px, 1, 1), [0, 0, 0, 255]);
        assert_eq!(at(&px, 9, 9), [255, 255, 255, 255]);
    }

    /// A texture's pixels follow its updates, as far as it reaches.
    #[test]
    fn updates_are_kept() {
        let mut gfx = Gfx::in_memory();
        let t = texture(&mut gfx, 4, 4, &[]);
        gfx.update_texture(t, 2, 2, 3, 3, &[200; 3 * 3 * 4]);
        gfx.update_texture(t, 9, 0, 1, 1, &[1; 4]);
        let px = gfx.textures[t].as_ref().unwrap().pixels.as_ref().unwrap();
        let px = px.borrow();
        let kept: Vec<u8> = px.chunks(4).map(|p| p[0]).collect();
        #[rustfmt::skip]
        assert_eq!(kept, [
            0, 0, 0, 0,
            0, 0, 0, 0,
            0, 0, 200, 200,
            0, 0, 200, 200,
        ]);
    }
}

/// The same batches drawn on the GPU (a software one where there is no
/// other, such as Mesa's lavapipe) and here: at most 1% of the pixels
/// differ, by more than 2 of 255 in a channel. Skipped without one.
#[cfg(all(test, desktop))]
mod gpu_tests {
    use super::*;
    use crate::gfx::{Offscreen, Rect, ATLAS, WHITE_UV};

    /// Pixels of `a` and `b` that differ by more than 2 in a channel.
    fn differing(a: &[u8], b: &[u8]) -> usize {
        (a.chunks(4).zip(b.chunks(4)))
            .filter(|(p, q)| p.iter().zip(*q).any(|(x, y)| x.abs_diff(*y) > 2))
            .count()
    }

    #[test]
    fn the_gpu_draws_the_same() {
        let (w, h) = (96u32, 64u32);
        let mut off = match Offscreen::new(w, h) {
            Ok(o) => o,
            Err(e) => {
                eprintln!("no headless drawing ({e}): skipped");
                return;
            }
        };
        off.gfx.keep_pixels();
        let gfx = &mut off.gfx;
        // a 4×4 checker with alpha, and a distance field
        let checker: Vec<u8> = (0..16)
            .flat_map(|i| match (i % 4 + i / 4) % 2 {
                0 => [250, 40, 30, 255],
                _ => [20, 90, 240, 128],
            })
            .collect();
        let t = gfx.create_texture(4, 4, &checker);
        let field: Vec<u8> = (0..16 * 16)
            .flat_map(|i| {
                let (x, y) = ((i % 16) as f32 - 7.5, (i / 16) as f32 - 7.5);
                let d = (1.0 - (x * x + y * y).sqrt() / 10.0).clamp(0.0, 1.0);
                [255, 255, 255, (d * 255.0) as u8]
            })
            .collect();
        let f = gfx.create_texture(16, 16, &field);
        let mut b = Batch::default();
        b.gradient(
            Rect::new(0.0, 0.0, w as f32, h as f32),
            [0.1, 0.2, 0.3, 1.0],
            [0.6, 0.5, 0.2, 1.0],
        );
        let modes = [
            Blend::Alpha,
            Blend::Add,
            Blend::Subtract,
            Blend::Multiply,
            Blend::Invert,
        ];
        for (i, mode) in modes.into_iter().enumerate() {
            b.set_blend(mode);
            let r = Rect::new(4.0 + i as f32 * 18.0, 4.0, 16.0, 24.0);
            b.quad(t, r, [0.0, 0.0, 1.0, 1.0], [1.0, 0.9, 0.8, 0.75]);
        }
        b.set_blend(Blend::Alpha);
        b.set_clip(Some(Rect::new(0.0, 30.0, 60.0, 30.0)));
        b.quad_rot(
            ATLAS,
            Rect::new(10.0, 34.0, 50.0, 20.0),
            WHITE_UV,
            [0.9, 0.9, 0.2, 0.6],
            30.0,
            (0.5, 0.5),
        );
        b.set_clip(None);
        b.circle(80.0, 48.0, 12.0, 6.0, [0.2, 1.0, 0.4, 0.8], 24);
        b.set_sdf(Some(SdfStyle {
            outline_color: [0.0, 0.0, 0.0, 1.0],
            shadow_color: [0.0, 0.0, 0.0, 0.5],
            shadow_offset: [1.5, 1.5],
            outline_distance: 0.35,
            shadow_smoothing: 0.1,
        }));
        b.quad(
            f,
            Rect::new(56.0, 30.0, 32.0, 32.0),
            [0.0, 0.0, 1.0, 1.0],
            [1.0, 1.0, 1.0, 1.0],
        );
        b.set_sdf(None);
        let clear = [0.05, 0.05, 0.08, 1.0];
        let gpu = match off.frame(&b, clear) {
            Ok(px) => px,
            Err(e) => {
                eprintln!("the headless frame failed ({e}): skipped");
                return;
            }
        };
        let soft = rasterize(&off.gfx, &b, w, h, clear);
        let n = differing(&gpu, &soft);
        assert!(
            n * 100 <= (w * h) as usize,
            "{n} of {} pixels differ",
            w * h
        );
    }
}
