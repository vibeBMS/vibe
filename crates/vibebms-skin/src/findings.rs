//! What a check of a skin finds ([`crate::check`]): the loaders say what
//! they drop, repair or refuse here as well as in the log, while a
//! [`collect`] runs on the thread. Outside one, as always in the game, a
//! report costs a look at a thread-local and nothing is recorded: the
//! loaders do what they did.

use std::cell::RefCell;
use std::path::{Path, PathBuf};

/// How much a finding matters. An error is something the game does not
/// show or refuses; a warning, something it shows otherwise than the
/// skin says; an info, something to know.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Info,
    Warning,
    Error,
}

impl Severity {
    pub fn name(self) -> &'static str {
        match self {
            Severity::Info => "info",
            Severity::Warning => "warning",
            Severity::Error => "error",
        }
    }
}

/// A finding's code: its name (stable, documented in docs/SKINS.md),
/// severity and what it says.
pub struct Code {
    pub code: &'static str,
    pub severity: Severity,
    pub what: &'static str,
}

const fn code(code: &'static str, severity: Severity, what: &'static str) -> Code {
    Code {
        code,
        severity,
        what,
    }
}

use Severity::{Error, Info, Warning};

/// Every finding there is.
pub const CODES: &[Code] = &[
    // the skin file
    code("file-unreadable", Error, "the skin file cannot be read"),
    code("json-invalid", Error, "the JSON skin cannot be parsed"),
    code(
        "json-repaired",
        Info,
        "the JSON skin parses once commas or braces are repaired, as beatoraja reads it",
    ),
    code("reader-panic", Error, "the skin reader failed on the file"),
    code(
        "no-drawable-objects",
        Error,
        "the skin has nothing to draw: the game shows the built-in skin",
    ),
    code("load-failed", Error, "the skin is not loaded"),
    code(
        "custom-option-combo-fails",
        Error,
        "the skin loads with its defaults, not with these options",
    ),
    code(
        "not-listed",
        Warning,
        "the game's skin list does not show the file",
    ),
    code(
        "builtin-path",
        Error,
        "a built-in skin, which only the game can read",
    ),
    // files the skin names
    code(
        "path-outside-skins",
        Error,
        "a file outside the skins folder, which is not read",
    ),
    code(
        "image-missing",
        Error,
        "an image that is not there or cannot be read: what draws from it is dropped",
    ),
    code(
        "image-undecodable",
        Error,
        "an image that is there but is not decoded: not drawn",
    ),
    code(
        "image-too-large",
        Error,
        "an image larger than the game decodes (16384 a side, 64 Mpx)",
    ),
    code(
        "image-scaled-on-small-gpus",
        Info,
        "an image over 2048 a side, drawn scaled down where the GPU allows no more",
    ),
    code(
        "image-unused",
        Info,
        "an image nothing draws from, with any option checked",
    ),
    code(
        "video-needs-ffmpeg",
        Info,
        "a video, which is drawn only where ffmpeg is installed",
    ),
    code(
        "font-unreadable",
        Error,
        "a font that is not there or cannot be read: its text is drawn with the built-in font",
    ),
    code(
        "font-too-large",
        Error,
        "a font file over 64 MiB, which is not read",
    ),
    code(
        "include-missing",
        Error,
        "an included file that is not there or cannot be read",
    ),
    code(
        "include-limit",
        Error,
        "more included than a load may read (16 MiB in all, 8 levels deep)",
    ),
    code(
        "frame-limit",
        Error,
        "more animation frames than a skin may have",
    ),
    // LR2
    code(
        "lr2-unsupported-command",
        Warning,
        "a command that is no LR2 command vibeBMS knows (a typo?)",
    ),
    code("lr2-ignored-command", Info, "an LR2 command vibeBMS leaves out"),
    code(
        "lr2-bar-graph-type",
        Info,
        "a #SRC_BAR_GRAPH type that is not drawn (type 1, the DJ levels)",
    ),
    code(
        "lr2-if-not-number",
        Warning,
        "an #IF condition that is no number, so false",
    ),
    code("lr2-unclosed-if", Warning, "an #IF without its #ENDIF"),
    code(
        "field-not-number",
        Warning,
        "a number field with other characters, which are dropped",
    ),
    code(
        "dst-without-src",
        Warning,
        "a #DST line with no object before it",
    ),
    code(
        "number-too-few-frames",
        Warning,
        "a number with fewer than 10 digit images: not drawn",
    ),
    code(
        "lane-out-of-mode",
        Info,
        "a lane or judge the skin's mode does not have",
    ),
    code(
        "resolution-guessed",
        Info,
        "no #RESOLUTION: the size is guessed from the layout",
    ),
    // beatoraja
    code(
        "unsupported-object",
        Warning,
        "a destination whose id names nothing the game draws",
    ),
    // scripts
    code("lua-error", Error, "a Lua script that fails to load or run"),
    code(
        "lua-runtime-error",
        Error,
        "a script value that fails when it runs",
    ),
    code(
        "lua-time-limit",
        Error,
        "a Lua script that runs out of time",
    ),
    code(
        "lua-memory-limit",
        Error,
        "a Lua script that runs out of memory",
    ),
    code(
        "lua-scripts-stopped",
        Error,
        "scripts stopped for taking too long frame after frame",
    ),
    code(
        "lua-custom-event",
        Warning,
        "a custom event's action that fails",
    ),
    // the model
    code(
        "dst-offscreen",
        Warning,
        "an object that is outside the screen at every key",
    ),
    code(
        "dst-zero-size",
        Info,
        "an object of no width or height at every key",
    ),
    code(
        "src-outside-image",
        Warning,
        "a source rectangle wholly outside its image: nothing of it is drawn",
    ),
    code(
        "src-past-image-edge",
        Info,
        "a source rectangle reaching past its image's edge",
    ),
    code(
        "src-grid-uneven",
        Info,
        "a source grid whose cells are not whole pixels",
    ),
    code(
        "option-undeclared",
        Warning,
        "a custom option (900-999) the skin does not declare: always off",
    ),
    code(
        "blend-unknown",
        Info,
        "a blend mode with no meaning, drawn as alpha",
    ),
    code(
        "sweep-capped",
        Info,
        "more option sets than a check loads (--max-loads): each choice, or the first ones, loaded",
    ),
    code(
        "check-time-limit",
        Info,
        "the file's loads took the time a check gives it (--time-limit): the option sets left are not loaded",
    ),
];

