//! `vibebms skin render`: a skin's screen drawn as the game draws it, at
//! a time of the screen's clock, into a PNG picture, with no GPU: the
//! game's scenes in a made-up world ([`super::sample`]) record the frame,
//! which is drawn on the CPU ([`crate::gfx::soft`]).

use super::sample::{self, PreviewScreen, Sample};
use crate::gfx::{soft, Gfx};
use crate::paths::Paths;
use crate::platform::Duration;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const USAGE: &str = "\
usage: vibebms skin render <skin file> [options]

  <skin file>                 a skin file (.lr2skin, .csv, .json, .luaskin), or a built-in one
                              (<builtin>/skins/default/select.json)
  --screen <screen>           select, play or result: the screen it is drawn on (default: the
                              one its type is for, which it must be)
  --time <ms>                 the time on the screen's clock, from its start (a play's from
                              its lead-in) (default 5000)
  --size <W>x<H>              the picture's size (default: the skin's own)
  --option <name>=<choice>    a custom option's choice (again for more)
  --skins-root <dir>          the skins folder the skin reads its files from (default: as
                              `vibebms skin check` finds it)
  -o, --out <file.png>        the picture (default: <skin file's name>-<screen>.png here),
                              replaced if it is there
  --                          what follows is the skin file

The screen shows a few made-up songs, a play of a made-up chart by autoplay and its result,
in English and the game's own font, at noon on 1 June 2026 (UTC), so that the same skin draws
the same picture anywhere: what a skin picks at random (a file of a `*` path, its scripts'
math.random) it picks the same way each time.

exit status: 0 drawn, 1 the skin could not be drawn (it does not load, or its screen does not
take it) or the picture not written, 2 a wrong command line, an argument that cannot be read,
a picture that cannot be written there, or a skin whose screen cannot be previewed yet";

/// The largest picture side.
const MAX_SIDE: u32 = 8192;

/// The command line after `render`.
#[derive(Debug, PartialEq)]
pub struct Args {
    pub skin: PathBuf,
    pub screen: Option<String>,
    pub time_ms: u64,
    pub size: Option<(u32, u32)>,
    pub options: Vec<(String, String)>,
    pub skins_root: Option<PathBuf>,
    pub out: Option<PathBuf>,
    pub help: bool,
}

impl Args {
    pub fn parse(args: &[String]) -> Result<Args, String> {
        let mut skin = None;
        let mut a = Args {
            skin: PathBuf::new(),
            screen: None,
            time_ms: 5000,
            size: None,
            options: Vec::new(),
            skins_root: None,
            out: None,
            help: false,
        };
        let mut files_only = false;
        let mut it = super::super::cli::Args::new(args);
        while let Some(name) = it.next() {
            if files_only || !name.starts_with('-') || name == "-" {
                if skin.is_some() {
                    return Err(format!("one skin file only ({name:?})"));
                }
                skin = Some(PathBuf::from(name));
                continue;
            }
            let mut value = || it.value(name);
            match name {
                "--" => files_only = true,
                "-h" | "--help" => a.help = true,
                "--screen" => {
                    let v = value()?;
                    if !matches!(v.as_str(), "select" | "play" | "result") {
                        return Err(format!("--screen {v}: select, play or result"));
                    }
                    a.screen = Some(v);
                }
                "--time" => {
                    let v = value()?;
                    a.time_ms = match v.parse::<u64>() {
                        Ok(t) if t <= 3_600_000 => t,
                        _ => return Err(format!("--time {v}: milliseconds, 0 to 3600000")),
                    };
                }
                "--size" => {
                    let v = value()?;
                    let size = v.split_once(['x', 'X']).and_then(|(w, h)| {
                        Some((w.trim().parse::<u32>().ok()?, h.trim().parse::<u32>().ok()?))
                    });
                    a.size = match size {
                        Some((w, h))
                            if (1..=MAX_SIDE).contains(&w) && (1..=MAX_SIDE).contains(&h) =>
                        {
                            Some((w, h))
                        }
                        Some(_) => return Err(format!("--size {v}: 1 to {MAX_SIDE} a side")),
                        None => return Err(format!("--size {v}: <width>x<height>")),
                    };
                }
                "--option" => {
                    let v = value()?;
                    let (n, c) = (v.split_once('='))
                        .ok_or_else(|| format!("--option {v}: <name>=<choice>"))?;
                    a.options.push((n.trim().to_string(), c.trim().to_string()));
                }
                "--skins-root" => a.skins_root = Some(PathBuf::from(value()?)),
                "--out" | "-o" => a.out = Some(PathBuf::from(value()?)),
                n => return Err(format!("unknown option {n}")),
            }
        }
        if a.help {
            return Ok(a);
        }
        a.skin = skin.ok_or("which skin file?")?;
        Ok(a)
    }

    /// The picture it writes: `--out`, else `<skin file's name>-<screen>.png`.
    pub fn out_path(&self, screen: PreviewScreen) -> PathBuf {
        self.out.clone().unwrap_or_else(|| {
            let stem = self.skin.file_stem().unwrap_or_default().to_string_lossy();
            PathBuf::from(format!("{stem}-{}.png", screen.name()))
        })
    }
}

/// Why a render did not happen: its exit status and message.
#[derive(Debug)]
pub struct Failed(pub i32, pub String);

/// What a render made.
#[derive(Debug)]
pub struct Rendered {
    pub out: PathBuf,
    pub screen: PreviewScreen,
    pub size: (u32, u32),
}

/// `vibebms skin render` with `args` (after `render`): the exit status.
pub fn run(paths: &Paths, args: &[String]) -> i32 {
    let a = match Args::parse(args) {
        Ok(a) if a.help => {
            println!("{USAGE}");
            return 0;
        }
        Ok(a) => a,
        Err(e) => {
            eprintln!("vibebms skin render: {e}\n\n{USAGE}");
            return 2;
        }
    };
    let mut warn = |w: String| eprintln!("vibebms skin render: warning: {w}");
    match render(paths, &a, &mut warn) {
        Ok(r) => {
            println!(
                "{}: {} at {} ms, {}x{}",
                r.out.display(),
                r.screen.name(),
                a.time_ms,
                r.size.0,
                r.size.1
            );
            0
        }
        Err(Failed(code, e)) => {
            eprintln!("vibebms skin render: {e}");
            code
        }
    }
}

/// Render what `a` asks for (`paths`: the game's, whose skins folder a
/// skin may be in); `warn` is told what is drawn otherwise than asked.
pub fn render(paths: &Paths, a: &Args, warn: &mut dyn FnMut(String)) -> Result<Rendered, Failed> {
    let bad = |e: String| Failed(2, e);
    // (the skin loaded the same each time, from its first load on)
    let _fixed = sample::Fixed::on();
    let builtin = a.skin.starts_with(crate::platform::vfs::BUILTIN);
    let skin = if builtin {
        a.skin.clone()
    } else {
        if !a.skin.is_file() {
            return Err(bad(format!("{}: no such file", a.skin.display())));
        }
        std::path::absolute(&a.skin).unwrap_or_else(|_| a.skin.clone())
    };
    let shown = a.skin.display();
    // (by its full path, as the skin's: a skin reads the files below it)
    let root = match &a.skins_root {
        Some(r) => std::path::absolute(r).unwrap_or_else(|_| r.clone()),
        None => vibebms_skin::check::cli::file_skins_root(&skin, Some(&paths.skins)),
    };

    // the skin loaded as the skin select previews it: does it load, what
    // is it, how large, with which options
    let custom = crate::skin::custom_options(&skin, &root);
    for (name, choice) in &a.options {
        match custom.iter().find(|o| o.name == *name) {
            None => warn(format!("{shown} has no option {name:?}")),
            Some(o) if !o.labels.contains(choice) => warn(format!(
                "option {name:?} has no choice {choice:?} ({}): its default is drawn",
                o.labels.join(", ")
            )),
            Some(_) => {}
        }
    }
    let chosen: BTreeMap<String, String> = a.options.iter().cloned().collect();
    let user = crate::skin::UserSettings {
        options: crate::skin::user_options(&custom, Some(&chosen)),
        files: crate::skin::user_files(&custom, Some(&chosen)),
        offsets: Default::default(),
    };
    let loaded = crate::skin::load_file(
        &skin,
        &root,
        &user,
        &|_| None,
        Some(&crate::scene::skinselect::PreviewState),
        &crate::skin::image_size,
    )
    .map_err(|e| Failed(1, e))?;
    let screen = PreviewScreen::of(loaded.kind).map_err(|e| bad(format!("{shown}: {e}")))?;
    if let Some(s) = a.screen.as_deref().filter(|s| *s != screen.name()) {
        let kind = vibebms_skin::check::kind_name(loaded.kind);
        return Err(bad(format!(
            "{shown} is a {kind} skin: it is drawn on the {} screen, not {s}",
            screen.name()
        )));
    }
    let size = a.size.unwrap_or_else(|| {
        let side = |v: f32| (v.round() as u32).clamp(1, MAX_SIDE);
        (side(loaded.width), side(loaded.height))
    });
    let videos = (loaded.images.iter().flatten()).any(|p| crate::gfx::video::is_video(p));
    if videos && crate::gfx::video::ffmpeg().is_none() {
        warn("its videos are not drawn: ffmpeg was not found".into());
    }
    drop(loaded);
    let out = a.out_path(screen);
    writable(&out).map_err(bad)?;

    let sample = Sample {
        skin: &skin,
        skins_root: root,
        screen,
        options: &a.options,
        size,
        time: Duration::from_millis(a.time_ms),
    };
    let mut gfx = Gfx::in_memory();
    let drawn = {
        let _videos = crate::gfx::video::Offline::hold();
        sample::draw(&mut gfx, &sample)
    };
    let (batch, took) = drawn.map_err(|e| Failed(1, e))?;
    if took.as_deref() != Some(skin.as_path()) {
        return Err(Failed(
            1,
            format!("{shown}: the {} screen did not take it", screen.name()),
        ));
    }
    let undrawn = soft::undrawn(&gfx, &batch);
    if undrawn > 0 {
        warn(format!(
            "{undrawn} draws of images that are not there were left out"
        ));
    }
    let px = soft::rasterize(&gfx, &batch, size.0, size.1, crate::gfx::theme::BACKGROUND);
    write_png(&out, size, px).map_err(|e| Failed(1, format!("{}: {e}", out.display())))?;
    Ok(Rendered { out, screen, size })
}

/// Whether a picture can be written at `out`: not a folder, in a folder
/// that is there.
fn writable(out: &Path) -> Result<(), String> {
    if out.is_dir() {
        return Err(format!("{}: a folder, not a picture file", out.display()));
    }
    match out.parent().filter(|d| !d.as_os_str().is_empty()) {
        Some(d) if !d.is_dir() => Err(format!("{}: no such folder", d.display())),
        _ => Ok(()),
    }
}

/// `px` (RGBA rows) as a PNG file at `out`, in the place of what is there
/// once it is whole: written beside it first, under a name no other
/// program knows before.
fn write_png(out: &Path, (w, h): (u32, u32), px: Vec<u8>) -> Result<(), String> {
    use std::io::Write;
    let img = image::RgbaImage::from_raw(w, h, px).ok_or("the picture is short")?;
    let mut random = [0u8; 8];
    getrandom::fill(&mut random).map_err(|e| e.to_string())?;
    let name = out.file_name().unwrap_or_default().to_string_lossy();
    let temp = out.with_file_name(format!(".{name}.{}.tmp", vibebms_core::hex(&random)));
    let written = (|| {
        let file = std::fs::File::options()
            .write(true)
            .create_new(true)
            .open(&temp)
            .map_err(|e| e.to_string())?;
        let mut w = std::io::BufWriter::new(file);
        img.write_to(&mut w, image::ImageFormat::Png)
            .map_err(|e| e.to_string())?;
        w.flush().map_err(|e| e.to_string())?;
        std::fs::rename(&temp, out).map_err(|e| e.to_string())
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    written
}
