//! The checks that look at a loaded skin as a whole: where its objects
//! are, what their sources cut from their images, which options they
//! ask for.

use crate::findings::{self, report};
use crate::geom::Rect;
use crate::{Dst, Kind, Obj, Skin, Src};
use std::path::Path;

/// What an object is, for a finding's place.
fn kind_word(k: &Kind) -> &'static str {
    match k {
        Kind::Image(_) => "image",
        Kind::RefImage(_) => "game image",
        Kind::Number { .. } => "number",
        Kind::Text { .. } => "text",
        Kind::Bar { .. } => "bar graph",
        Kind::Slider { .. } => "slider",
        Kind::Gauge { .. } => "gauge",
        Kind::Bga => "BGA",
        Kind::ImageSet { .. } => "image set",
        Kind::Graph(_) => "graph",
        Kind::SongList => "song list",
        Kind::Distribution(_) => "distribution",
        Kind::Cover { .. } => "cover",
        Kind::Notes => "notes",
        Kind::JudgeLine(_) => "judge line",
        Kind::Judge { .. } => "judge",
    }
}

/// Object `k` of a skin, named for a finding: its place in the draw
/// order and what it is.
pub(super) fn object_name(k: usize, o: &Obj) -> String {
    format!("object {k} ({})", kind_word(&o.kind))
}

/// The checks of a loaded skin; `size` measures its images.
pub(super) fn model(skin: &Skin, size: &dyn Fn(&Path) -> Option<(u32, u32)>) {
    for (k, o) in skin.objects.iter().enumerate() {
        let at = object_name(k, o);
        let _here = findings::here(None, None, Some(&at));
        destination(skin, o);
        for op in &o.dst.ops {
            // (the skin's own options were decided as it loaded)
            if crate::lr2::CUSTOM_OPS.contains(&op.abs()) {
                report("option-undeclared", || {
                    format!("option {} is none the skin declares: always off", op.abs())
                });
            }
        }
    }
    each_src(skin, &mut |src, at| {
        let _here = findings::here(None, None, Some(&at));
        source(skin, src, size);
    });
}

/// A rect turned around where its width or height is negative (a
/// mirrored image).
fn upright(r: Rect) -> Rect {
    let (x, w) = if r.w < 0.0 {
        (r.x + r.w, -r.w)
    } else {
        (r.x, r.w)
    };
    let (y, h) = if r.h < 0.0 {
        (r.y + r.h, -r.h)
    } else {
        (r.y, r.h)
    };
    Rect::new(x, y, w, h)
}

/// What an object's keys say: drawn outside the screen, or at no size,
/// whenever it is drawn.
fn destination(skin: &Skin, o: &Obj) {
    let d: &Dst = &o.dst;
    // (what moves with the game or the screen's shape is not judged by
    // its keys)
    if d.keys.is_empty() || !d.offsets.is_empty() || d.anchor.is_some() {
        return;
    }
    let sized = matches!(
        o.kind,
        Kind::Image(_)
            | Kind::ImageSet { .. }
            | Kind::Number { .. }
            | Kind::Bar { .. }
            | Kind::Slider { .. }
            | Kind::Cover { .. }
            | Kind::JudgeLine(_)
            | Kind::Bga
            | Kind::Distribution(_)
    );
    if sized && d.keys.iter().all(|k| k.rect.w == 0.0 || k.rect.h == 0.0) {
        report("dst-zero-size", || {
            format!(
                "no width or height at any of its {} keys: never seen",
                d.keys.len()
            )
        });
        return;
    }
    // (a gauge's cells and a text's letters reach past their rect; a
    // lane cover is placed by the game)
    if !sized || matches!(o.kind, Kind::Cover { .. }) {
        return;
    }
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for k in &d.keys {
        let mut r = upright(k.rect);
        // a number's digits follow the first
        if let Kind::Number { font, .. } = &o.kind {
            r.w *= font.style.keta as f32;
        }
        // a slider's knob moves its range from there
        if let Kind::Slider { dir, range, .. } = &o.kind {
            let range = range.abs();
            match dir {
                crate::Dir::Up => (r.y, r.h) = (r.y - range, r.h + range),
                crate::Dir::Down => r.h += range,
                crate::Dir::Left => (r.x, r.w) = (r.x - range, r.w + range),
                crate::Dir::Right => r.w += range,
            }
        }
        // (turned, it reaches as far as its corners from its centre)
        let reach = match k.angle != 0.0 {
            true => (r.w * r.w + r.h * r.h).sqrt() / 2.0,
            false => 0.0,
        };
        x0 = x0.min(r.x - reach);
        y0 = y0.min(r.y - reach);
        x1 = x1.max(r.right() + reach);
        y1 = y1.max(r.bottom() + reach);
    }
    let (w, h) = (skin.width, skin.height);
    if x1 <= 0.0 || y1 <= 0.0 || x0 >= w || y0 >= h {
        report("dst-offscreen", || {
            format!(
                "outside the {w}x{h} screen at each of its {} keys: never seen",
                d.keys.len()
            )
        });
    }
}

