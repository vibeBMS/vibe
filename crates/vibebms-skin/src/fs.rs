//! The files skins are read from. The game has one file system of its own
//! (built-in files, songs in archives, the web's in-memory tree), which it
//! installs here once at start ([`install`]); until then, or in a program
//! that installs none, files are read with `std::fs` ([`StdFiles`]).
//!
//! The free functions read through the installed [`Files`]; the path rules
//! ([`normalize`], [`within`], [`inside`]) look at no file system.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[derive(Clone, Debug)]
pub struct Entry {
    pub path: PathBuf,
    pub is_dir: bool,
}

/// Files compiled into the game (the default skins), addressed as
/// `<builtin>/...` — a name that cannot exist on any real file system.
pub const BUILTIN: &str = "<builtin>";

/// A file system skins are read from.
pub trait Files: Sync {
    /// A file's bytes.
    fn read(&self, p: &Path) -> io::Result<Vec<u8>>;
    /// The first `n` bytes of a file (all of it when shorter).
    fn read_head(&self, p: &Path, n: usize) -> io::Result<Vec<u8>>;
    /// `p` can be read whole: it has at most `max` bytes and is no device
    /// or pipe (which have no end, whatever size they state).
    fn readable(&self, p: &Path, max: u64) -> bool;
    /// `p`'s bytes, if it is [`Files::readable`] with `max`.
    fn read_capped(&self, p: &Path, max: u64) -> io::Result<Vec<u8>> {
        if !self.readable(p, max) {
            let why = format!("{}: too large, or no file", p.display());
            return Err(io::Error::new(io::ErrorKind::InvalidData, why));
        }
        self.read(p)
    }
    fn read_dir(&self, p: &Path) -> io::Result<Vec<Entry>>;
    fn is_file(&self, p: &Path) -> bool;
    fn is_dir(&self, p: &Path) -> bool;
    /// (modification time in seconds, size); (0, 0) for no file.
    fn stamp(&self, p: &Path) -> (i64, i64);
    /// `p` as it is on the file system when only the letter case differs
    /// ([`resolve_case_with`]).
    fn resolve_case(&self, p: &Path) -> PathBuf {
        resolve_case_with(p, &|q| self.is_file(q), &|q| self.is_dir(q), &|q| {
            self.read_dir(q)
        })
    }
    fn write(&self, p: &Path, data: &[u8]) -> io::Result<()>;
    fn remove_file(&self, p: &Path) -> io::Result<()>;
}

static FILES: OnceLock<&'static dyn Files> = OnceLock::new();

/// Read skins through `files` from here on. Once: a later call with the
/// same file system does nothing, one with another is a mistake.
pub fn install(files: &'static dyn Files) {
    if let Err(other) = FILES.set(files) {
        debug_assert!(
            std::ptr::addr_eq(*FILES.get().unwrap_or(&other), files),
            "skin files installed twice"
        );
    }
}

fn files() -> &'static dyn Files {
    FILES.get().copied().unwrap_or(&StdFiles)
}

pub fn read(p: &Path) -> io::Result<Vec<u8>> {
    files().read(p)
}

pub fn read_head(p: &Path, n: usize) -> io::Result<Vec<u8>> {
    files().read_head(p, n)
}

