//! `check`'s command line, the same in the game (`vibebms skin check`)
//! and in the crate's own program (`vibebms-skin check`): which files,
//! how, and the report as text or JSON.

use super::{check_file, CheckOptions, Report, Sweep, ALL_MAX, FILE_TIME, LIST_DEPTH};
use crate::findings::Severity;
use crate::SkinState;
use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The options, after `check`.
pub const OPTIONS: &str = "\
  <file|dir>...               skin files (.lr2skin, .csv, .json, .luaskin), or folders of them
  --json                      the report as one JSON document (docs/SKINS.md, \"Checking a skin\")
  --skins-root <dir>          the skins folder the skins read their files from (default: the
                              game's when they are in it, else an ancestor LR2files/Theme, skins
                              or skin, else the folder above the LR2 theme they name, else the
                              folder named (or above it, when it is a skin's) or their own)
  --option <name>=<choice>    a custom option's choice (again for more)
  --each-option               load each choice of each option, the others at their defaults
                              (the default)
  --all-options[=<max>]       load every combination of choices, when there are at most <max>
                              (default 256; else each choice)
  --defaults                  load with the defaults only
  --max-loads <n>             load a file at most n times (default 256)
  --time-limit <seconds>      the time a file's loads may take (default 60)
  --total-time-limit <secs>   the time the whole check may take (default 600)
  --deny warnings             warnings fail the check too
  --quiet                     leave infos out
  --no-decode                 do not decode the images (sizes are still read)
  --                          what follows is files and folders

exit status: 0 no errors, 1 errors (or warnings with --deny warnings), 2 a wrong command line,
an argument that cannot be read, nothing to check, or the check could not be finished";

/// The time a whole check may take by default.
pub const RUN_TIME: Duration = Duration::from_secs(600);

/// What a front end gives the check: the state skins read, how videos
/// are measured and images decoded, and where the game's files are.
pub struct Tools<'a> {
    /// The program's name and subcommand, for messages (`vibebms skin
    /// check`).
    pub program: &'a str,
    pub state: &'a dyn SkinState,
    pub video_size: &'a dyn Fn(&Path) -> Option<(u32, u32)>,
    pub decode: super::Decode<'a>,
    /// The game's skins folder: the skins folder of a skin in it.
    pub skins_root: Option<PathBuf>,
    /// Built-in skins (`<builtin>/…`) can be read.
    pub builtin: bool,
}

/// The command line after `check`.
#[derive(Debug, PartialEq)]
pub struct Args {
    pub paths: Vec<PathBuf>,
    pub json: bool,
    pub skins_root: Option<PathBuf>,
    pub options: Vec<(String, String)>,
    pub sweep: Sweep,
    pub max_loads: usize,
    pub time_limit: Duration,
    pub total_time_limit: Duration,
    pub deny_warnings: bool,
    pub quiet: bool,
    pub decode: bool,
    pub help: bool,
}

impl Args {
    pub fn parse(args: &[String]) -> Result<Args, String> {
        let mut a = Args {
            paths: Vec::new(),
            json: false,
            skins_root: None,
            options: Vec::new(),
            sweep: Sweep::EachChoice,
            max_loads: ALL_MAX,
            time_limit: FILE_TIME,
            total_time_limit: RUN_TIME,
            deny_warnings: false,
            quiet: false,
            decode: true,
            help: false,
        };
        let mut sweeps = 0;
        let mut it = args.iter().peekable();
        let mut files_only = false;
        while let Some(arg) = it.next() {
            if files_only || !arg.starts_with('-') || arg == "-" {
                a.paths.push(PathBuf::from(arg));
                continue;
            }
            let (name, inline) = match arg.split_once('=') {
                Some((n, v)) if n.starts_with("--") => (n, Some(v.to_string())),
                _ => (arg.as_str(), None),
            };
            let mut value = || match inline.clone() {
                Some(v) => Ok(v),
                // (an option is no value: `--skins-root --json` lacks one)
                None => match it.next_if(|v| !v.starts_with("--")) {
                    Some(v) => Ok(v.clone()),
                    None => Err(format!("{name} needs a value")),
                },
            };
            let flag = |a: &mut bool| match &inline {
                Some(v) => Err(format!("{name} takes no value ({name}={v})")),
                None => {
                    *a = true;
                    Ok(())
                }
            };
            let number = |v: String| match v.parse::<u64>() {
                Ok(n) if n > 0 => Ok(n),
                _ => Err(format!("{name} {v}: a whole number, 1 or more")),
            };
            match name {
                "--" if inline.is_none() => files_only = true,
                "-h" | "--help" => flag(&mut a.help)?,
                "--json" => flag(&mut a.json)?,
                "--quiet" | "-q" => flag(&mut a.quiet)?,
                "--no-decode" => {
                    let mut off = false;
                    flag(&mut off)?;
                    a.decode = false;
                }
                "--skins-root" => a.skins_root = Some(PathBuf::from(value()?)),
                "--option" => {
                    let v = value()?;
                    let (n, c) = (v.split_once('='))
                        .ok_or_else(|| format!("--option {v}: <name>=<choice>"))?;
                    a.options.push((n.trim().to_string(), c.trim().to_string()));
                }
                "--deny" => match value()?.as_str() {
                    "warnings" => a.deny_warnings = true,
                    v => return Err(format!("--deny {v}: only `warnings`")),
                },
                "--max-loads" => a.max_loads = number(value()?)? as usize,
                "--time-limit" => a.time_limit = Duration::from_secs(number(value()?)?),
                "--total-time-limit" => a.total_time_limit = Duration::from_secs(number(value()?)?),
                "--each-option" | "--defaults" => {
                    let mut set = false;
                    flag(&mut set)?;
                    a.sweep = match name {
                        "--defaults" => Sweep::Defaults,
                        _ => Sweep::EachChoice,
                    };
                    sweeps += 1;
                }
                "--all-options" => {
                    let max = match &inline {
                        Some(v) => number(v.clone())? as usize,
                        None => ALL_MAX,
                    };
                    // (`--all-options 300` would check a file named 300)
                    let digits = |n: &&&String| n.bytes().all(|b| b.is_ascii_digit());
                    if let Some(n) = it.peek().filter(digits).filter(|_| inline.is_none()) {
                        return Err(format!("--all-options {n}: write --all-options={n}"));
                    }
                    a.sweep = Sweep::All { max };
                    sweeps += 1;
                }
                n => return Err(format!("unknown option {n}")),
            }
        }
        if sweeps > 1 {
            return Err("one of --each-option, --all-options, --defaults".into());
        }
        if a.paths.is_empty() && !a.help {
            return Err("which skin files or folders?".into());
        }
        Ok(a)
    }
}

/// How deep a folder named is looked into: past the skin list's depth,
/// so that what it does not show is said.
const WALK_DEPTH: usize = LIST_DEPTH + 2;

/// The skin files of folder `dir`: what the game's skin list would show
/// and what it would not (deeper, or not saying what it is), for
/// `not-listed`; not the parts of skins (a JSON file with no `type`, a
/// `.csv` an LR2 skin includes). Each folder is listed once, however
/// links lead back to it.
pub(super) fn skin_files(dir: &Path, root: &dyn Fn(&Path) -> PathBuf) -> Vec<PathBuf> {
    fn walk(d: &Path, depth: usize, seen: &mut HashSet<PathBuf>, out: &mut Vec<PathBuf>) {
        let real = std::fs::canonicalize(d).unwrap_or_else(|_| d.to_path_buf());
        if depth > WALK_DEPTH || !seen.insert(real) {
            return;
        }
        for e in crate::fs::read_dir(d).unwrap_or_default() {
            if e.is_dir {
                walk(&e.path, depth + 1, seen, out);
            } else if matches!(
                crate::fs::ext_lower(&e.path).as_str(),
                "lr2skin" | "json" | "luaskin"
            ) {
                out.push(e.path);
            }
        }
    }
    let mut files = Vec::new();
    walk(dir, 0, &mut HashSet::new(), &mut files);
    files.sort();
    // a JSON file that reads, with no type, is a part of a skin
    files.retain(|p| {
        let root = root(p);
        crate::fs::ext_lower(p) != "json"
            || crate::header(p, &root).is_some()
            || crate::beatoraja::size(p, &root).is_none()
    });
    files
}

/// `dir` holds a skin itself (one within two folders of it) rather than
/// skins: its own skins folder is the one above it.
fn holds_a_skin(dir: &Path) -> bool {
    let skin = |p: &Path| {
        matches!(
            crate::fs::ext_lower(p).as_str(),
            "lr2skin" | "json" | "luaskin"
        )
    };
    let entries = crate::fs::read_dir(dir).unwrap_or_default();
    entries.iter().any(|e| !e.is_dir && skin(&e.path))
        || (entries.iter().filter(|e| e.is_dir)).any(|e| {
            (crate::fs::read_dir(&e.path).unwrap_or_default())
                .iter()
                .any(|f| !f.is_dir && skin(&f.path))
        })
}

/// The skins folder of a skin file named on its own, as `check` finds
/// it: `game`'s (the game's skins folder) when the file is in it, else
/// [`super::skins_root_of`] (`vibebms skin render` finds it so too).
pub fn file_skins_root(file: &Path, game: Option<&Path>) -> PathBuf {
    (game.and_then(|r| below(file, r))).unwrap_or_else(|| super::skins_root_of(file))
}

/// `root` as `file` names its folders, when `file` is below it once
/// links are followed (`./skins/x` below `/home/me/vibe/skins`).
pub(super) fn below(file: &Path, root: &Path) -> Option<PathBuf> {
    let real = |p: &Path| std::fs::canonicalize(p).ok();
    let (f, r) = (real(file)?, real(root)?);
    let depth = f.strip_prefix(&r).ok()?.components().count();
    let named = file.ancestors().nth(depth)?;
    (real(named).as_ref() == Some(&r)).then(|| named.to_path_buf())
}

/// Run `check` with `args` (after the subcommand): the report on `out`,
/// what went wrong on `err`; the exit status.
pub fn run(
    args: &[String],
    tools: &Tools,
    out: &mut dyn Write,
    err: &mut dyn Write,
    color: bool,
) -> i32 {
    let program = tools.program;
    let a = match Args::parse(args) {
        Ok(a) => a,
        Err(e) => {
            let _ = writeln!(
                err,
                "{program}: {e}\n\nusage: {program} <file|dir>... [options]\n{OPTIONS}"
            );
            return 2;
        }
    };
    if a.help {
        let _ = writeln!(out, "usage: {program} <file|dir>... [options]\n\n{OPTIONS}");
        return 0;
    }
    let mut failed = false;
    let builtin = |p: &Path| p.starts_with(crate::fs::BUILTIN);
    // (file, the skins folder of the folder named it came from)
    let mut files: Vec<(PathBuf, Option<PathBuf>)> = Vec::new();
    let mut reports: Vec<Report> = Vec::new();
    let root_of = |p: &Path, folder_root: Option<&Path>| -> PathBuf {
        if let Some(r) = &a.skins_root {
            return r.clone();
        }
        if let Some(r) = tools.skins_root.as_deref().and_then(|r| below(p, r)) {
            return r;
        }
        if p.starts_with(crate::fs::BUILTIN) {
            return super::skins_root_of(p);
        }
        let named = super::named_root(p).or_else(|| super::theme_root(p));
        match (named, folder_root) {
            (Some(r), _) => r,
            (None, Some(d)) => d.to_path_buf(),
            (None, None) => super::skins_root_of(p),
        }
    };
    for p in &a.paths {
        // (a built-in file is not looked for where it cannot be read)
        if builtin(p) && !tools.builtin {
            reports.push(builtin_report(p, program));
        } else if crate::fs::is_dir(p) {
            // (a skin's own folder is in the skins folder above it)
            let folder_root = match holds_a_skin(p) {
                true => p.parent().unwrap_or(p).to_path_buf(),
                false => p.clone(),
            };
            let found = skin_files(p, &|f: &Path| root_of(f, Some(&folder_root)));
            if found.is_empty() {
                let _ = writeln!(err, "{program}: {}: no skin files in it", p.display());
            }
            files.extend(found.into_iter().map(|f| (f, Some(folder_root.clone()))));
        } else if crate::fs::is_there(p) {
            files.push((p.clone(), None));
        } else {
            let _ = writeln!(err, "{program}: {}: no such file or folder", p.display());
            failed = true;
        }
    }
    if files.is_empty() && reports.is_empty() {
        let _ = writeln!(err, "{program}: nothing to check");
        return 2;
    }
    let decode = |p: &Path| (tools.decode)(p);
    let started = web_time::Instant::now();
    let mut unchecked = 0;
    for (i, (f, folder)) in files.iter().enumerate() {
        let spent = started.elapsed();
        if spent >= a.total_time_limit {
            unchecked = files.len() - i;
            break;
        }
        if spent > Duration::from_secs(5) {
            let _ = writeln!(
                err,
                "checking {} ({} of {})",
                f.display(),
                i + 1,
                files.len()
            );
        }
        let root = root_of(f, folder.as_deref());
        if builtin(&root) && !tools.builtin {
            reports.push(builtin_report(f, program));
            continue;
        }
        let o = CheckOptions {
            skins_root: Some(root),
            options: a.options.clone(),
            sweep: a.sweep,
            max_loads: a.max_loads,
            time_limit: a.time_limit.min(a.total_time_limit - spent),
            state: tools.state,
            video_size: tools.video_size,
            decode: a.decode.then_some(&decode as super::Decode),
            frame_times_ms: vec![0, 1000, 5000],
        };
        // (what the loaders do not catch takes this file, not the check)
        let checked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check_file(f, &o)));
        reports.push(checked.unwrap_or_else(|_| panic_report(f, &o)));
    }
    if unchecked > 0 {
        let _ = writeln!(
            err,
            "{program}: {unchecked} of {} files not checked: the check took the {} s it may \
             (--total-time-limit)",
            files.len(),
            a.total_time_limit.as_secs()
        );
        failed = true;
    }
    for e in unknown_options(&a.options, &reports) {
        let _ = writeln!(err, "{program}: {e}");
        failed = true;
    }
    let count = |s: Severity| reports.iter().map(|r| r.count(s)).sum::<usize>();
    let (errors, warnings, infos) = (
        count(Severity::Error),
        count(Severity::Warning),
        count(Severity::Info),
    );
    let written = if a.json {
        let doc = serde_json::json!({
            "version": 2,
            "files": reports.iter().map(Report::to_json).collect::<Vec<_>>(),
            "errors": errors,
            "warnings": warnings,
            "infos": infos,
        });
        serde_json::to_string_pretty(&doc)
            .map_err(std::io::Error::other)
            .and_then(|s| writeln!(out, "{s}"))
    } else {
        human(&reports, out, color, a.quiet, (errors, warnings, infos))
    };
    if let Err(e) = written {
        let _ = writeln!(err, "{program}: {e}");
        return 2;
    }
    if failed {
        2
    } else if errors > 0 || (a.deny_warnings && warnings > 0) {
        1
    } else {
        0
    }
}

