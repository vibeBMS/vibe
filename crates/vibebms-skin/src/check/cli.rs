//! `check`'s command line, the same in the game (`vibebms skin check`)
//! and in the crate's own program (`vibebms-skin check`): which files,
//! how, and the report as text or JSON.

use super::{check_file, CheckOptions, Report, Sweep, ALL_MAX};
use crate::findings::Severity;
use crate::SkinState;
use std::io::Write;
use std::path::{Path, PathBuf};

/// The options, after `check`.
pub const OPTIONS: &str = "\
  <file|dir>...               skin files (.lr2skin, .csv, .json, .luaskin), or folders of them
  --json                      the report as one JSON document (docs/SKINS.md, \"Checking a skin\")
  --skins-root <dir>          the skins folder the skins read their files from (default: the
                              game's when they are in it, else their ancestor named skins,
                              else their own folder)
  --option <name>=<choice>    a custom option's choice (again for more)
  --each-option               load each choice of each option, the others at their defaults
                              (the default)
  --all-options[=<max>]       load every combination of choices, when there are at most <max>
                              (default 256; else each choice)
  --defaults                  load with the defaults only
  --deny warnings             warnings fail the check too
  --quiet                     leave infos out
  --no-decode                 do not decode the images (sizes are still read)

exit status: 0 no errors, 1 errors (or warnings with --deny warnings), 2 a wrong command line,
an argument that cannot be read, or the check failed";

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
            deny_warnings: false,
            quiet: false,
            decode: true,
            help: false,
        };
        let mut sweeps = 0;
        let mut it = args.iter();
        while let Some(arg) = it.next() {
            let (name, inline) = match arg.split_once('=') {
                Some((n, v)) if n.starts_with("--") => (n, Some(v.to_string())),
                _ => (arg.as_str(), None),
            };
            let mut value = |name: &str| {
                (inline.clone())
                    .or_else(|| it.next().cloned())
                    .ok_or_else(|| format!("{name} needs a value"))
            };
            match name {
                "-h" | "--help" => a.help = true,
                "--json" => a.json = true,
                "--quiet" | "-q" => a.quiet = true,
                "--no-decode" => a.decode = false,
                "--skins-root" => a.skins_root = Some(PathBuf::from(value(name)?)),
                "--option" => {
                    let v = value(name)?;
                    let (n, c) = (v.split_once('='))
                        .ok_or_else(|| format!("--option {v}: <name>=<choice>"))?;
                    a.options.push((n.trim().to_string(), c.trim().to_string()));
                }
                "--deny" => match value(name)?.as_str() {
                    "warnings" => a.deny_warnings = true,
                    v => return Err(format!("--deny {v}: only `warnings`")),
                },
                "--each-option" => {
                    a.sweep = Sweep::EachChoice;
                    sweeps += 1;
                }
                "--defaults" => {
                    a.sweep = Sweep::Defaults;
                    sweeps += 1;
                }
                "--all-options" => {
                    let max = match &inline {
                        Some(v) => match v.parse::<usize>() {
                            Ok(n) if n > 0 => n,
                            _ => return Err(format!("--all-options={v}: a number, 1 or more")),
                        },
                        None => ALL_MAX,
                    };
                    a.sweep = Sweep::All { max };
                    sweeps += 1;
                }
                n if n.starts_with('-') && n.len() > 1 => {
                    return Err(format!("unknown option {n}"));
                }
                p => a.paths.push(PathBuf::from(p)),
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

/// The skin files of folder `dir`: what the game's skin list would show
/// and what it would not (deeper, or not saying what it is), for
/// `not-listed`; not the parts of skins (a JSON file with no `type`, a
/// `.csv` an LR2 skin includes).
fn skin_files(dir: &Path, root: &Path) -> Vec<PathBuf> {
    fn walk(d: &Path, depth: usize, out: &mut Vec<PathBuf>) {
        // (well past what the list looks into: those are said)
        if depth > 16 {
            return;
        }
        for e in crate::fs::read_dir(d).unwrap_or_default() {
            if e.is_dir {
                walk(&e.path, depth + 1, out);
            } else if matches!(
                crate::fs::ext_lower(&e.path).as_str(),
                "lr2skin" | "json" | "luaskin"
            ) {
                out.push(e.path);
            }
        }
    }
    let mut files = Vec::new();
    walk(dir, 0, &mut files);
    files.sort();
    // a JSON file that reads, with no type, is a part of a skin
    files.retain(|p| {
        crate::fs::ext_lower(p) != "json"
            || crate::header(p, root).is_some()
            || crate::beatoraja::size(p, root).is_none()
    });
    files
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
    let a = match Args::parse(args) {
        Ok(a) => a,
        Err(e) => {
            let _ = writeln!(
                err,
                "{}: {e}\n\nusage: {} <file|dir>... [options]\n{OPTIONS}",
                tools.program, tools.program
            );
            return 2;
        }
    };
    if a.help {
        let _ = writeln!(
            out,
            "usage: {} <file|dir>... [options]\n\n{OPTIONS}",
            tools.program
        );
        return 0;
    }
    let mut status_unreadable = false;
    let root_of = |p: &Path| -> PathBuf {
        (a.skins_root.clone())
            .or_else(|| tools.skins_root.clone().filter(|r| p.starts_with(r)))
            .unwrap_or_else(|| super::skins_root_of(p))
    };
    let builtin = |p: &Path| p.starts_with(crate::fs::BUILTIN);
    let mut files: Vec<PathBuf> = Vec::new();
    let mut reports: Vec<Report> = Vec::new();
    for p in &a.paths {
        // (a built-in file is not looked for where it cannot be read)
        if builtin(p) && !tools.builtin {
            reports.push(builtin_report(p, tools.program));
        } else if crate::fs::is_dir(p) {
            files.extend(skin_files(p, &root_of(p)));
        } else if crate::fs::is_there(p) {
            files.push(p.clone());
        } else {
            let _ = writeln!(
                err,
                "{}: {}: no such file or folder",
                tools.program,
                p.display()
            );
            status_unreadable = true;
        }
    }
    let decode = |p: &Path| (tools.decode)(p);
    let started = web_time::Instant::now();
    for (i, f) in files.iter().enumerate() {
        if started.elapsed() > std::time::Duration::from_secs(5) {
            let _ = writeln!(
                err,
                "checking {} ({} of {})",
                f.display(),
                i + 1,
                files.len()
            );
        }
        let root = root_of(f);
        if builtin(&root) && !tools.builtin {
            reports.push(builtin_report(f, tools.program));
            continue;
        }
        let o = CheckOptions {
            skins_root: Some(root),
            options: a.options.clone(),
            sweep: a.sweep,
            state: tools.state,
            video_size: tools.video_size,
            decode: a.decode.then_some(&decode as super::Decode),
            frame_times_ms: vec![0, 1000, 5000],
        };
        reports.push(check_file(f, &o));
    }
    let count = |s: Severity| reports.iter().map(|r| r.count(s)).sum::<usize>();
    let (errors, warnings, infos) = (
        count(Severity::Error),
        count(Severity::Warning),
        count(Severity::Info),
    );
    let written = if a.json {
        let doc = serde_json::json!({
            "version": 1,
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
        let _ = writeln!(err, "{}: {e}", tools.program);
        return 2;
    }
    if status_unreadable {
        2
    } else if errors > 0 || (a.deny_warnings && warnings > 0) {
        1
    } else {
        0
    }
}

/// The report as text, and a line of counts.
fn human(
    reports: &[Report],
    out: &mut dyn Write,
    color: bool,
    quiet: bool,
    (errors, warnings, infos): (usize, usize, usize),
) -> std::io::Result<()> {
    for r in reports {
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

/// The report on a built-in skin where those cannot be read.
fn builtin_report(p: &Path, program: &str) -> Report {
    let ((), findings) = crate::findings::collect(|| {
        crate::findings::report_in("builtin-path", Some(p), None, || {
            format!("a built-in skin: {program} cannot read it (vibebms skin check can)")
        })
    });
    Report {
        file: p.to_path_buf(),
        kind: None,
        findings,
    }
}