pub fn read_to_string(p: &Path) -> io::Result<String> {
    String::from_utf8(read(p)?).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// [`Files::readable`]: for the files a skin names.
pub fn readable(p: &Path, max: u64) -> bool {
    files().readable(p, max)
}

/// [`Files::read_capped`].
pub fn read_capped(p: &Path, max: u64) -> io::Result<Vec<u8>> {
    files().read_capped(p, max)
}

pub fn read_dir(p: &Path) -> io::Result<Vec<Entry>> {
    files().read_dir(p)
}

pub fn is_file(p: &Path) -> bool {
    files().is_file(p)
}

pub fn is_dir(p: &Path) -> bool {
    files().is_dir(p)
}

/// `p`, below `root` by its path, is outside it once links are followed:
/// outside the skins folder and the skin's own folder in it (which may
/// be a link to where the skin is kept). Files the machine's file system
/// does not have, built-in ones or those in archives, are not.
pub fn links_outside(p: &Path, root: &Path) -> bool {
    let real = |p: &Path| std::fs::canonicalize(p).ok();
    let (Some(file), Some(real_root)) = (real(p), real(root)) else {
        return false;
    };
    let rel = p.strip_prefix(root).ok();
    let skin_dir = (rel.filter(|r| r.components().count() > 1))
        .and_then(|r| r.components().next())
        .and_then(|c| real(&root.join(c)));
    !(file.starts_with(real_root) || skin_dir.is_some_and(|d| file.starts_with(d)))
}

/// A file is there: [`is_file`], or one the file system reads but does
/// not list (a built-in file, one in a `.dxa` or a song's archive).
pub fn is_there(p: &Path) -> bool {
    // (a device or a pipe on the machine is not read: it may not end)
    is_file(p) || (std::fs::metadata(p).is_err() && read_head(p, 1).is_ok())
}

/// [`Files::stamp`].
pub fn stamp(p: &Path) -> (i64, i64) {
    files().stamp(p)
}

/// [`Files::resolve_case`].
pub fn resolve_case(p: &Path) -> PathBuf {
    files().resolve_case(p)
}

pub fn write(p: &Path, data: &[u8]) -> io::Result<()> {
    files().write(p, data)
}

pub fn remove_file(p: &Path) -> io::Result<()> {
    files().remove_file(p)
}

/// `p` as it is on a file system (`is_file`, `is_dir`, `read_dir`) when
/// only the letter case differs (skins made on Windows name `Play\\x.png`
/// for `play/x.png`); else `p`. A `*` in the file name is kept for
/// globbing, its folder is resolved.
pub fn resolve_case_with(
    p: &Path,
    is_file: &dyn Fn(&Path) -> bool,
    is_dir: &dyn Fn(&Path) -> bool,
    read_dir: &dyn Fn(&Path) -> io::Result<Vec<Entry>>,
) -> PathBuf {
    let wild = p
        .file_name()
        .is_some_and(|n| n.to_string_lossy().contains('*'));
    if !wild && (is_file(p) || is_dir(p)) {
        return p.to_path_buf();
    }
    let (dir, last) = match (wild, p.parent(), p.file_name()) {
        (true, Some(d), Some(n)) => (d, Some(n)),
        _ => (p, None),
    };
    let mut out = PathBuf::new();
    for c in dir.components() {
        let next = out.join(c);
        if matches!(c, std::path::Component::Normal(_)) && !is_dir(&next) && !is_file(&next) {
            let want = c.as_os_str().to_string_lossy().to_lowercase();
            let found = read_dir(if out.as_os_str().is_empty() {
                Path::new(".")
            } else {
                &out
            })
            .ok()
            .and_then(|es| {
                es.into_iter().find(|e| {
                    e.path
                        .file_name()
                        .is_some_and(|n| n.to_string_lossy().to_lowercase() == want)
                })
            });
            match found {
                Some(e) => out.push(e.path.file_name().unwrap_or_default()),
                None => return p.to_path_buf(),
            }
        } else {
            out = next;
        }
    }
    match last {
        Some(n) => out.join(n),
        None => out,
    }
}

/// `p` with `.` and `..` resolved (without looking at the file system).
pub fn normalize(p: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    out
}

/// Whether Windows keeps the file name `name` for a device, whatever
/// comes after its first dot, in any case, spaces before it ignored
/// (`CON`, `nul.txt`, `Aux .bmp`, `COM1`, `LPT²`, `CONIN$`): opened
/// there, in any folder, it is the device, not a file. (BMSeeker's
/// `fs::device_name`, MIT OR Apache-2.0; the game's tests hold the two
/// to the same answers.)
pub fn device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("").trim_end_matches(' ');
    let stem = stem.to_ascii_uppercase();
    let numbered = |port: &str| {
        let mut rest = stem.strip_prefix(port).unwrap_or("").chars();
        let digit = rest.next().is_some_and(|c| "0123456789¹²³".contains(c));
        digit && rest.next().is_none()
    };
    let devices = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$", "CLOCK$"];
    devices.contains(&stem.as_str()) || numbered("COM") || numbered("LPT")
}

/// Whether a part of `rel` is a name Windows keeps for a device
/// ([`device_name`]: `CON`, `nul.wav`): opened there, in any folder, it is
/// the device that is read or written, not a file.
fn names_a_device(rel: &Path) -> bool {
    rel.components()
        .any(|c| device_name(&c.as_os_str().to_string_lossy()))
}

/// `name` (a file a chart or skin refers to) under `dir`; `None` for an
/// absolute path, a drive or network path, one that climbs out with `..`,
/// or one with a device's name in it ([`device_name`]).
pub fn inside(dir: &Path, name: &str) -> Option<PathBuf> {
    use std::path::Component;
    let name = name.replace('\\', "/");
    let rel = Path::new(&name);
    let ok = !name.starts_with('/')
        && rel
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
        && !names_a_device(rel);
    ok.then(|| dir.join(rel))
}