/// What is wrong with the options given (`--option`), against the
/// options of the skins checked: a name none has, a choice one with
/// that name does not have.
fn unknown_options(given: &[(String, String)], reports: &[Report]) -> Vec<String> {
    let mut bad = Vec::new();
    for (name, choice) in given {
        let with: Vec<&crate::CustomOption> = (reports.iter())
            .flat_map(|r| &r.custom_options)
            .filter(|o| o.name == *name)
            .collect();
        if with.is_empty() {
            bad.push(format!(
                "--option {name}={choice}: no skin checked has an option {name:?}"
            ));
        } else if let Some(o) = with.iter().find(|o| !o.labels.contains(choice)) {
            bad.push(format!(
                "--option {name}={choice}: {name:?} has no choice {choice:?} (its choices: {})",
                o.labels.join(", ")
            ));
        }
    }
    bad
}

/// The report as text, each skins folder said before the files checked
/// with it, and a line of counts.
fn human(
    reports: &[Report],
    out: &mut dyn Write,
    color: bool,
    quiet: bool,
    (errors, warnings, infos): (usize, usize, usize),
) -> std::io::Result<()> {
    let mut root: Option<&Path> = None;
    for r in reports {
        if root != Some(&r.skins_root) {
            let shown = super::plain(&r.skins_root.display().to_string());
            writeln!(out, "skins folder: {shown}")?;
            root = Some(&r.skins_root);
        }
        r.write_human(out, color, quiet)?;
    }
    let n = |k: usize, one: &str, many: &str| format!("{k} {}", if k == 1 { one } else { many });
    let mut counts = vec![
        n(errors, "error", "errors"),
        n(warnings, "warning", "warnings"),
    ];
    if !quiet {
        counts.push(n(infos, "info", "infos"));
    }
    writeln!(
        out,
        "{} in {}",
        counts.join(", "),
        n(reports.len(), "file", "files")
    )
}

/// A report of one finding of `code` in `p`.
fn one_finding(p: &Path, root: PathBuf, code: &'static str, message: String) -> Report {
    let ((), findings) =
        crate::findings::collect(|| crate::findings::report_in(code, Some(p), None, || message));
    Report {
        file: p.to_path_buf(),
        skins_root: root,
        kind: None,
        custom_options: Vec::new(),
        findings,
    }
}

/// The report on a built-in skin where those cannot be read.
fn builtin_report(p: &Path, program: &str) -> Report {
    let message = format!("a built-in skin: {program} cannot read it (vibebms skin check can)");
    one_finding(p, super::skins_root_of(p), "builtin-path", message)
}

/// The report on a file whose check stopped on a panic.
pub(super) fn panic_report(p: &Path, o: &CheckOptions) -> Report {
    let root = o
        .skins_root
        .clone()
        .unwrap_or_else(|| super::skins_root_of(p));
    let message = "the check of the file failed (its loads are not checked)".to_string();
    one_finding(p, root, "reader-panic", message)
}