/// The code named `name`.
pub fn code_of(name: &str) -> Option<&'static Code> {
    CODES.iter().find(|c| c.code == name)
}

/// One thing a check found.
#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    pub severity: Severity,
    pub code: &'static str,
    pub message: String,
    /// The file it is in (the skin file, or one it includes).
    pub file: Option<PathBuf>,
    /// The line (LR2 skins).
    pub line: Option<u32>,
    /// Where in the file otherwise (`destination[12]`), or what.
    pub at: Option<String>,
    /// The sets of custom option choices it was seen with, each the
    /// choices (name, choice) set apart from the defaults: none when it
    /// was seen with the defaults.
    pub options: Vec<Vec<(String, String)>>,
}

#[derive(Default)]
struct Sink {
    found: Vec<Finding>,
    file: Option<PathBuf>,
    line: Option<u32>,
    at: Option<String>,
    /// What the caches hold is read again ([`fresh`]).
    fresh: bool,
}

thread_local! {
    static SINK: RefCell<Option<Sink>> = const { RefCell::new(None) };
}

/// Run `f` with findings collected on this thread: its result and what
/// was found while it ran.
pub fn collect<R>(f: impl FnOnce() -> R) -> (R, Vec<Finding>) {
    /// The collector of an outer `collect`, put back however `f` ends.
    struct Outer(Option<Option<Sink>>);
    impl Drop for Outer {
        fn drop(&mut self) {
            if let Some(s) = self.0.take() {
                SINK.with(|c| *c.borrow_mut() = s);
            }
        }
    }
    let outer = Outer(Some(SINK.with(|c| c.replace(Some(Sink::default())))));
    let r = f();
    let found = SINK.with(|c| c.borrow_mut().take().map(|s| s.found).unwrap_or_default());
    drop(outer);
    (r, found)
}

/// Run `f` with the readers' caches passed by (a skin's header, read
/// once a version of its file): what reading finds is said as it reads.
pub fn fresh<T>(f: impl FnOnce() -> T) -> T {
    let set = |on: bool| {
        SINK.with(|c| {
            if let Some(s) = c.borrow_mut().as_mut() {
                s.fresh = on;
            }
        })
    };
    struct Off<F: Fn(bool)>(F);
    impl<F: Fn(bool)> Drop for Off<F> {
        fn drop(&mut self) {
            (self.0)(false)
        }
    }
    set(true);
    let _off = Off(set);
    f()
}

/// The caches are passed by now ([`fresh`]).
pub fn reading_fresh() -> bool {
    SINK.with(|c| c.borrow().as_ref().is_some_and(|s| s.fresh))
}

/// Findings are being collected on this thread.
pub fn active() -> bool {
    SINK.with(|c| c.borrow().is_some())
}

