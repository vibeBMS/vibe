//! A skin checked: what the game does with it, said ([`check_file`]).
//!
//! The loaders run as the game runs them, under [`findings::collect`]:
//! what they drop, repair or refuse is a finding. A skin's scripts then
//! run a few frames against a still state, and the passes of [`lint`]
//! look at the whole model. The skin is loaded once with its defaults
//! and once for each choice of its custom options (or each combination
//! of them, [`Sweep`]); what is found with some choices only says which.
//! Nothing is written: the crash guard is not armed, and what scripts
//! write goes nowhere ([`crate::script`]).

pub mod cli;
mod lint;
#[cfg(test)]
mod tests;

use crate::findings::{self, Finding, Severity};
use crate::script::Overlay;
use crate::{fs, Kind, Skin, SkinFormat, SkinState, SkinType, UserSettings};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Which choices of a skin's custom options are loaded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sweep {
    /// The defaults (and the options given) only.
    Defaults,
    /// Each choice of each option, the others at their defaults.
    EachChoice,
    /// Every combination, when there are at most `max` (else
    /// [`Sweep::EachChoice`], said with `sweep-capped`).
    All { max: usize },
}

/// The loads of a skin a check makes at most by default (option sets,
/// the defaults first): `--all-options` combinations, or each choice.
pub const ALL_MAX: usize = 256;

/// The time a check gives a skin file by default, all its loads.
pub const FILE_TIME: Duration = Duration::from_secs(60);

/// Decodes an image: its size, or why not.
pub type Decode<'a> = &'a dyn Fn(&Path) -> Result<(u32, u32), String>;

/// How a skin is checked.
pub struct CheckOptions<'a> {
    /// The skins folder (`None`: [`skins_root_of`]).
    pub skins_root: Option<PathBuf>,
    /// Custom options chosen, (name, choice): the others vary.
    pub options: Vec<(String, String)>,
    pub sweep: Sweep,
    /// The loads made at most (`Sweep::All` over it loads each choice).
    pub max_loads: usize,
    /// The time the loads of the file may take: past it, the option sets
    /// left are not loaded (said with `check-time-limit`).
    pub time_limit: Duration,
    /// What the skin reads of the game while it is built and its scripts
    /// run.
    pub state: &'a dyn SkinState,
    /// A video's size (the game asks its video decoder).
    pub video_size: &'a dyn Fn(&Path) -> Option<(u32, u32)>,
    /// Decodes an image the skin draws from: its size, or why not.
    pub decode: Option<Decode<'a>>,
    /// Scene times (ms) the scripts run and the destinations are
    /// evaluated at.
    pub frame_times_ms: Vec<i64>,
}

impl<'a> CheckOptions<'a> {
    /// The defaults: each choice of each option, `state`, no videos
    /// measured, nothing decoded.
    pub fn new(state: &'a dyn SkinState) -> CheckOptions<'a> {
        CheckOptions {
            skins_root: None,
            options: Vec::new(),
            sweep: Sweep::EachChoice,
            max_loads: ALL_MAX,
            time_limit: FILE_TIME,
            state,
            video_size: &|_| None,
            decode: None,
            frame_times_ms: vec![0, 1000, 5000],
        }
    }
}

/// A skin at its start, nothing playing: timer 0 (the scene's start) on,
/// options off, no numbers or texts.
pub struct Still;

impl SkinState for Still {
    fn timer(&self, id: i32) -> Option<i64> {
        (id == 0).then_some(0)
    }
    fn option(&self, id: i32) -> bool {
        id < 0
    }
    fn number(&self, _: i32) -> Option<i64> {
        None
    }
    fn text(&self, _: i32) -> Option<std::borrow::Cow<'_, str>> {
        None
    }
    fn rate(&self, _: i32) -> f32 {
        0.0
    }
}

