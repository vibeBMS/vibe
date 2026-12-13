//! `vibebms skin check`: the skin crate's check with what the game has
//! that it has not: its built-in skins, its video decoder, its image
//! decoder, and the state a skin previewed in the skin select sees.

use crate::scene::skinselect::PreviewState;
use std::io::IsTerminal;
use std::path::Path;
use vibebms_skin::check::cli;

pub fn run(paths: &crate::paths::Paths, args: &[String]) -> i32 {
    let decode = |p: &Path| {
        crate::gfx::load_picture(p, &|_| {})
            .map(|pic| (pic.w, pic.h))
            .ok_or_else(|| "the game's image decoder does not read it".to_string())
    };
    let tools = cli::Tools {
        program: "vibebms skin check",
        state: &PreviewState,
        video_size: &crate::gfx::video::size,
        decode: &decode,
        skins_root: Some(paths.skins.clone()),
        builtin: true,
    };
    let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
    cli::run(
        args,
        &tools,
        &mut std::io::stdout().lock(),
        &mut std::io::stderr().lock(),
        color,
    )
}
