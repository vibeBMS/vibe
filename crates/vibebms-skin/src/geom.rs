//! Rectangles, colours and blend modes: what a skin's model is measured
//! and coloured in, and what the game draws it with.

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }
    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub fn center(&self) -> (f32, f32) {
        (self.x + self.w * 0.5, self.y + self.h * 0.5)
    }
    /// This rect moved towards `b` by `t` (0..1).
    pub fn lerp(self, b: Rect, t: f32) -> Rect {
        let l = |x: f32, y: f32| x + (y - x) * t;
        Rect::new(
            l(self.x, b.x),
            l(self.y, b.y),
            l(self.w, b.w),
            l(self.h, b.h),
        )
    }
}

pub type Color = [f32; 4];

pub const fn rgba(hex: u32) -> Color {
    [
        ((hex >> 24) & 0xff) as f32 / 255.0,
        ((hex >> 16) & 0xff) as f32 / 255.0,
        ((hex >> 8) & 0xff) as f32 / 255.0,
        (hex & 0xff) as f32 / 255.0,
    ]
}

/// `a` moved towards `b` by `t` (0..1).
pub fn mix(a: Color, b: Color, t: f32) -> Color {
    let l = |x: f32, y: f32| x + (y - x) * t;
    [l(a[0], b[0]), l(a[1], b[1]), l(a[2], b[2]), l(a[3], b[3])]
}

/// [`mix`], opaque.
pub fn mix_opaque(a: Color, b: Color, t: f32) -> Color {
    let c = mix(a, b, t);
    [c[0], c[1], c[2], 1.0]
}

pub fn with_alpha(c: Color, a: f32) -> Color {
    [c[0], c[1], c[2], c[3] * a]
}

/// How a draw combines with what is below (skin blend modes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Blend {
    #[default]
    Alpha,
    Add,
    /// below − source
    Subtract,
    /// below × source
    Multiply,
    /// inverts what is below
    Invert,
}

impl Blend {
    /// LR2 / beatoraja `blend` value (1 = alpha, 2 add, 3 subtract,
    /// 4 multiply, 9 invert).
    pub fn from_skin(v: i32) -> Blend {
        match v {
            2 => Blend::Add,
            3 => Blend::Subtract,
            4 => Blend::Multiply,
            9 => Blend::Invert,
            _ => Blend::Alpha,
        }
    }
}