/// `name` (a file a skin or a sound set names, from `base`) when it is
/// below `root`: `..` is resolved without looking at the file system, and
/// a path that ends outside `root` (an absolute one, a drive or network
/// path, `..` past it) gives `None`, so that it is never opened or listed;
/// so does one with a device's name below `root` ([`device_name`]).
/// Unlike [`inside`], `..` that stays below `root` and a full path into it
/// are taken: skins name `../parts/x.png`, and scripts get full paths.
pub fn within(root: &Path, base: &Path, name: &str) -> Option<PathBuf> {
    // (strict where `normalize` is not: `..` past the start is no path)
    fn plain(p: &Path) -> Option<PathBuf> {
        use std::path::Component;
        let mut out = PathBuf::new();
        for c in p.components() {
            match c {
                Component::CurDir => {}
                Component::ParentDir => {
                    if !out.pop() {
                        return None;
                    }
                }
                c => out.push(c),
            }
        }
        Some(out)
    }
    let p = plain(&base.join(name.replace('\\', "/")))?;
    let below = p.strip_prefix(plain(root)?).ok()?;
    (!names_a_device(below)).then_some(p)
}

/// `p`'s extension in lower case ("" when it has none).
pub fn ext_lower(p: &Path) -> String {
    p.extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

/// The files of the machine (`std::fs`), a folder packed as `folder.dxa`
/// read as the folder (as LR2 skins do). It has no built-in files and no
/// archives of songs: what the game reads with it before it installs its
/// own [`Files`] would go missing, so in debug builds a built-in file read
/// with it stops the program.
pub struct StdFiles;

impl StdFiles {
    fn plain(p: &Path) {
        debug_assert!(
            !p.starts_with(BUILTIN),
            "{}: a built-in file, read before the game's files were installed",
            p.display()
        );
        if p.starts_with(BUILTIN) || in_archive(p) {
            static SAID: std::sync::Once = std::sync::Once::new();
            SAID.call_once(|| {
                log::error!(
                    "{}: read before the game's files were installed: not found",
                    p.display()
                );
            });
        }
    }
}

/// The extensions of the archives songs are read from.
const ARCHIVE_EXTS: [&str; 8] = ["zip", "7z", "rar", "lzh", "lha", "tar", "tgz", "tar.gz"];

/// `p` is in a song's archive: a folder of its path is an archive's name
/// marked with `!` (`pack.zip!/Song/x.bme`).
fn in_archive(p: &Path) -> bool {
    p.components().any(|c| {
        let name = c.as_os_str().to_string_lossy();
        let Some(name) = name.strip_suffix('!') else {
            return false;
        };
        ARCHIVE_EXTS.iter().any(|e| {
            let at = name.len().saturating_sub(e.len() + 1);
            name.len() > e.len() + 1
                && name.is_char_boundary(at)
                && name[at..].starts_with('.')
                && name[at + 1..].eq_ignore_ascii_case(e)
        })
    })
}

impl Files for StdFiles {
    fn read(&self, p: &Path) -> io::Result<Vec<u8>> {
        Self::plain(p);
        std::fs::read(p).or_else(|e| {
            if e.kind() != io::ErrorKind::NotFound {
                return Err(e);
            }
            let read_file = |q: &Path, max: u64| {
                let fits = q.is_file() && self.stamp(q).1 as u64 <= max;
                fits.then(|| std::fs::read(q).ok()).flatten()
            };
            crate::formats::dxa::read(p, &|q| q.is_dir(), &read_file).ok_or(e)
        })
    }

    fn read_head(&self, p: &Path, n: usize) -> io::Result<Vec<u8>> {
        Self::plain(p);
        match std::fs::File::open(p) {
            Ok(f) => {
                let mut b = Vec::new();
                io::Read::read_to_end(&mut io::Read::take(f, n as u64), &mut b)?;
                return Ok(b);
            }
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            // perhaps in a `.dxa`
            Err(_) => {}
        }
        let mut b = self.read(p)?;
        b.truncate(n);
        Ok(b)
    }

    fn readable(&self, p: &Path, max: u64) -> bool {
        Self::plain(p);
        if std::fs::metadata(p).is_ok_and(|m| !m.is_file()) {
            return false;
        }
        self.stamp(p).1 as u64 <= max
    }

    fn read_dir(&self, p: &Path) -> io::Result<Vec<Entry>> {
        Self::plain(p);
        Ok(std::fs::read_dir(p)?
            .flatten()
            .map(|e| {
                let path = e.path();
                let is_dir = e
                    .file_type()
                    .map(|t| t.is_dir() || (t.is_symlink() && path.is_dir()))
                    .unwrap_or(false);
                Entry { path, is_dir }
            })
            .collect())
    }

    fn is_file(&self, p: &Path) -> bool {
        Self::plain(p);
        p.is_file()
    }

    fn is_dir(&self, p: &Path) -> bool {
        Self::plain(p);
        p.is_dir()
    }

    fn stamp(&self, p: &Path) -> (i64, i64) {
        Self::plain(p);
        std::fs::metadata(p)
            .map(|m| {
                let mt = m
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                (mt, m.len() as i64)
            })
            .unwrap_or((0, 0))
    }

    fn write(&self, p: &Path, data: &[u8]) -> io::Result<()> {
        Self::plain(p);
        std::fs::write(p, data)
    }

    fn remove_file(&self, p: &Path) -> io::Result<()> {
        Self::plain(p);
        std::fs::remove_file(p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chart_files_stay_in_the_song_folder() {
        let dir = Path::new("/songs/a");
        assert_eq!(inside(dir, "bga\\x.png"), Some(dir.join("bga/x.png")));
        assert_eq!(inside(dir, "./x.wav"), Some(dir.join("x.wav")));
        for bad in [
            "../b/x.wav",
            "/etc/passwd",
            "\\\\host\\share\\a.png",
            "a/../../x",
        ] {
            assert_eq!(inside(dir, bad), None, "{bad}");
        }
        assert_eq!(normalize(Path::new("/a/b/../c/./d")), Path::new("/a/c/d"));
    }

    /// A name Windows keeps for a device is no file's, in a song's folder
    /// or a skin's.
    #[test]
    fn device_names_are_no_files() {
        for device in DEVICES {
            assert!(device_name(device), "{device}");
        }
        for file in NOT_DEVICES {
            assert!(!device_name(file), "{file}");
        }
        let dir = Path::new("/songs/a");
        assert_eq!(inside(dir, "console.wav"), Some(dir.join("console.wav")));
        for bad in ["CON", "nul.wav", "bga\\com1.mpg", "aux/x.wav", "./CONIN$"] {
            assert_eq!(inside(dir, bad), None, "{bad}");
        }
        // (a skins folder may be below any name: only the skin's own
        // paths are looked at)
        let (root, base) = (Path::new("/con/skins/t"), Path::new("/con/skins/t/play"));
        assert_eq!(within(root, base, "../a.png"), Some(root.join("a.png")));
        for bad in [
            "nul.png",
            "../LPT1",
            "parts/aux.lua/x.png",
            "/con/skins/t/prn.png",
        ] {
            assert_eq!(within(root, base, bad), None, "{bad}");
        }
    }

    /// Names [`device_name`] takes for a device's.
    const DEVICES: &[&str] = &[
        "CON",
        "con",
        "nul.wav",
        "NUL.tar.gz",
        "aux ",
        "Aux .bmp",
        "PRN.png",
        "COM1",
        "com9.ogg",
        "LPT0.txt",
        "lpt².x",
        "CONIN$",
        "conout$.wav",
        "CLOCK$",
    ];

    /// Names [`device_name`] takes for a file's.
    const NOT_DEVICES: &[&str] = &[
        "",
        "a.wav",
        "console.wav",
        "con_.wav",
        "_con.wav",
        "nul1.wav",
        "com.wav",
        "COM10.wav",
        "COM1x.wav",
        "lpt.png",
        "a.con",
        "a.nul.wav",
        "conin.wav",
    ];

    #[test]
    fn skin_files_stay_below_their_root() {
        let (root, base) = (Path::new("/skins/t"), Path::new("/skins/t/play"));
        let at = |name| within(root, base, name);
        assert_eq!(at("img\\x.png"), Some(root.join("play/img/x.png")));
        assert_eq!(at("../parts/./x.png"), Some(root.join("parts/x.png")));
        assert_eq!(at("/skins/t/a.png"), Some(root.join("a.png")));
        assert_eq!(at("../../t/a.png"), Some(root.join("a.png")));
        for bad in [
            "../../other/x.png",
            "../../../config/config.toml",
            "/etc/passwd",
            "\\\\host\\share\\a.json",
            "//host/share/a.json",
            "../../../../../../../../skins/t/a.png",
            "/skins/t2/a.png",
        ] {
            assert_eq!(at(bad), None, "{bad}");
        }
        // a root that is no full path: `..` cannot climb past its start
        let rel = Path::new("skins/t");
        assert_eq!(within(rel, rel, "x/../a.png"), Some(rel.join("a.png")));
        assert_eq!(within(rel, rel, "../../../skins/t/a.png"), None);
        assert_eq!(within(rel, rel, "/skins/t/a.png"), None);
    }

    /// `std::fs`'s files: read whole, by their start or within a size, the
    /// folders listed, the letter case found, a file written and removed.
    #[test]
    fn std_files_are_read_and_written() {
        let d = std::env::temp_dir().join(format!("vibebms-skin-std-{}", std::process::id()));
        std::fs::create_dir_all(d.join("Play/Img")).unwrap();
        std::fs::write(d.join("Play/Img/A.png"), b"abcdef").unwrap();
        let f = StdFiles;
        let a = d.join("Play/Img/A.png");
        assert_eq!(f.read(&a).unwrap(), b"abcdef");
        assert_eq!(f.read_head(&a, 2).unwrap(), b"ab");
        assert_eq!(f.read_head(&a, 100).unwrap(), b"abcdef");
        assert!(f.readable(&a, 6) && !f.readable(&a, 5));
        assert!(f.read_capped(&a, 5).is_err());
        assert!(!f.readable(&d.join("Play"), u64::MAX));
        assert!(f.is_file(&a) && !f.is_dir(&a) && f.is_dir(&d.join("Play")));
        assert_eq!(f.stamp(&a).1, 6);
        assert_eq!(f.stamp(&d.join("none")), (0, 0));
        let listed = f.read_dir(&d.join("Play")).unwrap();
        assert_eq!(listed.len(), 1);
        assert!(listed[0].is_dir && listed[0].path.ends_with("Img"));
        assert_eq!(f.resolve_case(&d.join("play/img/a.PNG")), a);
        assert_eq!(
            f.resolve_case(&d.join("PLAY/IMG/*.png")),
            d.join("Play/Img/*.png")
        );
        assert_eq!(
            f.resolve_case(&d.join("play/none.png")),
            d.join("play/none.png")
        );
        let b = d.join("Play/b.txt");
        f.write(&b, b"x").unwrap();
        assert_eq!(f.read(&b).unwrap(), b"x");
        f.remove_file(&b).unwrap();
        assert_eq!(f.read(&b).unwrap_err().kind(), io::ErrorKind::NotFound);
        std::fs::remove_dir_all(&d).ok();
    }

    /// A folder packed as `folder.dxa` is read from where the folder is
    /// not; an archive beside a folder that is there is not looked at, nor
    /// one larger than an archive may be.
    #[test]
    fn std_files_read_a_dxa_for_a_folder_that_is_not_there() {
        use crate::formats::dxa;
        let d = std::env::temp_dir().join(format!("vibebms-skin-dxa-{}", std::process::id()));
        std::fs::create_dir_all(d.join("skin")).unwrap();
        let arc = dxa::tests::archive();
        std::fs::write(d.join("skin/parts.dxa"), &arc).unwrap();
        let f = StdFiles;
        assert_eq!(f.read(&d.join("skin/parts/A.TXT")).unwrap(), b"hello");
        assert_eq!(
            f.read(&d.join("skin/parts/sub/b.txt")).unwrap(),
            b"abababab"
        );
        assert_eq!(f.read_head(&d.join("skin/parts/A.TXT"), 2).unwrap(), b"he");
        // `skin` is there: `skin.dxa` does not stand for it
        std::fs::write(d.join("skin.dxa"), &arc).unwrap();
        let e = f.read(&d.join("skin/a.txt")).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::NotFound);
        // too large to be read
        let big = std::fs::File::create(d.join("skin/big.dxa")).unwrap();
        std::io::Write::write_all(&mut &big, &arc).unwrap();
        big.set_len(dxa::MAX_ARCHIVE + 1).unwrap();
        assert!(f.read(&d.join("skin/big/A.TXT")).is_err());
        dxa::clear_cache();
        std::fs::remove_dir_all(&d).ok();
    }

    /// What is read with `std::fs` has no built-in files: one asked of it
    /// is a file system not installed, which debug builds stop at.
    /// The paths of files in songs' archives, which only the game reads.
    #[test]
    fn archive_paths() {
        for p in [
            "/s/pack.zip!/Song/x.bme",
            "pack.TAR.GZ!",
            "a/b.Lzh!/c",
            "x.7z!/y.7z!/z",
        ] {
            assert!(in_archive(Path::new(p)), "{p}");
        }
        for p in [
            "/s/pack.zip/x",
            "/s/Wow!/x.bme",
            "/s/.zip!/x",
            "/s/a.zipx!/x",
            "/s/zip!/x",
        ] {
            assert!(!in_archive(Path::new(p)), "{p}");
        }
    }

    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "a built-in file")]
    fn std_files_have_no_built_in_files() {
        let _ = StdFiles.read(&Path::new(BUILTIN).join("skins/default/play7.json"));
    }
}