/// What the check of one skin file found.
#[derive(Clone, Debug)]
pub struct Report {
    pub file: PathBuf,
    /// The skins folder it was checked with.
    pub skins_root: PathBuf,
    pub kind: Option<SkinType>,
    /// Its custom options (for the options given to be told apart).
    pub custom_options: Vec<crate::CustomOption>,
    pub findings: Vec<Finding>,
}

impl Report {
    pub fn count(&self, severity: Severity) -> usize {
        self.findings
            .iter()
            .filter(|f| f.severity == severity)
            .count()
    }

    pub fn errors(&self) -> usize {
        self.count(Severity::Error)
    }

    pub fn warnings(&self) -> usize {
        self.count(Severity::Warning)
    }

    /// `{"file": …, "kind": …, "type": …, "findings": […]}`
    /// (docs/SKINS.md, "Checking a skin").
    pub fn to_json(&self) -> serde_json::Value {
        let path = |p: &Path| p.to_string_lossy().into_owned();
        let findings: Vec<serde_json::Value> = self
            .findings
            .iter()
            .map(|f| {
                let options: Vec<Vec<_>> = (f.options.iter())
                    .map(|set| {
                        (set.iter())
                            .map(|(name, choice)| serde_json::json!({"name": name, "choice": choice}))
                            .collect()
                    })
                    .collect();
                serde_json::json!({
                    "severity": f.severity,
                    "code": f.code,
                    "message": f.message,
                    "file": f.file.as_deref().map(path),
                    "line": f.line,
                    "at": f.at,
                    "options": options,
                })
            })
            .collect();
        serde_json::json!({
            "file": path(&self.file),
            "skins_root": path(&self.skins_root),
            "kind": self.kind.map(kind_name),
            "type": self.kind.map(SkinType::id),
            "findings": findings,
        })
    }

    /// One line a finding (`file:line: error[code]: message`), with the
    /// options it was seen with below; `quiet` leaves infos out.
    pub fn write_human(
        &self,
        w: &mut dyn std::io::Write,
        color: bool,
        quiet: bool,
    ) -> std::io::Result<()> {
        for f in &self.findings {
            if quiet && f.severity == Severity::Info {
                continue;
            }
            let file = plain(
                &f.file
                    .as_deref()
                    .unwrap_or(&self.file)
                    .display()
                    .to_string(),
            );
            let place = match f.line {
                Some(n) => format!("{file}:{n}"),
                None => file.to_string(),
            };
            let (on, off) = match (color, f.severity) {
                (false, _) => ("", ""),
                (true, Severity::Error) => ("\x1b[1;31m", "\x1b[0m"),
                (true, Severity::Warning) => ("\x1b[1;33m", "\x1b[0m"),
                (true, Severity::Info) => ("\x1b[1;36m", "\x1b[0m"),
            };
            let at =
                f.at.as_deref()
                    .map(|a| format!("{}: ", plain(a)))
                    .unwrap_or_default();
            let sev = f.severity.name();
            let message = plain(&f.message);
            writeln!(w, "{place}: {on}{sev}[{}]{off}: {at}{message}", f.code)?;
            if !f.options.is_empty() {
                let sets: Vec<String> = (f.options.iter())
                    .map(|set| {
                        let o: Vec<String> =
                            set.iter().map(|(n, c)| format!("{n} = {c}")).collect();
                        plain(&o.join(", "))
                    })
                    .collect();
                writeln!(w, "  with options: {}", sets.join("; "))?;
            }
        }
        Ok(())
    }
}

/// `s` on one line, as it reads: line ends and other control characters
/// (a terminal's escapes) written as escapes, so that what a skin says
/// cannot pass for lines of the report.
fn plain(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push(' '),
            // (and what turns text around)
            c if c.is_control()
                || matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') =>
            {
                out.extend(c.escape_unicode())
            }
            c => out.push(c),
        }
    }
    out
}

