//! `vibebms-skin check`: a skin checked as the game loads it, without
//! the game (`cargo install --path crates/vibebms-skin`). It reads the
//! machine's files: the game's built-in skins are checked by `vibebms
//! skin check`, which also measures videos and decodes images as the
//! game does.

use std::io::IsTerminal;
use vibebms_skin::check::{self, cli};

const USAGE: &str = "usage: vibebms-skin check <file|dir>... [options]
       vibebms-skin --help

Checks skins (LR2 .lr2skin, beatoraja .json and .luaskin) as vibeBMS loads
them, and says what it does not show, or shows otherwise than written.";

fn main() {
    if vibebms_skin::TESTKIT {
        eprintln!(
            "vibebms-skin: built with the testkit: Lua skins have the tests' short time limits"
        );
    }
    let args: Result<Vec<String>, _> = std::env::args_os()
        .skip(1)
        .map(|a| a.into_string())
        .collect();
    let Ok(args) = args else {
        eprintln!("vibebms-skin: an argument is not UTF-8 text\n\n{USAGE}");
        std::process::exit(2);
    };
    let status = match args.first().map(String::as_str) {
        Some("check") => {
            let tools = cli::Tools {
                program: "vibebms-skin check",
                state: &check::Still,
                video_size: &|_| None,
                decode: &check::decode_image,
                skins_root: None,
                builtin: false,
            };
            let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
            cli::run(
                &args[1..],
                &tools,
                &mut std::io::stdout().lock(),
                &mut std::io::stderr().lock(),
                color,
            )
        }
        Some("-h" | "--help" | "help") => {
            println!("{USAGE}\n\n{}", cli::OPTIONS);
            0
        }
        Some(other) => {
            eprintln!("vibebms-skin: unknown command {other}\n\n{USAGE}");
            2
        }
        None => {
            eprintln!("{USAGE}");
            2
        }
    };
    std::process::exit(status);
}