/// What a source cuts from its image: outside it, or cells of part
/// pixels.
fn source(skin: &Skin, src: &Src, size: &dyn Fn(&Path) -> Option<(u32, u32)>) {
    let Some(Some(p)) = skin.images.get(src.image) else {
        return;
    };
    if crate::media::is_video(p) {
        return;
    }
    if let Some((iw, ih)) = size(p) {
        let (iw, ih) = (iw as f32, ih as f32);
        let name = || {
            p.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        };
        let upright = |[x, y, w, h]: [f32; 4]| {
            let (x, w) = if w < 0.0 { (x + w, -w) } else { (x, w) };
            let (y, h) = if h < 0.0 { (y + h, -h) } else { (y, h) };
            [x, y, w, h]
        };
        let frames = || src.frames.iter().map(|f| (*f, upright(*f)));
        let wholly =
            frames().find(|(_, [x, y, w, h])| *x >= iw || *y >= ih || x + w <= 0.0 || y + h <= 0.0);
        // (half a pixel: a grid's rounding)
        let past = frames().find(|(_, [x, y, w, h])| {
            *x < -0.5 || *y < -0.5 || x + w > iw + 0.5 || y + h > ih + 0.5
        });
        if let Some(([x, y, w, h], _)) = wholly {
            report("src-outside-image", || {
                format!("({x}, {y}, {w}, {h}) is outside {} ({iw}x{ih})", name())
            });
        } else if let Some(([x, y, w, h], _)) = past {
            report("src-past-image-edge", || {
                format!(
                    "({x}, {y}, {w}, {h}) reaches past the edge of {} ({iw}x{ih})",
                    name()
                )
            });
        }
    }
    let part = |v: f32| (v - v.round()).abs() > 0.001;
    if let Some([_, _, w, h]) = src.frames.iter().find(|f| part(f[2]) || part(f[3])) {
        report("src-grid-uneven", || {
            format!("cells of {w}x{h}: the source is not divided into whole pixels")
        });
    }
}

/// Every source of a skin with where it is (`at`).
fn each_src(skin: &Skin, f: &mut dyn FnMut(&Src, String)) {
    for (k, o) in skin.objects.iter().enumerate() {
        let at = || object_name(k, o);
        match &o.kind {
            Kind::Image(s)
            | Kind::JudgeLine(s)
            | Kind::Bar { src: s, .. }
            | Kind::Slider { src: s, .. }
            | Kind::Gauge { src: s, .. }
            | Kind::Cover { src: s, .. }
            | Kind::Distribution(crate::CountBar { src: Some(s), .. }) => f(s, at()),
            Kind::Number { font, .. } => f(&font.src, at()),
            Kind::ImageSet { srcs, .. } => srcs.iter().for_each(|s| f(s, at())),
            _ => {}
        }
    }
    for (k, l) in skin.lanes.iter().enumerate() {
        let images = [
            ("note", &l.note),
            ("long note start", &l.ln_start),
            ("long note end", &l.ln_end),
            ("long note body", &l.ln_body),
            ("long note body active", &l.ln_body_active),
            ("mine", &l.mine),
            ("HCN start", &l.hcn_start),
            ("HCN end", &l.hcn_end),
            ("HCN body", &l.hcn_body),
            ("HCN body active", &l.hcn_body_active),
            ("HCN damage", &l.hcn_damage),
            ("HCN reactive", &l.hcn_reactive),
        ];
        for (what, s) in images {
            if let Some(s) = s {
                f(s, format!("lane {k} {what}"));
            }
        }
    }
    for (side, j) in skin.judges.iter().enumerate() {
        for (k, (s, _)) in j
            .judge
            .iter()
            .enumerate()
            .filter_map(|(k, x)| Some((k, x.as_ref()?)))
        {
            f(s, format!("judge {} image {k}", side + 1));
        }
        for (k, c) in j
            .combo
            .iter()
            .enumerate()
            .filter_map(|(k, x)| Some((k, x.as_ref()?)))
        {
            f(&c.font.src, format!("judge {} combo {k}", side + 1));
        }
    }
    for (s, _) in &skin.bar_lines {
        f(s, "bar line".into());
    }
    let Some(sl) = &skin.songlist else {
        return;
    };
    for (k, s) in sl.body.iter().enumerate() {
        if let Some(s) = s {
            f(s, format!("bar body {k}"));
        }
    }
    for (k, (font, _)) in sl
        .level
        .iter()
        .enumerate()
        .filter_map(|(k, x)| Some((k, x.as_ref()?)))
    {
        f(&font.src, format!("bar level {k}"));
    }
    let marks = [
        ("bar lamp", &sl.lamp),
        ("bar my lamp", &sl.my_lamp),
        ("bar rival lamp", &sl.rival_lamp),
        ("bar label", &sl.label),
        ("bar trophy", &sl.trophy),
    ];
    for (what, list) in marks {
        for (k, (s, _)) in list
            .iter()
            .enumerate()
            .filter_map(|(k, x)| Some((k, x.as_ref()?)))
        {
            f(s, format!("{what} {k}"));
        }
    }
    if let Some(s) = sl.graph.as_ref().and_then(|g| g.bar.src.as_ref()) {
        f(s, "bar graph".into());
    }
    if let Some((font, _)) = &sl.count {
        f(&font.src, "bar count".into());
    }
}