/// A skin type's name in a report (`play7`, `select`, …).
pub fn kind_name(k: SkinType) -> String {
    match k {
        SkinType::Play7 => "play7",
        SkinType::Play5 => "play5",
        SkinType::Play14 => "play14",
        SkinType::Play10 => "play10",
        SkinType::Play9 => "play9",
        SkinType::Play4 => "play4",
        SkinType::Play6 => "play6",
        SkinType::Play8 => "play8",
        SkinType::Select => "select",
        SkinType::Decide => "decide",
        SkinType::Result => "result",
        SkinType::KeyConfig => "key-config",
        SkinType::SkinSelect => "skin-select",
        SkinType::SoundSet => "sound-set",
        SkinType::Battle7 => "battle7",
        SkinType::Battle5 => "battle5",
        SkinType::CourseResult => "course-result",
        SkinType::Other(n) => return format!("other-{n}"),
    }
    .to_string()
}

/// The skins folder an ancestor of `path` is by its name: LR2's
/// `LR2files/Theme`, else the nearest folder named `skins` (vibeBMS's) or
/// `skin` (beatoraja's).
pub fn named_root(path: &Path) -> Option<PathBuf> {
    let named = |p: &Path, n: &str| p.file_name().is_some_and(|x| x.eq_ignore_ascii_case(n));
    let mut up = path.ancestors().skip(1);
    (up.clone())
        .find(|a| named(a, "theme") && a.parent().is_some_and(|p| named(p, "lr2files")))
        .or_else(|| up.find(|a| named(a, "skins") || named(a, "skin")))
        .map(Path::to_path_buf)
}

/// The skins folder of LR2 skin file `path` by the theme its paths name
/// (`LR2files\Theme\<theme>\...` is `<root>/<theme>/...`): the folder
/// above its ancestor of that name.
pub(super) fn theme_root(path: &Path) -> Option<PathBuf> {
    if SkinFormat::of(path) != Some(SkinFormat::Lr2) {
        return None;
    }
    let b = fs::read_capped(path, crate::TEXT_MAX).ok()?;
    let text = vibebms_core::encoding::decode_text(&b).replace('\\', "/");
    let at = text.to_ascii_lowercase().find("lr2files/theme/")?;
    let theme = text[at + "lr2files/theme/".len()..]
        .split(['/', ',', '\n'])
        .next()?;
    let theme = theme.trim();
    (path.ancestors().skip(1))
        .find(|a| {
            a.file_name()
                .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(theme))
        })
        .and_then(Path::parent)
        .map(Path::to_path_buf)
}

/// The skins folder of a skin file, as the game's would be: a built-in
/// skin's own folder; else [`named_root`]; else, for an LR2 skin, the
/// folder above the theme it names; else its own folder.
pub fn skins_root_of(path: &Path) -> PathBuf {
    let own = || path.parent().unwrap_or(Path::new("")).to_path_buf();
    if path.starts_with(fs::BUILTIN) {
        return own();
    }
    (named_root(path))
        .or_else(|| theme_root(path))
        .unwrap_or_else(own)
}

/// Folders below the skins folder the game's skin list looks into
/// ([`crate::find_skins`]).
pub(super) const LIST_DEPTH: usize = 4;

/// The sides of an image over which some GPUs (WebGL2's least) draw it
/// scaled down.
const SMALL_GPU_SIDE: u32 = 2048;

/// The custom option choices of one load: (name, choice) set apart from
/// the defaults and the options given.
type Choices = Vec<(String, String)>;

/// Check the skin file `path`.
pub fn check_file(path: &Path, o: &CheckOptions) -> Report {
    let report = check_loads(path, o);
    // (the archives a skin's files came from are not held after it)
    crate::formats::dxa::clear_cache();
    report
}

