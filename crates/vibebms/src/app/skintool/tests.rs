//! `vibebms skin render`: its command line, what it exits with, and the
//! built-in default skins' screens against pictures of them
//! (`tests/golden/render/*.png`; `GOLDEN_BLESS=1` draws them anew).

use super::render::{self, Args};
use super::sample::{self, PreviewScreen, Sample};
use crate::gfx::{soft, Gfx};
use crate::paths::Paths;
use crate::platform::Duration;
use std::path::{Path, PathBuf};

/// Held by each test that draws a screen: one at a time, as drawing on the
/// CPU (or a software GPU's threads) takes a core or more for a while,
/// which the other tests running beside them are not kept waiting for.
fn drawing() -> std::sync::MutexGuard<'static, ()> {
    static DRAWING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    DRAWING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

#[test]
fn the_command_line() {
    let a = Args::parse(&args(&[
        "s.json",
        "--time",
        "1500",
        "--size=640x360",
        "--option",
        "Lane = On",
        "--option=Cover=Off",
        "-o",
        "x.png",
        "--screen",
        "play",
        "--skins-root",
        "skins",
    ]))
    .unwrap();
    assert_eq!(
        a,
        Args {
            skin: "s.json".into(),
            screen: Some("play".into()),
            time_ms: 1500,
            size: Some((640, 360)),
            options: vec![("Lane".into(), "On".into()), ("Cover".into(), "Off".into())],
            skins_root: Some("skins".into()),
            out: Some("x.png".into()),
            help: false,
        }
    );
    let a = Args::parse(&args(&["--", "-odd.json"])).unwrap();
    assert_eq!(
        (a.skin, a.time_ms, a.size),
        ("-odd.json".into(), 5000, None)
    );
    assert_eq!(a.out, None);
    let named = Args::parse(&args(&["dir/my skin.lr2skin"])).unwrap();
    assert_eq!(
        named.out_path(PreviewScreen::Select),
        PathBuf::from("my skin-select.png")
    );
    assert!(Args::parse(&args(&["-h"])).unwrap().help);
    for (bad, why) in [
        (&[][..], "which skin file?"),
        (&["a.json", "b.json"][..], "one skin file only (\"b.json\")"),
        (
            &["a.json", "--size", "0x10"][..],
            "--size 0x10: 1 to 8192 a side",
        ),
        (
            &["a.json", "--size", "10"][..],
            "--size 10: <width>x<height>",
        ),
        (
            &["a.json", "--time", "-1"][..],
            "--time -1: milliseconds, 0 to 3600000",
        ),
        (
            &["a.json", "--screen", "decide"][..],
            "--screen decide: select, play or result",
        ),
        (
            &["a.json", "--option", "x"][..],
            "--option x: <name>=<choice>",
        ),
        (&["a.json", "--out"][..], "--out needs a value"),
        (&["a.json", "--json"][..], "unknown option --json"),
    ] {
        assert_eq!(Args::parse(&args(bad)).unwrap_err(), why, "{bad:?}");
    }
}

