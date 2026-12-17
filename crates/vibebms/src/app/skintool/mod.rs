//! `vibebms skin ...` (desktop): tools for skin authors. `check` loads
//! skin files as the game does and says what it does not show, or shows
//! otherwise than they say (docs/SKINS.md, "Checking a skin"); `render`
//! draws a skin's screen into a picture with no GPU (docs/SKINS.md,
//! "Previewing a skin").

mod check;
pub mod render;
pub mod sample;
#[cfg(test)]
mod tests;

pub const USAGE: &str = "\
usage: vibebms skin check <file|dir>... [options]   (vibebms skin check --help)
       vibebms skin render <skin file> [options]   (vibebms skin render --help)";

/// `vibebms skin` with `args` (after `skin`): the exit code.
pub fn run(paths: &crate::paths::Paths, args: &[String]) -> i32 {
    match args.first().map(String::as_str) {
        Some("check") => check::run(paths, &args[1..]),
        Some("render") => render::run(paths, &args[1..]),
        Some("-h" | "--help") => {
            println!("{USAGE}");
            0
        }
        Some(o) => {
            eprintln!("vibebms: skin: unknown command {o:?} (check, render)\n\n{USAGE}");
            2
        }
        None => {
            eprintln!("{USAGE}");
            2
        }
    }
}