fn check_loads(path: &Path, o: &CheckOptions) -> Report {
    let started = web_time::Instant::now();
    let root = o.skins_root.clone().unwrap_or_else(|| skins_root_of(path));
    let mut report = Report {
        file: path.to_path_buf(),
        skins_root: root.clone(),
        kind: None,
        custom_options: Vec::new(),
        findings: Vec::new(),
    };
    let (readable, mut found) = findings::collect(|| {
        let _here = findings::here(Some(path), None, None);
        if !fs::is_there(path) {
            findings::report("file-unreadable", || "not a file".into());
        } else if !fs::readable(path, crate::TEXT_MAX) {
            findings::report("file-unreadable", || {
                "over 16 MiB, or no file to read: not read".into()
            });
        } else if SkinFormat::of(path).is_none_or(|f| f == SkinFormat::SoundSet) {
            findings::report("not-listed", || {
                "not a skin file (.lr2skin, .csv, .json, .luaskin)".into()
            });
        } else {
            return true;
        }
        false
    });
    if !readable {
        report.findings = found;
        return report;
    }
    // what the skin list shows (read again, not as an earlier listing
    // left it: the loads after go on from this, as the game's do)
    let ((header, options), listing) = findings::collect(|| {
        findings::fresh(|| {
            let _here = findings::here(Some(path), None, None);
            let header = crate::header(path, &root);
            (header, crate::custom_options(path, &root))
        })
    });
    let failed = listing.iter().any(|f| f.severity == Severity::Error);
    found.extend(listing);
    let ((), more) = findings::collect(|| {
        let _here = findings::here(Some(path), None, None);
        listing_rules(path, &root, header.is_some() || failed);
    });
    found.extend(more);
    report.kind = header.as_ref().map(|h| h.0);

    // the loads
    let sizes: RefCell<HashMap<PathBuf, Option<(u32, u32)>>> = RefCell::default();
    let measure = |p: &Path| -> Option<(u32, u32)> {
        if let Some(s) = sizes.borrow().get(p) {
            return *s;
        }
        let mut s = crate::image_size_with(p, o.video_size);
        if s.is_none() && crate::media::is_video(p) && fs::is_there(p) {
            // the game draws it where it can decode videos: measured as
            // a stand-in, so that what draws from it is checked
            findings::report("video-needs-ffmpeg", || {
                format!("{} is drawn only where ffmpeg is installed", p.display())
            });
            s = Some((1, 1));
        }
        sizes.borrow_mut().insert(p.to_path_buf(), s);
        s
    };
    let (sets, capped) = option_sets(&options, &o.options, o.sweep, o.max_loads);
    if let Some(why) = capped {
        found.push(finding_in(path, "sweep-capped", || why));
    }
    let mut images = Images::default();
    let mut defaults_load = None;
    for (k, choices) in sets.iter().enumerate() {
        // (the defaults are always loaded)
        if k > 0 && started.elapsed() >= o.time_limit {
            let (left, limit) = (sets.len() - k, o.time_limit.as_secs());
            found.push(finding_in(path, "check-time-limit", || {
                format!(
                    "{left} of {} option sets not loaded: over the {limit} s a file may take",
                    sets.len()
                )
            }));
            break;
        }
        let user = settings(&options, &o.options, choices);
        let (loaded, mut seen) = findings::collect(|| {
            let _here = findings::here(Some(path), None, None);
            let r = crate::load_file(path, &root, &user, &|_| None, Some(o.state), &measure);
            if let Ok(skin) = &r {
                exercise(skin, o.state, &o.frame_times_ms);
                lint::model(skin, &|p: &Path| measure(p));
            }
            r
        });
        match &loaded {
            Ok(skin) => images.add(skin),
            Err(e) => {
                let said = seen.iter().any(|f| f.severity == Severity::Error);
                let why = (e.strip_prefix(&format!("{}: ", path.display())))
                    .unwrap_or(e)
                    .split("\nstack traceback:")
                    .next()
                    .unwrap_or_default()
                    .to_string();
                if !choices.is_empty() && defaults_load == Some(true) {
                    seen.push(finding_in(path, "custom-option-combo-fails", || {
                        format!("not loaded with these options: {why}")
                    }));
                } else if !said {
                    seen.push(finding_in(path, "load-failed", || why));
                }
            }
        }
        if choices.is_empty() {
            defaults_load = Some(loaded.is_ok());
            if let (Ok(skin), None) = (&loaded, report.kind) {
                report.kind = Some(skin.kind);
            }
        } else {
            for f in &mut seen {
                f.options = vec![choices.clone()];
            }
        }
        found.extend(seen);
    }
    found.extend(images.findings(path, &|p: &Path| measure(p), o.decode));
    report.findings = merge(found);
    report.custom_options = options;
    report
}