/// A temporary folder, removed when dropped.
struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Temp {
        let dir =
            std::env::temp_dir().join(format!("vibebms-render-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Temp(dir)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn builtin(name: &str) -> PathBuf {
    PathBuf::from(crate::platform::vfs::BUILTIN)
        .join("skins/default")
        .join(name)
}

/// The exit status and the warnings of `render` with `a` (the data
/// folder at `root`).
fn run(root: &Path, a: &[&str]) -> (i32, Vec<String>) {
    // (as the game does before its subcommands)
    crate::skin::install();
    let paths = Paths::at(root.join("data"));
    let a = match Args::parse(&args(a)) {
        Ok(a) => a,
        Err(_) => return (2, Vec::new()),
    };
    let mut warned = Vec::new();
    let code = match render::render(&paths, &a, &mut |w| warned.push(w)) {
        Ok(_) => 0,
        Err(render::Failed(code, e)) => {
            eprintln!("{e}");
            code
        }
    };
    (code, warned)
}

/// `p` (a full path) as a path from the working folder, `..` and all
/// (`None` on another drive).
fn from_here(p: &Path) -> Option<PathBuf> {
    use std::path::Component;
    let here = std::env::current_dir().ok()?;
    let (mut a, mut b) = (here.components().peekable(), p.components().peekable());
    while a.peek().is_some() && a.peek() == b.peek() {
        a.next();
        b.next();
    }
    if matches!(b.peek(), Some(Component::Prefix(_))) {
        return None;
    }
    let mut rel: PathBuf = a.map(|_| Component::ParentDir).collect();
    rel.extend(b);
    Some(rel)
}

/// A built-in skin drawn into a PNG file of the size asked; a skin that
/// does not load fails (1); a file that is not there, a skin of a screen
/// that cannot be previewed or one asked for on another screen is a
/// wrong command line (2); options it does not have are said.
#[test]
fn the_command_draws_and_exits() {
    let _drawing = drawing();
    let t = Temp::new("command");
    let out = t.0.join("select.png");
    let select = builtin("select.json");
    let select = select.to_str().unwrap();
    let o = out.to_str().unwrap();
    let (code, warned) = run(
        &t.0,
        &[select, "--size", "320x180", "-o", o, "--option", "No=Such"],
    );
    assert_eq!(code, 0);
    assert_eq!(
        warned,
        ["<builtin>/skins/default/select.json has no option \"No\""]
    );
    let img = image::open(&out).unwrap();
    assert_eq!((img.width(), img.height()), (320, 180));

    let lr2 = |name: &str, text: &str| {
        let p = t.0.join(name);
        std::fs::write(&p, text).unwrap();
        p.to_string_lossy().into_owned()
    };
    // a skin of the player's: a red square on a song select of 640x480,
    // its image read from its skins folder
    let mine = t.0.join("skins/mine");
    std::fs::create_dir_all(&mine).unwrap();
    image::RgbaImage::from_pixel(8, 8, image::Rgba([255, 0, 0, 255]))
        .save(mine.join("red.png"))
        .unwrap();
    let own = lr2(
        "skins/mine/select.lr2skin",
        "#INFORMATION,5,Mine,me\n#RESOLUTION,0\n#IMAGE,red.png\n\
         #SRC_IMAGE,0,0,0,0,8,8,1,1,0,0\n#DST_IMAGE,0,0,100,100,64,32,0,255,255,255,255\n",
    );
    let red_square = |out: &Path| {
        let img = image::open(out).unwrap().to_rgba8();
        assert_eq!(img.dimensions(), (640, 480));
        assert_eq!(img.get_pixel(120, 110).0, [255, 0, 0, 255]);
        assert_ne!(img.get_pixel(90, 110).0, [255, 0, 0, 255]);
    };
    assert_eq!(run(&t.0, &[&own, "-o", o]).0, 0);
    red_square(&out);
    // its skins folder named from the working folder
    if let Some(rel) = from_here(&t.0.join("skins")) {
        let rel = rel.to_str().unwrap();
        assert_eq!(run(&t.0, &[&own, "--skins-root", rel, "-o", o]).0, 0);
        red_square(&out);
    }
    // a picture is not written over a folder, nor into one not there, and
    // nothing is left beside it
    assert_eq!(run(&t.0, &[select, "-o", t.0.to_str().unwrap()]).0, 2);
    let nowhere = t.0.join("no/such.png");
    assert_eq!(run(&t.0, &[select, "-o", nowhere.to_str().unwrap()]).0, 2);
    let left: Vec<_> = std::fs::read_dir(&t.0)
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .filter(|n| n.to_string_lossy().ends_with(".tmp"))
        .collect();
    assert_eq!(left, Vec::<std::ffi::OsString>::new());

    let broken = lr2("broken.json", "{\"type\": 5, \"destination\": [");
    assert_eq!(run(&t.0, &[&broken, "-o", o]).0, 1);
    let keys = lr2("keys.lr2skin", "#INFORMATION,8,Keys,me\n");
    assert_eq!(run(&t.0, &[&keys, "-o", o]).0, 2);
    let missing = t.0.join("missing.json");
    assert_eq!(run(&t.0, &[missing.to_str().unwrap()]).0, 2);
    assert_eq!(run(&t.0, &[select, "--screen", "play", "-o", o]).0, 2);
    assert_eq!(run(&t.0, &[select, "--size", "1x"]).0, 2);
    // the exit status of the whole command
    let paths = Paths::at(t.0.join("data"));
    assert_eq!(super::run(&paths, &args(&["render", "--size"])), 2);
    assert_eq!(super::run(&paths, &args(&["render", "--help"])), 0);
}

/// What a skin picks at random (a file of a `*` path, its script's
/// `math.random`) and the time its script reads are the same each time it
/// is drawn: the first file by name, and noon UTC.
#[test]
fn a_skin_draws_the_same_each_time() {
    let _drawing = drawing();
    let t = Temp::new("same");
    let dir = t.0.join("skins/lua");
    std::fs::create_dir_all(dir.join("img")).unwrap();
    for (name, rgb) in [("a.png", [255, 0, 0]), ("b.png", [0, 0, 255])] {
        let px = image::Rgba([rgb[0], rgb[1], rgb[2], 255]);
        image::RgbaImage::from_pixel(8, 8, px)
            .save(dir.join("img").join(name))
            .unwrap();
    }
    let skin = dir.join("select.luaskin");
    std::fs::write(
        &skin,
        r#"
local s = { type = 5, name = "Same", w = 640, h = 480 }
s.source = { { id = 1, path = "img/*.png" } }
s.image = { { id = "i", src = 1, x = 0, y = 0, w = 8, h = 8 } }
local x = math.random(0, 560)
local hour = os.date("*t").hour
s.destination = { { id = "i", dst = { { x = x, y = hour * 10, w = 64, h = 32 } } } }
return s
"#,
    )
    .unwrap();
    let skin = skin.to_str().unwrap();
    let pictures: Vec<image::RgbaImage> = (0..2)
        .map(|n| {
            let out = t.0.join(format!("{n}.png"));
            assert_eq!(run(&t.0, &[skin, "-o", out.to_str().unwrap()]).0, 0);
            image::open(&out).unwrap().to_rgba8()
        })
        .collect();
    assert!(pictures[0] == pictures[1], "drawn otherwise again");
    let rows: Vec<u32> = (pictures[0].enumerate_pixels())
        .filter(|(_, _, p)| p.0 == [255, 0, 0, 255])
        .map(|(_, y, _)| y)
        .collect();
    assert!(!pictures[0].pixels().any(|p| p.0 == [0, 0, 255, 255]));
    // 32 rows, their bottom at 12 x 10 from the bottom (480)
    assert_eq!(rows.first().zip(rows.last()), Some((&328, &359)));
}

/// The size the screens are drawn at against their pictures.
const SIZE: (u32, u32) = (640, 360);

/// Built-in skin `name`'s `screen` at `ms` of its clock, as RGBA rows of
/// [`SIZE`], into textures of `gfx`.
fn draw_into(gfx: &mut Gfx, name: &str, screen: PreviewScreen, ms: u64) -> crate::gfx::Batch {
    let skin = builtin(name);
    let s = Sample {
        skin: &skin,
        skins_root: vibebms_skin::check::skins_root_of(&skin),
        screen,
        options: &[],
        size: SIZE,
        time: Duration::from_millis(ms),
    };
    let (batch, took) = sample::draw(gfx, &s).unwrap();
    assert_eq!(took.as_deref(), Some(skin.as_path()));
    assert_eq!(soft::undrawn(gfx, &batch), 0);
    batch
}

fn picture(name: &str, screen: PreviewScreen, ms: u64) -> Vec<u8> {
    let mut gfx = Gfx::in_memory();
    let batch = draw_into(&mut gfx, name, screen, ms);
    soft::rasterize(&gfx, &batch, SIZE.0, SIZE.1, crate::gfx::theme::BACKGROUND)
}

/// Pixels of `a` and `b` that differ by more than 2 of 255 in a channel.
fn differing(a: &[u8], b: &[u8]) -> usize {
    (a.chunks(4).zip(b.chunks(4)))
        .filter(|(p, q)| p.iter().zip(*q).any(|(x, y)| x.abs_diff(*y) > 2))
        .count()
}

/// `px` against the picture `name` (`GOLDEN_BLESS=1`: written anew): at
/// most one pixel in a thousand differs by more than 2 of 255 in a
/// channel. A picture that differs is written beside the test's temporary
/// files, to be looked at.
fn check(name: &str, px: Vec<u8>) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden/render")
        .join(format!("{name}.png"));
    let img = image::RgbaImage::from_raw(SIZE.0, SIZE.1, px).unwrap();
    if std::env::var_os("GOLDEN_BLESS").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        img.save(&path).unwrap();
        return;
    }
    let want = image::open(&path).unwrap().to_rgba8();
    assert_eq!(want.dimensions(), SIZE, "{}", path.display());
    let n = differing(want.as_raw(), img.as_raw());
    if n * 1000 > (SIZE.0 * SIZE.1) as usize {
        let got = std::env::temp_dir().join(format!("vibebms-render-{name}.png"));
        img.save(&got).unwrap();
        panic!(
            "{n} pixels differ from {}: drawn now is {}",
            path.display(),
            got.display()
        );
    }
}

