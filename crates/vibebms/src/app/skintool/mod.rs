//! `vibebms skin ...` (desktop): tools for skin authors. `check` loads
//! skin files as the game does and says what it does not show, or shows
//! otherwise than they say (docs/SKINS.md, "Checking a skin").

mod check;

pub const USAGE: &str = "\
usage: vibebms skin check <file|dir>... [options]   (vibebms skin check --help)";

/// `vibebms skin` with `args` (after `skin`): the exit code.
pub fn run(paths: &crate::paths::Paths, args: &[String]) -> i32 {
    match args.first().map(String::as_str) {
        Some("check") => check::run(paths, &args[1..]),
        Some("-h" | "--help") => {
            println!("{USAGE}");
            0
        }
        Some(o) => {
            eprintln!("vibebms: skin: unknown command {o:?} (check)\n\n{USAGE}");
            2
        }
        None => {
            eprintln!("{USAGE}");
            2
        }
    }
}