/// A finding in `file` made outside the loaders.
fn finding_in(file: &Path, code: &'static str, message: impl FnOnce() -> String) -> Finding {
    let ((), mut f) = findings::collect(|| findings::report_in(code, Some(file), None, message));
    f.remove(0)
}

/// The rules of the game's skin list: a skin file of the list's kinds,
/// in a folder it looks into, that says what it is (`said`).
fn listing_rules(path: &Path, root: &Path, said: bool) {
    let ext = crate::fs::ext_lower(path);
    if ext == "csv" {
        findings::report("not-listed", || {
            "the skin list shows .lr2skin, .json and .luaskin files: name it .lr2skin".into()
        });
    }
    if let Ok(rel) = path.strip_prefix(root) {
        let folders = rel.components().count().saturating_sub(1);
        if folders > LIST_DEPTH {
            findings::report("not-listed", || {
                format!(
                    "{folders} folders below the skins folder: the skin list looks {LIST_DEPTH} deep"
                )
            });
        }
    }
    if !said {
        findings::report("not-listed", || {
            "it says no type (#INFORMATION / \"type\"): the skin list does not show it".into()
        });
    }
}

/// The option choices loaded: the defaults first, then those `sweep`
/// asks for, as the choices set apart from `given`, at most `max` in all;
/// and what was left out, if anything.
fn option_sets(
    options: &[crate::CustomOption],
    given: &[(String, String)],
    sweep: Sweep,
    max: usize,
) -> (Vec<Choices>, Option<String>) {
    let given_of = |o: &crate::CustomOption| {
        let g = given.iter().rev().find(|(n, _)| *n == o.name);
        o.chosen(g.map(|(_, c)| c.as_str()))
    };
    // (an option given is not varied)
    let free: Vec<&crate::CustomOption> = (options.iter())
        .filter(|o| o.labels.len() > 1 && !given.iter().any(|(n, _)| *n == o.name))
        .collect();
    let max = max.max(1);
    let each = |why: Option<String>| {
        let mut sets = vec![Vec::new()];
        for o in &free {
            for (k, label) in o.labels.iter().enumerate() {
                if k != given_of(o) {
                    sets.push(vec![(o.name.clone(), label.clone())]);
                }
            }
        }
        if sets.len() > max {
            let why = format!(
                "{}{} option sets, each choice of each option: the first {max} are loaded",
                why.map(|w| w + "; ").unwrap_or_default(),
                sets.len()
            );
            sets.truncate(max);
            return (sets, Some(why));
        }
        (sets, why)
    };
    match sweep {
        Sweep::Defaults => (vec![Vec::new()], None),
        Sweep::EachChoice => each(None),
        Sweep::All { max: all } => {
            let all = all.min(max);
            let n = (free.iter()).try_fold(1usize, |n, o| n.checked_mul(o.labels.len()));
            if n.is_none_or(|n| n > all) {
                return each(Some(format!(
                    "more than {all} combinations of its options: each choice is loaded instead"
                )));
            }
            let mut sets: Vec<Choices> = vec![Vec::new()];
            for o in &free {
                let def = given_of(o);
                sets = (sets.into_iter())
                    .flat_map(|s| {
                        (o.labels.iter().enumerate()).map(move |(k, label)| {
                            let mut s = s.clone();
                            if k != def {
                                s.push((o.name.clone(), label.clone()));
                            }
                            s
                        })
                    })
                    .collect();
            }
            // (the defaults first: a combination that fails is told
            // from a skin that fails anyway by them)
            sets.sort_by_key(|s| !s.is_empty());
            (sets, None)
        }
    }
}

