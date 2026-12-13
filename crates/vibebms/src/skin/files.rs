//! The game's files ([`crate::platform::vfs`]: built-in files, songs in
//! archives, the web's files) as those skins are read from.

use crate::platform::vfs;
use std::io;
use std::path::{Path, PathBuf};
use vibebms_skin::fs::{Entry, Files};

struct VfsFiles;

impl Files for VfsFiles {
    fn read(&self, p: &Path) -> io::Result<Vec<u8>> {
        vfs::read(p)
    }
    fn read_head(&self, p: &Path, n: usize) -> io::Result<Vec<u8>> {
        vfs::read_head(p, n)
    }
    fn readable(&self, p: &Path, max: u64) -> bool {
        vfs::readable(p, max)
    }
    fn read_capped(&self, p: &Path, max: u64) -> io::Result<Vec<u8>> {
        vfs::read_capped(p, max)
    }
    fn read_dir(&self, p: &Path) -> io::Result<Vec<Entry>> {
        vfs::read_dir(p)
    }
    fn is_file(&self, p: &Path) -> bool {
        vfs::is_file(p)
    }
    fn is_dir(&self, p: &Path) -> bool {
        vfs::is_dir(p)
    }
    fn stamp(&self, p: &Path) -> (i64, i64) {
        vfs::stamp(p)
    }
    fn resolve_case(&self, p: &Path) -> PathBuf {
        vfs::resolve_case(p)
    }
    fn write(&self, p: &Path, data: &[u8]) -> io::Result<()> {
        vfs::write(p, data)
    }
    fn remove_file(&self, p: &Path) -> io::Result<()> {
        vfs::remove_file(p)
    }
}

/// Skins read the game's files from here on (at start, before anything
/// reads a skin; again does nothing).
pub fn install() {
    vibebms_skin::fs::install(&VfsFiles);
    // (the game's tests build it so)
    if vibebms_skin::TESTKIT && !cfg!(test) {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            log::warn!(
                "built with vibebms-skin's testkit: Lua skins have the tests' short time limits"
            );
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Once installed, what a skin reads is the game's: its built-in files
    /// too.
    #[test]
    fn skins_read_the_games_files() {
        let root = std::env::temp_dir().join(format!("vibebms-skinfiles-{}", std::process::id()));
        drop(crate::ctx::Ctx::for_test(root.clone()));
        let p = Path::new(vfs::BUILTIN).join("skins/default/play7.json");
        let b = vibebms_skin::fs::read(&p).unwrap();
        assert!(!b.is_empty() && b == vfs::read(&p).unwrap());
        assert_eq!(vibebms_skin::fs::resolve_case(&p), p);
        // (again: nothing changes)
        install();
        assert!(vibebms_skin::fs::read_head(&p, 1).is_ok());
        std::fs::remove_dir_all(&root).ok();
    }
}