/// The file findings are raised in now ([`here`]).
pub fn current_file() -> Option<PathBuf> {
    SINK.with(|c| c.borrow().as_ref().and_then(|s| s.file.clone()))
}

/// Where the findings raised while it lives are: `file`, `line`, `at`
/// (each `None` keeps what an outer one says).
#[must_use]
pub struct Here(Option<(Option<PathBuf>, Option<u32>, Option<String>)>);

/// The findings raised until the result is dropped are in `file`, at
/// `line` / `at`.
pub fn here(file: Option<&Path>, line: Option<u32>, at: Option<&str>) -> Here {
    let set = |s: &mut Sink| {
        let before = (s.file.clone(), s.line, s.at.clone());
        if let Some(f) = file {
            s.file = Some(f.to_path_buf());
            s.line = None;
            s.at = None;
        }
        s.line = line.or(s.line);
        s.at = at.map(String::from).or(s.at.take());
        before
    };
    Here(SINK.with(|c| c.borrow_mut().as_mut().map(set)))
}

impl Drop for Here {
    fn drop(&mut self) {
        if let Some((file, line, at)) = self.0.take() {
            SINK.with(|c| {
                if let Some(s) = c.borrow_mut().as_mut() {
                    (s.file, s.line, s.at) = (file, line, at);
                }
            });
        }
    }
}

/// Record finding `code` (one of [`CODES`]) where [`here`] says, its
/// message made only while collecting.
pub fn report(code: &'static str, message: impl FnOnce() -> String) {
    report_in(code, None, None, message)
}

/// [`report`] in `file` at `line` (`None`: where [`here`] says).
pub fn report_in(
    code: &'static str,
    file: Option<&Path>,
    line: Option<u32>,
    message: impl FnOnce() -> String,
) {
    if !active() {
        return;
    }
    let severity = code_of(code).map_or_else(
        || {
            debug_assert!(false, "finding {code} is not in CODES");
            Severity::Error
        },
        |c| c.severity,
    );
    let message = message();
    SINK.with(|c| {
        if let Some(s) = c.borrow_mut().as_mut() {
            let (here_file, here_line) = match file {
                Some(f) => (Some(f.to_path_buf()), line),
                None => (s.file.clone(), line.or(s.line)),
            };
            s.found.push(Finding {
                severity,
                code,
                message,
                file: here_file,
                line: here_line,
                at: file.is_none().then(|| s.at.clone()).flatten(),
                options: Vec::new(),
            });
        }
    });
}

/// The findings of `found` with this `code`.
pub fn with_code<'a>(found: &'a [Finding], code: &'a str) -> impl Iterator<Item = &'a Finding> {
    found.iter().filter(move |f| f.code == code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_recorded_outside_a_collect() {
        assert!(!active());
        let mut made = false;
        report("image-missing", || {
            made = true;
            String::new()
        });
        assert!(!made);
        let ((), found) = collect(|| {
            assert!(active());
            let _h = here(Some(Path::new("a.lr2skin")), Some(3), None);
            report("image-missing", || "x".into());
            {
                let _h = here(Some(Path::new("b.csv")), Some(7), None);
                report("dst-without-src", || "y".into());
            }
            let _h = here(None, None, Some("destination[2]"));
            report("lr2-unclosed-if", || "z".into());
        });
        assert!(!active());
        let at: Vec<_> = found
            .iter()
            .map(|f| {
                let file = f.file.as_ref().unwrap().to_string_lossy().into_owned();
                (f.code, f.severity, file, f.line, f.at.clone())
            })
            .collect();
        assert_eq!(
            at,
            [
                ("image-missing", Error, "a.lr2skin".into(), Some(3), None),
                ("dst-without-src", Warning, "b.csv".into(), Some(7), None),
                (
                    "lr2-unclosed-if",
                    Warning,
                    "a.lr2skin".into(),
                    Some(3),
                    Some("destination[2]".into())
                ),
            ]
        );
    }

    #[test]
    fn a_collect_inside_another_keeps_its_own() {
        let ((), outer) = collect(|| {
            report("image-missing", String::new);
            let ((), inner) = collect(|| report("frame-limit", String::new));
            assert_eq!(inner.len(), 1);
            report("include-limit", String::new);
        });
        let codes: Vec<_> = outer.iter().map(|f| f.code).collect();
        assert_eq!(codes, ["image-missing", "include-limit"]);
    }

    #[test]
    fn codes_are_unique_and_kebab_case() {
        let mut seen = std::collections::HashSet::new();
        for c in CODES {
            assert!(seen.insert(c.code), "{}", c.code);
            assert!(c
                .code
                .chars()
                .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-'));
        }
    }
}