/// The user settings of a load: the options `given`, then `choices`.
fn settings(
    options: &[crate::CustomOption],
    given: &[(String, String)],
    choices: &[(String, String)],
) -> UserSettings {
    let chosen: std::collections::BTreeMap<String, String> =
        given.iter().chain(choices).cloned().collect();
    UserSettings {
        options: crate::user_options(options, Some(&chosen)),
        files: crate::user_files(options, Some(&chosen)),
        offsets: HashMap::new(),
    }
}

/// Run a loaded skin's scripts for a frame at each of `times` and read
/// what each object shows then, as a scene's draw does.
fn exercise(skin: &Skin, st: &dyn SkinState, times: &[i64]) {
    let Some(rt) = skin.script.as_deref() else {
        return;
    };
    let ov = Overlay {
        st,
        rt: Some(rt),
        offsets: &skin.offsets,
    };
    for &t in times {
        rt.update(st, t);
        for (k, o) in skin.objects.iter().enumerate() {
            let at = findings::active().then(|| lint::object_name(k, o));
            let _here = findings::here(None, None, at.as_deref());
            if o.dst.eval(t, &ov).is_none() {
                continue;
            }
            match &o.kind {
                Kind::Image(s) | Kind::JudgeLine(s) | Kind::Cover { src: s, .. } => {
                    s.frame(t, &ov);
                }
                Kind::Number { id, font } => {
                    ov.number(*id);
                    font.src.frame(t, &ov);
                }
                Kind::Text { id, .. } => {
                    ov.text(*id);
                }
                Kind::Bar { src, id, .. } | Kind::Slider { src, id, .. } => {
                    ov.rate(*id);
                    src.frame(t, &ov);
                }
                Kind::ImageSet { srcs, id } => {
                    ov.button(*id);
                    for s in srcs {
                        s.frame(t, &ov);
                    }
                }
                _ => {}
            }
        }
    }
}

/// The images of a skin's loads: each file declared (by its first
/// index), and whether any load draws from it.
#[derive(Default)]
struct Images {
    declared: BTreeMap<PathBuf, usize>,
    used: HashSet<PathBuf>,
}

impl Images {
    fn add(&mut self, skin: &Skin) {
        let used = skin.used_images();
        for (i, p) in skin.images.iter().enumerate() {
            let Some(p) = p else { continue };
            self.declared.entry(p.clone()).or_insert(i);
            if used[i] {
                self.used.insert(p.clone());
            }
        }
    }

    /// What is found of the image files themselves.
    fn findings(
        &self,
        file: &Path,
        size: &dyn Fn(&Path) -> Option<(u32, u32)>,
        decode: Option<Decode>,
    ) -> Vec<Finding> {
        let ((), found) = findings::collect(|| {
            let _here = findings::here(Some(file), None, None);
            for (p, i) in &self.declared {
                if !self.used.contains(p) {
                    findings::report("image-unused", || {
                        format!("image {i} ({}): nothing draws from it", p.display())
                    });
                    continue;
                }
                if crate::media::is_video(p) {
                    continue;
                }
                let Some((w, h)) = size(p) else { continue };
                if !crate::formats::fits(w, h) {
                    findings::report("image-too-large", || {
                        format!("{} is {w}x{h}: not decoded, not drawn", p.display())
                    });
                    continue;
                }
                if let Some(Err(why)) = decode.map(|d| d(p)) {
                    findings::report("image-undecodable", || format!("{}: {why}", p.display()));
                    continue;
                }
                if w.max(h) > SMALL_GPU_SIDE {
                    findings::report("image-scaled-on-small-gpus", || {
                        format!(
                            "{} is {w}x{h}: over {SMALL_GPU_SIDE} a side, a GPU that allows no more draws it scaled down",
                            p.display()
                        )
                    });
                }
            }
        });
        found
    }
}