/// Built-in skin `name`'s `screen` at 5 s, drawn twice the same to the
/// byte, against picture `golden`.
fn looks_the_same(name: &str, screen: PreviewScreen, golden: &str) {
    let _drawing = drawing();
    let px = picture(name, screen, 5000);
    assert!(
        px == picture(name, screen, 5000),
        "{name} drawn otherwise again"
    );
    check(golden, px);
}

#[test]
fn the_built_in_song_select_looks_the_same() {
    looks_the_same("select.json", PreviewScreen::Select, "select");
}

/// The play at 5 s: the bot's notes falling, some judged.
#[test]
fn the_built_in_play_looks_the_same() {
    looks_the_same("play7.json", PreviewScreen::Play(7), "play7");
}

#[test]
fn the_built_in_result_looks_the_same() {
    looks_the_same("result.json", PreviewScreen::Result, "result");
}

/// The song select drawn on the GPU (a software one where there is no
/// other) as here: at most 1% of the pixels differ by more than 2 of 255.
/// Skipped without one.
#[test]
fn the_gpu_draws_a_screen_the_same() {
    let _drawing = drawing();
    let mut off = match crate::gfx::Offscreen::new(SIZE.0, SIZE.1) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("no headless drawing ({e}): skipped");
            return;
        }
    };
    off.gfx.keep_pixels();
    let batch = draw_into(&mut off.gfx, "select.json", PreviewScreen::Select, 5000);
    let clear = crate::gfx::theme::BACKGROUND;
    let gpu = match off.frame(&batch, clear) {
        Ok(px) => px,
        Err(e) => {
            eprintln!("the headless frame failed ({e}): skipped");
            return;
        }
    };
    let px = soft::rasterize(&off.gfx, &batch, SIZE.0, SIZE.1, clear);
    let n = differing(&gpu, &px);
    assert!(n * 100 <= (SIZE.0 * SIZE.1) as usize, "{n} pixels differ");
}