/// An image's pixels decoded (as far as this crate decodes: the formats
/// the game reads, without animation frames): its size, or why not.
pub fn decode_image(p: &Path) -> Result<(u32, u32), String> {
    let b = crate::read_media(p).map_err(|e| e.to_string())?;
    if b.starts_with(b"DDS ") {
        return (crate::formats::dds::decode(&b))
            .map(|(w, h, _)| (w, h))
            .ok_or_else(|| "not a DDS image the game decodes".into());
    }
    if let Some((w, h, _)) = crate::formats::cim::decode(&b) {
        return Ok((w, h));
    }
    let guessed = image::ImageReader::new(std::io::Cursor::new(&b))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let decoded = match guessed.format() {
        Some(_) => guessed.decode(),
        // TGA has no signature
        None => image::ImageReader::with_format(std::io::Cursor::new(&b), image::ImageFormat::Tga)
            .decode(),
    };
    decoded
        .map(|i| (i.width(), i.height()))
        .map_err(|e| e.to_string())
}

/// Findings that say the same of a file wherever they are raised: one is
/// kept (the first place).
const ONCE_A_FILE: [&str; 6] = [
    "path-outside-skins",
    "font-unreadable",
    "font-too-large",
    "image-missing",
    "video-needs-ffmpeg",
    "json-repaired",
];

/// `found` without repeats, sorted by file and line: a finding seen with
/// several sets of options is one, with the options of each (none when
/// it was seen with the defaults).
fn merge(found: Vec<Finding>) -> Vec<Finding> {
    type Key = (
        &'static str,
        Option<PathBuf>,
        Option<u32>,
        Option<String>,
        String,
    );
    let key = |f: &Finding| -> Key {
        match ONCE_A_FILE.contains(&f.code) {
            true => (f.code, None, None, None, f.message.clone()),
            false => (
                f.code,
                f.file.clone(),
                f.line,
                f.at.clone(),
                f.message.clone(),
            ),
        }
    };
    let mut out: Vec<Finding> = Vec::new();
    let mut at: HashMap<Key, usize> = HashMap::new();
    for f in found {
        match at.get(&key(&f)) {
            Some(&i) => {
                let kept = &mut out[i];
                if f.options.is_empty() || kept.options.is_empty() {
                    kept.options.clear();
                } else {
                    for set in f.options {
                        if !kept.options.contains(&set) {
                            kept.options.push(set);
                        }
                    }
                }
            }
            None => {
                at.insert(key(&f), out.len());
                out.push(f);
            }
        }
    }
    out.sort_by(|a, b| (&a.file, a.line).cmp(&(&b.file, b.line)));
    out
}

/// A skin's model, the same whatever order its maps keep.
#[cfg(any(test, feature = "testkit"))]
fn canonical(mut skin: Skin) -> String {
    let offsets: BTreeMap<_, _> = std::mem::take(&mut skin.offsets).into_iter().collect();
    let on: std::collections::BTreeSet<_> =
        std::mem::take(&mut skin.options_on).into_iter().collect();
    let mut fonts = Vec::new();
    for f in &mut skin.fonts {
        let glyphs: BTreeMap<_, _> = std::mem::take(&mut f.glyphs).into_iter().collect();
        let metrics: BTreeMap<_, _> = std::mem::take(&mut f.metrics).into_iter().collect();
        fonts.push(format!("{glyphs:?} {metrics:?}"));
    }
    skin.note = None;
    format!("{skin:?}\n{offsets:?}\n{on:?}\n{fonts:?}")
}

/// (`testkit`) Skin file `path` loads to the same model, or fails the
/// same, as the game loads it and as a check does (with its defaults).
#[cfg(any(test, feature = "testkit"))]
pub fn same_when_checked(
    path: &Path,
    root: &Path,
    state: &dyn SkinState,
    size: &dyn Fn(&Path) -> Option<(u32, u32)>,
) {
    let user = UserSettings::default();
    let load = || crate::load_file(path, root, &user, &|_| None, Some(state), size);
    let game = load().map(canonical);
    let (checked, _) = findings::collect(|| load().map(canonical));
    assert_eq!(game, checked, "{}", path.display());
}
