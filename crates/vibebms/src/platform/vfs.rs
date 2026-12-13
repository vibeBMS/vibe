//! File system facade. Natively this is `std::fs`; on the web it is an
//! in-memory tree: files picked by the user (read lazily via [`prefetch`]),
//! plus small written files persisted in `localStorage`.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use super::arcfs;

#[derive(Clone, Debug)]
pub struct Entry {
    pub path: PathBuf,
    pub is_dir: bool,
}

/// Whether `p` is a file of a `config` folder (the root's, a profile's):
/// the settings, which hold what the player typed in (a password too).
#[cfg(unix)]
fn in_config(p: &Path) -> bool {
    p.parent()
        .and_then(Path::file_name)
        .is_some_and(|d| d == "config")
}

/// Put `data` in `p`'s place through a `.tmp~` file beside it; with `sync`
/// it is on disk before it takes the old file's place. On Unix a file of a
/// `config` folder is its owner's alone (0600), as the IR keys' is.
#[cfg(not(target_arch = "wasm32"))]
pub(super) fn write_atomic(p: &Path, data: &[u8], sync: bool) -> io::Result<()> {
    // (an unset path: nothing to write, and no `.tmp~` left behind)
    if p.as_os_str().is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "no path"));
    }
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    // `a.json` and `a.toml` must not share one
    let mut tmp = p.as_os_str().to_owned();
    tmp.push(".tmp~");
    use std::io::Write;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    if in_config(p) {
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    }
    let mut f = o.open(&tmp)?;
    // (a `.tmp~` left by a write cut short keeps the mode it was made with)
    #[cfg(unix)]
    if in_config(p) {
        f.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
    }
    f.write_all(data)?;
    if sync {
        f.sync_all()?;
    }
    std::fs::rename(&tmp, p)
}

/// The bytes this user can still write on the disk `dir` is on (`None`:
/// not known).
#[cfg(unix)]
pub fn free_space(dir: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    let mut s = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: `path` ends with a NUL, and `s` is room for the one `statvfs`
    // the call fills in when it returns 0.
    let s =
        unsafe { (libc::statvfs(path.as_ptr(), s.as_mut_ptr()) == 0).then(|| s.assume_init()) }?;
    // (the fields' types differ by system)
    #[allow(clippy::unnecessary_cast)]
    Some((s.f_bavail as u64).saturating_mul(s.f_frsize as u64))
}

/// The bytes this user can still write on the disk `dir` is on (`None`:
/// not known).
#[cfg(windows)]
pub fn free_space(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetDiskFreeSpaceExW(
            dir: *const u16,
            free_to_caller: *mut u64,
            total: *mut u64,
            free: *mut u64,
        ) -> i32;
    }
    let dir: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0u64;
    // SAFETY: `dir` ends with a NUL, `free` is the one `u64` written to,
    // and the two other results are not asked for (null).
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            dir.as_ptr(),
            &mut free,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    (ok != 0).then_some(free)
}

#[cfg(not(target_arch = "wasm32"))]
mod imp {
    use super::*;

    pub fn read(p: &Path) -> io::Result<Vec<u8>> {
        std::fs::read(p)
    }
    pub fn write(p: &Path, data: &[u8]) -> io::Result<()> {
        write_atomic(p, data, false)
    }
    pub fn remove_file(p: &Path) -> io::Result<()> {
        std::fs::remove_file(p)
    }
    pub fn create_dir_all(p: &Path) -> io::Result<()> {
        std::fs::create_dir_all(p)
    }
    /// Move a file; false when `to` exists or the move fails.
    pub fn rename(from: &Path, to: &Path) -> bool {
        !to.exists() && std::fs::rename(from, to).is_ok()
    }
    pub fn read_dir(p: &Path) -> io::Result<Vec<Entry>> {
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
    pub fn is_file(p: &Path) -> bool {
        p.is_file()
    }
    pub fn is_dir(p: &Path) -> bool {
        p.is_dir()
    }
    /// (modification time in seconds, size)
    pub fn stamp(p: &Path) -> (i64, i64) {
        std::fs::metadata(p)
            .map(|m| {
                let mt = m
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(crate::platform::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                (mt, m.len() as i64)
            })
            .unwrap_or((0, 0))
    }
    /// Whether a file can be made in `dir`: a probe file made and
    /// removed, once a folder (the data root is the executable's folder,
    /// which the updater asks about too).
    pub fn writable(dir: &Path) -> bool {
        static PROBED: Mutex<Vec<(PathBuf, bool)>> = Mutex::new(Vec::new());
        let mut probed = PROBED.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, ok)) = probed.iter().find(|(d, _)| d == dir) {
            return *ok;
        }
        let probe = dir.join(format!(".vibebms-write-test-{}", std::process::id()));
        let made = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&probe);
        let ok = made.is_ok();
        if ok {
            let _ = std::fs::remove_file(&probe);
        }
        probed.push((dir.to_path_buf(), ok));
        ok
    }
    pub fn unloaded_under(_dir: &Path) -> Vec<PathBuf> {
        Vec::new()
    }
    pub fn release_charts() {}
    pub fn release(_p: &Path) {}

    pub fn take_added() -> bool {
        false
    }
    /// Remove the folder `dir` and everything below it.
    pub fn remove_dir(dir: &Path) {
        let _ = std::fs::remove_dir_all(dir);
    }
    pub(super) fn store_resident(p: &Path, data: Vec<u8>) -> io::Result<()> {
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d)?;
        }
        write(p, &data)
    }
}

#[cfg(target_arch = "wasm32")]
mod imp {
    use super::*;
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::ops::Bound;
    use std::rc::Rc;
    use wasm_bindgen::prelude::*;

    enum Data {
        Bytes(Rc<Vec<u8>>),
        File(web_sys::File),
    }

    struct Node {
        data: Data,
        size: i64,
        mtime: i64,
    }

    #[derive(Default)]
    struct WebFs {
        files: BTreeMap<PathBuf, Node>,
        added: bool,
        /// Charts kept in memory after their stored copy was written (the
        /// scan reads them): the stored copy, swapped in by
        /// [`release_charts`] once the library has them.
        stored_charts: BTreeMap<PathBuf, web_sys::File>,
    }

    thread_local! {
        static FS: RefCell<WebFs> = RefCell::new(WebFs::default());
    }

    const LS_PREFIX: &str = "vibebms:";

    fn storage() -> Option<web_sys::Storage> {
        web_sys::window()?.local_storage().ok()?
    }

    fn not_found(p: &Path) -> io::Error {
        io::Error::new(io::ErrorKind::NotFound, p.display().to_string())
    }

    pub fn read(p: &Path) -> io::Result<Vec<u8>> {
        let r = FS.with(|fs| {
            fs.borrow().files.get(p).map(|n| match &n.data {
                Data::Bytes(b) => Ok(b.as_ref().clone()),
                Data::File(_) => Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    format!("{} not prefetched", p.display()),
                )),
            })
        });
        if let Some(r) = r {
            return r;
        }
        // persisted small files
        let key = format!("{LS_PREFIX}{}", p.display());
        if let Some(s) = storage().and_then(|s| s.get_item(&key).ok().flatten()) {
            return Ok(s.into_bytes());
        }
        Err(not_found(p))
    }

    pub fn write(p: &Path, data: &[u8]) -> io::Result<()> {
        FS.with(|fs| {
            fs.borrow_mut().files.insert(
                p.to_path_buf(),
                Node {
                    data: Data::Bytes(Rc::new(data.to_vec())),
                    size: data.len() as i64,
                    mtime: 0,
                },
            );
        });
        if data.len() < (1 << 20) {
            if let (Some(s), Ok(text)) = (storage(), std::str::from_utf8(data)) {
                let _ = s.set_item(&format!("{LS_PREFIX}{}", p.display()), text);
            }
        }
        Ok(())
    }

    pub fn remove_file(p: &Path) -> io::Result<()> {
        if FS.with(|fs| fs.borrow_mut().files.remove(p)).is_some() {
            super::super::opfs::remove(p);
        }
        if let Some(s) = storage() {
            let _ = s.remove_item(&format!("{LS_PREFIX}{}", p.display()));
        }
        Ok(())
    }

    pub fn create_dir_all(_p: &Path) -> io::Result<()> {
        Ok(())
    }

    /// The files at and below `p`: paths order by component, so they are
    /// one run of the map.
    fn below<'a>(
        files: &'a BTreeMap<PathBuf, Node>,
        p: &'a Path,
    ) -> impl Iterator<Item = (&'a PathBuf, &'a Node)> {
        files
            .range::<Path, _>((Bound::Included(p), Bound::Unbounded))
            .take_while(move |(k, _)| k.starts_with(p))
    }

    pub fn read_dir(p: &Path) -> io::Result<Vec<Entry>> {
        FS.with(|fs| {
            let fs = fs.borrow();
            let mut out: Vec<Entry> = Vec::new();
            let mut any = false;
            for (k, _) in below(&fs.files, p) {
                any = true;
                let Ok(rest) = k.strip_prefix(p) else {
                    continue;
                };
                let mut comps = rest.components();
                let Some(first) = comps.next() else { continue };
                // a folder's files are one run too
                if out.last().is_some_and(|e| e.path.ends_with(first)) {
                    continue;
                }
                out.push(Entry {
                    path: p.join(first.as_os_str()),
                    is_dir: comps.next().is_some(),
                });
            }
            if !any {
                return Err(not_found(p));
            }
            Ok(out)
        })
    }

    pub fn is_file(p: &Path) -> bool {
        FS.with(|fs| fs.borrow().files.contains_key(p))
            || storage()
                .and_then(|s| {
                    s.get_item(&format!("{LS_PREFIX}{}", p.display()))
                        .ok()
                        .flatten()
                })
                .is_some()
    }

    pub fn is_dir(p: &Path) -> bool {
        FS.with(|fs| below(&fs.borrow().files, p).any(|(k, _)| k != p))
    }

    pub fn stamp(p: &Path) -> (i64, i64) {
        FS.with(|fs| {
            fs.borrow()
                .files
                .get(p)
                .map(|n| (n.mtime, n.size))
                .unwrap_or((0, 0))
        })
    }

    pub fn writable(_dir: &Path) -> bool {
        true
    }

    pub fn unloaded_under(dir: &Path) -> Vec<PathBuf> {
        FS.with(|fs| {
            below(&fs.borrow().files, dir)
                .filter(|(_, n)| matches!(n.data, Data::File(_)))
                .map(|(k, _)| k.clone())
                .collect()
        })
    }

    pub fn take_added() -> bool {
        FS.with(|fs| std::mem::take(&mut fs.borrow_mut().added))
    }

    /// Have the library rescan (files were moved).
    pub fn mark_added() {
        FS.with(|fs| fs.borrow_mut().added = true);
    }

    /// Move a mounted file; false when `to` exists or `from` does not.
    pub fn rename(from: &Path, to: &Path) -> bool {
        FS.with(|fs| {
            let mut fs = fs.borrow_mut();
            if fs.files.contains_key(to) {
                return false;
            }
            match fs.files.remove(from) {
                Some(n) => {
                    keep(to, &n.data);
                    super::super::opfs::remove(from);
                    fs.files.insert(to.to_path_buf(), n);
                    true
                }
                None => false,
            }
        })
    }

    /// Write `p`'s data to the browser's storage (if it is kept there);
    /// once written, `p` is read from there (its bytes leave memory; a
    /// chart's stay).
    fn keep(p: &Path, data: &Data) {
        let to = p.to_path_buf();
        let swap = move |file: web_sys::File| {
            FS.with(|fs| {
                let mut fs = fs.borrow_mut();
                let fs = &mut *fs;
                if let Some(n) = fs.files.get_mut(&to) {
                    if n.size == file.size() as i64 {
                        // its time as the stored file will have it
                        n.mtime = (file.last_modified() / 1000.0) as i64;
                        // a chart's bytes stay until the library has read
                        // it (the scan may be about to: a file swapped out
                        // here is not read until read in again)
                        if matches!(n.data, Data::Bytes(_)) && vibebms_core::is_chart(&to) {
                            fs.stored_charts.insert(to.clone(), file);
                        } else {
                            n.data = Data::File(file);
                        }
                    }
                }
            })
        };
        match data {
            Data::Bytes(b) => super::super::opfs::save(p, b, swap),
            Data::File(f) => super::super::opfs::save_file(p, f, swap),
        }
    }

    /// The charts kept in memory for the scan read from their stored copy
    /// from now on (their bytes leave memory): once the library has them.
    pub fn release_charts() {
        FS.with(|fs| {
            let mut fs = fs.borrow_mut();
            let fs = &mut *fs;
            for (p, file) in std::mem::take(&mut fs.stored_charts) {
                if let Some(n) = fs.files.get_mut(&p) {
                    if matches!(n.data, Data::Bytes(_)) && n.size == file.size() as i64 {
                        n.data = Data::File(file);
                    }
                }
            }
        })
    }

    /// `p` (an archive read in) is read from its stored copy again: its
    /// bytes leave memory.
    pub fn release(p: &Path) {
        FS.with(|fs| {
            let mut fs = fs.borrow_mut();
            let fs = &mut *fs;
            if let Some(file) = fs.stored_charts.remove(p) {
                if let Some(n) = fs.files.get_mut(p) {
                    if matches!(n.data, Data::Bytes(_)) && n.size == file.size() as i64 {
                        n.data = Data::File(file);
                    }
                }
            }
        })
    }

    /// A file kept in the browser's storage, mounted (read when needed).
    pub fn mount(p: PathBuf, file: web_sys::File) {
        FS.with(|fs| {
            let size = file.size() as i64;
            let mtime = (file.last_modified() / 1000.0) as i64;
            fs.borrow_mut().files.insert(
                p,
                Node {
                    data: Data::File(file),
                    size,
                    mtime,
                },
            );
        });
    }

    /// Forget the files below `dir` read from the browser's storage (it
    /// changed there: they are mounted again).
    pub fn unmount(dir: &Path) {
        FS.with(|fs| {
            fs.borrow_mut()
                .files
                .retain(|k, n| !(k.starts_with(dir) && matches!(n.data, Data::File(_))))
        });
    }

    /// Remove the folder `dir` and everything below it (here and in the
    /// browser's storage); the library is read again.
    pub fn remove_dir(dir: &Path) {
        FS.with(|fs| {
            let mut fs = fs.borrow_mut();
            fs.files.retain(|k, _| !k.starts_with(dir));
            fs.added = true;
        });
        super::super::opfs::remove(dir);
        // the small files written below it
        if let Some(s) = storage() {
            let prefix = format!("{LS_PREFIX}{}/", dir.display());
            let keys: Vec<String> = (0..s.length().unwrap_or(0))
                .filter_map(|i| s.key(i).ok().flatten())
                .filter(|k| k.starts_with(&prefix))
                .collect();
            for k in keys {
                let _ = s.remove_item(&k);
            }
        }
    }

    /// A folder right below the library: its size and when it was last
    /// written.
    pub struct Kept {
        pub dir: PathBuf,
        pub bytes: u64,
        pub files: usize,
        /// The newest of its files' times (s; 0: not known).
        pub newest: i64,
    }

    /// The folders right below `dir`, the largest first.
    pub fn folder_sizes(dir: &Path) -> Vec<Kept> {
        FS.with(|fs| {
            let mut by: BTreeMap<PathBuf, Kept> = BTreeMap::new();
            for (k, n) in fs.borrow().files.iter() {
                let Ok(rest) = k.strip_prefix(dir) else {
                    continue;
                };
                let mut c = rest.components();
                let (Some(first), Some(_)) = (c.next(), c.next()) else {
                    continue;
                };
                let d = dir.join(first.as_os_str());
                let e = by.entry(d.clone()).or_insert(Kept {
                    dir: d,
                    bytes: 0,
                    files: 0,
                    newest: 0,
                });
                e.bytes += n.size.max(0) as u64;
                e.files += 1;
                e.newest = e.newest.max(n.mtime);
            }
            let mut out: Vec<Kept> = by.into_values().collect();
            out.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.dir.cmp(&b.dir)));
            out
        })
    }

    /// Mount files chosen with `<input type=file webkitdirectory>` below `<root>/bms/`.
    /// Mount picked files under `<root>/bms/` (by their path in a picked
    /// folder, else under `<root>/bms/<sub>/`). Song packs (.zip, .7z,
    /// .rar, .lzh, .tar, .tar.gz) are skipped: see `add_zip`.
    pub fn add_files(root: &Path, files: &web_sys::FileList, sub: &str) {
        FS.with(|fs| {
            let mut fs = fs.borrow_mut();
            for i in 0..files.length() {
                let Some(f) = files.get(i) else { continue };
                // (song packs are unpacked: `app::web::install_file_input`)
                if bmseeker::unpack::is_archive(Path::new(&f.name())) {
                    continue;
                }
                let rel = js_sys::Reflect::get(&f, &JsValue::from_str("webkitRelativePath"))
                    .ok()
                    .and_then(|v| v.as_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| format!("{sub}/{}", f.name()));
                let path = root.join("bms").join(rel);
                let size = f.size() as i64;
                let mtime = (f.last_modified() / 1000.0) as i64;
                let data = Data::File(f);
                keep(&path, &data);
                fs.files.insert(path, Node { data, size, mtime });
            }
            fs.added = true;
        });
    }

    /// Unpack an archive (a song pack: .zip, .7z, .rar, .lzh, .tar,
    /// .tar.gz) under `<root>/bms/<archive name>/`. Returns the files added.
    pub fn add_zip(root: &Path, name: &str, bytes: Vec<u8>) -> usize {
        add_archive_at(&root.join("bms"), name, bytes)
    }

    /// Unpack an archive under `<dir>/<archive name>/` (`Song.tar.gz`:
    /// `Song/`; entry names in Shift_JIS / EUC-KR decoded; archives in one
    /// holding no chart unpacked too).
    fn add_archive_at(dir: &Path, name: &str, bytes: Vec<u8>) -> usize {
        use bmseeker::unpack::{unpack, Blob, BUDGET};
        let base = dir.join(bmseeker::unpack::archive_folder(name));
        match unpack(Blob::Bytes(bytes), &crate::platform::Vfs, &base, BUDGET) {
            Ok(m) => m.len(),
            Err(e) => {
                log::warn!("{name}: {e}");
                0
            }
        }
    }

    /// A file held in memory only (song files: not saved with the
    /// settings, as `write` does).
    pub fn put_bytes(p: &Path, data: Vec<u8>) {
        let data = Data::Bytes(Rc::new(data));
        keep(p, &data);
        FS.with(|fs| {
            let mut fs = fs.borrow_mut();
            let size = match &data {
                Data::Bytes(b) => b.len() as i64,
                Data::File(f) => f.size() as i64,
            };
            fs.files.insert(
                p.to_path_buf(),
                Node {
                    data,
                    size,
                    mtime: 0,
                },
            );
            fs.added = true;
        });
    }

    /// (skins are read at once, Lua's `require` too, with no time to fetch
    /// a file back from the storage)
    pub(super) fn store_resident(p: &Path, data: Vec<u8>) -> io::Result<()> {
        let data = Rc::new(data);
        super::super::opfs::save(p, &data, |_| {});
        FS.with(|fs| {
            fs.borrow_mut().files.insert(
                p.to_path_buf(),
                Node {
                    size: data.len() as i64,
                    data: Data::Bytes(data),
                    mtime: 0,
                },
            );
        });
        Ok(())
    }

    /// A file of the player's own (a replay): held in memory and kept in
    /// the browser's storage, the library not read again for it.
    pub fn store(p: &Path, data: Vec<u8>) {
        let data = Data::Bytes(Rc::new(data));
        keep(p, &data);
        FS.with(|fs| {
            let size = match &data {
                Data::Bytes(b) => b.len() as i64,
                Data::File(f) => f.size() as i64,
            };
            fs.borrow_mut().files.insert(
                p.to_path_buf(),
                Node {
                    data,
                    size,
                    mtime: 0,
                },
            );
        });
    }

    /// Read the given lazily-mounted files into memory.
    pub fn prefetch(paths: Vec<PathBuf>, progress: Rc<std::cell::Cell<usize>>) {
        wasm_bindgen_futures::spawn_local(async move {
            for p in paths {
                let file = FS.with(|fs| match fs.borrow().files.get(&p) {
                    Some(Node {
                        data: Data::File(f),
                        ..
                    }) => Some(f.clone()),
                    _ => None,
                });
                if let Some(f) = file {
                    if let Ok(buf) = wasm_bindgen_futures::JsFuture::from(f.array_buffer()).await {
                        let bytes = js_sys::Uint8Array::new(&buf).to_vec();
                        FS.with(|fs| {
                            let mut fs = fs.borrow_mut();
                            let fs = &mut *fs;
                            if let Some(n) = fs.files.get_mut(&p) {
                                n.data = Data::Bytes(Rc::new(bytes));
                                // an archive leaves memory again once read
                                // (`release`, `release_charts`)
                                if bmseeker::unpack::is_archive(&p) {
                                    fs.stored_charts.insert(p.clone(), f);
                                }
                            }
                        });
                    }
                }
                progress.set(progress.get() + 1);
            }
        });
    }
}

pub use imp::*;

/// Files compiled into the executable (the default skins), addressed as
/// `<builtin>/...` — a name that cannot exist on any real file system.
pub const BUILTIN: &str = "<builtin>";
static BUILTIN_FILES: include_dir::Dir =
    include_dir::include_dir!("$CARGO_MANIFEST_DIR/assets/builtin");

fn builtin(p: &Path) -> Option<&'static [u8]> {
    let rel = p.strip_prefix(BUILTIN).ok()?;
    let rel = rel.to_string_lossy().replace('\\', "/");
    BUILTIN_FILES.get_file(rel.as_str()).map(|f| f.contents())
}

/// Read a file (built-in files first; a file in an archive (`a.zip!/x`:
/// `arcfs`); a folder may be packed as `folder.dxa`, as LR2 skins do).
pub fn read(p: &Path) -> io::Result<Vec<u8>> {
    if let Some((a, rel)) = arcfs::split(p) {
        return arcfs::read(&a, &rel).map(Arc::unwrap_or_clone);
    }
    match builtin(p) {
        Some(b) => Ok(b.to_vec()),
        None => imp::read(p).or_else(|e| {
            if e.kind() != io::ErrorKind::NotFound {
                return Err(e);
            }
            let read_file = |q: &Path, max: u64| {
                let fits = imp::is_file(q) && imp::stamp(q).1 as u64 <= max;
                fits.then(|| imp::read(q).ok()).flatten()
            };
            crate::formats::dxa::read(p, &imp::is_dir, &read_file).ok_or(e)
        }),
    }
}

/// [`read`] for a reader that only borrows the bytes: a file of an
/// archive's song unpacked into memory, or one read lately, is not copied.
pub fn read_shared(p: &Path) -> io::Result<Arc<Vec<u8>>> {
    match arcfs::split(p) {
        Some((a, rel)) => arcfs::read(&a, &rel),
        None => read(p).map(Arc::new),
    }
}

/// The first `n` bytes of a file (all of it when shorter); natively the
/// rest is not read.
pub fn read_head(p: &Path, n: usize) -> io::Result<Vec<u8>> {
    if arcfs::split(p).is_some() {
        let b = read_shared(p)?;
        return Ok(b[..n.min(b.len())].to_vec());
    }
    if let Some(b) = builtin(p) {
        return Ok(b[..n.min(b.len())].to_vec());
    }
    #[cfg(not(target_arch = "wasm32"))]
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
    let mut b = read(p)?;
    b.truncate(n);
    Ok(b)
}

/// Nothing is written into an archive.
fn in_archive(p: &Path) -> io::Result<()> {
    match arcfs::split(p) {
        Some(_) => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{}: in an archive", p.display()),
        )),
        None => Ok(()),
    }
}

pub fn write(p: &Path, data: &[u8]) -> io::Result<()> {
    in_archive(p)?;
    imp::write(p, data)
}

/// A skin's file that came as bytes (a web page's download): written, its
/// folder made; on the web kept in the browser's storage, and its bytes
/// stay in memory.
pub(crate) fn store_resident(p: &Path, data: Vec<u8>) -> io::Result<()> {
    in_archive(p)?;
    imp::store_resident(p, data)
}

pub fn remove_file(p: &Path) -> io::Result<()> {
    in_archive(p)?;
    imp::remove_file(p)
}

pub fn create_dir_all(p: &Path) -> io::Result<()> {
    in_archive(p)?;
    imp::create_dir_all(p)
}

/// Move a file; false when `to` exists or the move fails (or either is in
/// an archive).
pub fn rename(from: &Path, to: &Path) -> bool {
    in_archive(from).and(in_archive(to)).is_ok() && imp::rename(from, to)
}

pub fn read_dir(p: &Path) -> io::Result<Vec<Entry>> {
    match arcfs::split(p) {
        Some((a, rel)) => arcfs::read_dir(&a, &rel),
        None => imp::read_dir(p),
    }
}

pub fn is_file(p: &Path) -> bool {
    match arcfs::split(p) {
        Some((a, rel)) => arcfs::is_file(&a, &rel),
        None => imp::is_file(p),
    }
}

pub fn is_dir(p: &Path) -> bool {
    match arcfs::split(p) {
        Some((a, rel)) => arcfs::is_dir(&a, &rel),
        None => imp::is_dir(p),
    }
}

/// (modification time in seconds, size); a file in an archive has the
/// archive's time.
pub fn stamp(p: &Path) -> (i64, i64) {
    match arcfs::split(p) {
        Some((a, rel)) => arcfs::stamp(&a, &rel),
        None => imp::stamp(p),
    }
}

/// Have the songs of `charts` that are in archives unpacked (played next);
/// other songs unpacked before are let go.
pub fn prepare_songs(charts: &[PathBuf]) -> io::Result<()> {
    arcfs::prepare(charts)
}

/// `chart` is chosen: a song unpacked from an archive that is not its own
/// is let go.
pub fn keep_song(chart: Option<&Path>) {
    arcfs::retain(chart)
}

/// A file on a disk with `p`'s bytes, for a program that opens files
/// itself (ffmpeg): `p`, or for a file in an archive one written out of
/// its unpacked song.
#[cfg(not(target_arch = "wasm32"))]
pub fn native_path(p: &Path) -> Option<PathBuf> {
    arcfs::native_path(p)
}

pub fn read_to_string(p: &Path) -> io::Result<String> {
    String::from_utf8(read(p)?).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// `p` can be read whole: it has at most `max` bytes and is no device or
/// pipe (which have no end, whatever size they state). For the files a
/// skin names.
pub(crate) fn readable(p: &Path, max: u64) -> bool {
    // (a file inside an archive or compiled in has no entry on the disk)
    #[cfg(not(target_arch = "wasm32"))]
    if std::fs::metadata(p).is_ok_and(|m| !m.is_file()) {
        return false;
    }
    stamp(p).1 as u64 <= max
}

/// `p`'s bytes, if it is [`readable`] with `max`.
pub(crate) fn read_capped(p: &Path, max: u64) -> io::Result<Vec<u8>> {
    if !readable(p, max) {
        let why = format!("{}: too large, or no file", p.display());
        return Err(io::Error::new(io::ErrorKind::InvalidData, why));
    }
    read(p)
}

/// `p` as it is on disk when only the letter case differs (skins made
/// on Windows name `Play\\x.png` for `play/x.png`); else `p`. A `*` in
/// the file name is kept for globbing, its folder is resolved.
pub fn resolve_case(p: &Path) -> PathBuf {
    let wild = p
        .file_name()
        .is_some_and(|n| n.to_string_lossy().contains('*'));
    if !wild && (is_file(p) || is_dir(p)) || builtin(p).is_some() {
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

/// Whether a part of `rel` is a name Windows keeps for a device
/// (`bmseeker::fs::device_name`: `CON`, `nul.wav`): opened there, in any
/// folder, it is the device that is read or written, not a file.
fn names_a_device(rel: &Path) -> bool {
    rel.components()
        .any(|c| bmseeker::fs::device_name(&c.as_os_str().to_string_lossy()))
}

/// `name` (a file a chart or skin refers to) under `dir`; `None` for an
/// absolute path, a drive or network path, one that climbs out with `..`,
/// or one with a device's name in it ([`names_a_device`]).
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
/// so does one with a device's name below `root` ([`names_a_device`]).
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

/// Find a file in `dir` whose stem matches `name`'s stem (case-insensitive),
/// preferring extensions in `exts` order. Used for BMS-style references like
/// `a.wav` that ship as `a.ogg`. For many lookups in one folder, use [`DirIndex`].
pub fn find_by_stem(dir: &Path, name: &str, exts: &[&str]) -> Option<PathBuf> {
    DirIndex::new(dir).find(name, exts)
}

/// [`find_by_stem`] for many names under one folder: each (sub-)folder the
/// names lead into is listed once. Shared by the threads decoding a chart.
pub struct DirIndex {
    dir: PathBuf,
    /// by folder, relative to `dir`
    folders: Mutex<HashMap<PathBuf, ByStem>>,
}

impl DirIndex {
    pub fn new(dir: &Path) -> DirIndex {
        DirIndex {
            dir: dir.to_path_buf(),
            folders: Mutex::default(),
        }
    }

    pub fn find(&self, name: &str, exts: &[&str]) -> Option<PathBuf> {
        let p = inside(&self.dir, name)?;
        if is_file(&p) {
            return Some(p);
        }
        let rel = p.strip_prefix(&self.dir).ok()?;
        let stem = lower(rel.file_stem()?);
        let sub = rel.parent().unwrap_or(Path::new(""));
        let mut folders = self.folders.lock().unwrap_or_else(|e| e.into_inner());
        if !folders.contains_key(sub) {
            folders.insert(sub.to_path_buf(), by_stem(&self.dir.join(sub)));
        }
        folders[sub]
            .iter()
            .filter(|(s, _)| *s == stem)
            .filter_map(|(_, p)| {
                let ext = ext_lower(p);
                Some((exts.iter().position(|x| *x == ext)?, p))
            })
            .min_by_key(|(rank, _)| *rank)
            .map(|(_, p)| p.clone())
    }
}

/// A folder's files with their lower-cased stems.
type ByStem = Vec<(String, PathBuf)>;

fn by_stem(dir: &Path) -> ByStem {
    read_dir(dir)
        .unwrap_or_default()
        .into_iter()
        .filter(|e| !e.is_dir)
        .filter_map(|e| Some((lower(e.path.file_stem()?), e.path)))
        .collect()
}

fn lower(s: &std::ffi::OsStr) -> String {
    s.to_string_lossy().to_lowercase()
}

/// `p`'s extension in lower case ("" when it has none).
pub fn ext_lower(p: &Path) -> String {
    p.extension().map(lower).unwrap_or_default()
}

pub const AUDIO_EXTS: &[&str] = &["wav", "ogg", "mp3", "flac"];
pub const IMAGE_EXTS: &[&str] = &["png", "jpg", "jpeg", "bmp", "gif", "webp", "apng", "cim"];

/// Background read of lazily mounted files (web). Natively it completes immediately.
pub struct Prefetch {
    #[cfg(target_arch = "wasm32")]
    done: std::rc::Rc<std::cell::Cell<usize>>,
    pub total: usize,
}

impl Prefetch {
    /// Load every not-yet-read file below `dirs` (a folder in an archive:
    /// the archive, unless its song is unpacked).
    pub fn dirs(dirs: &[PathBuf]) -> Prefetch {
        let mut v: Vec<PathBuf> = dirs
            .iter()
            .flat_map(|d| match arcfs::split(d) {
                Some((a, rel)) if arcfs::is_ready(&a, &rel) => Vec::new(),
                Some((a, _)) => unloaded_under(&a),
                None => unloaded_under(d),
            })
            .collect();
        v.sort();
        v.dedup();
        Self::files(v)
    }

    /// Load the files `paths` (a file in an archive: the archive, unless
    /// its song is unpacked).
    pub fn files(paths: Vec<PathBuf>) -> Prefetch {
        let mut paths: Vec<PathBuf> = paths
            .into_iter()
            .filter_map(|p| match arcfs::split(&p) {
                Some((a, rel)) if arcfs::is_ready(&a, &rel) => None,
                Some((a, _)) => Some(a),
                None => Some(p),
            })
            .collect();
        paths.dedup();
        #[cfg(target_arch = "wasm32")]
        {
            let done = std::rc::Rc::new(std::cell::Cell::new(0));
            let total = paths.len();
            if total > 0 {
                imp::prefetch(paths, done.clone());
            }
            Prefetch { done, total }
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let _ = paths;
            Prefetch { total: 0 }
        }
    }

    pub fn done(&self) -> usize {
        #[cfg(target_arch = "wasm32")]
        {
            self.done.get()
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.total
        }
    }

    pub fn finished(&self) -> bool {
        self.done() >= self.total
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder packed as `folder.dxa` is read from where the folder is
    /// not; an archive beside a folder that is there is not looked at, nor
    /// one larger than an archive may be.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_dxa_stands_for_a_folder_that_is_not_there() {
        use crate::formats::dxa;
        let d = std::env::temp_dir().join(format!("vibebms-vfs-dxa-{}", std::process::id()));
        std::fs::create_dir_all(d.join("skin")).unwrap();
        let arc = dxa::tests::archive();
        std::fs::write(d.join("skin/parts.dxa"), &arc).unwrap();
        assert_eq!(read(&d.join("skin/parts/A.TXT")).unwrap(), b"hello");
        assert_eq!(read(&d.join("skin/parts/sub/b.txt")).unwrap(), b"abababab");
        // `skin` is there: `skin.dxa` does not stand for it
        std::fs::write(d.join("skin.dxa"), &arc).unwrap();
        let e = read(&d.join("skin/a.txt")).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::NotFound);
        // too large to be read
        let big = std::fs::File::create(d.join("skin/big.dxa")).unwrap();
        std::io::Write::write_all(&mut &big, &arc).unwrap();
        big.set_len(dxa::MAX_ARCHIVE + 1).unwrap();
        assert!(read(&d.join("skin/big/A.TXT")).is_err());
        dxa::clear_cache();
        std::fs::remove_dir_all(&d).ok();
    }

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

    /// A skin's file that came as bytes is written as any file is: its
    /// folder made, nothing into an archive, a failure said.
    #[test]
    fn a_skins_file_is_written_as_files_are() {
        let d = std::env::temp_dir().join(format!("vibebms-vfs-resident-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        store_resident(&d.join("Skin/play/a.json"), b"{}".to_vec()).unwrap();
        assert_eq!(read(&d.join("Skin/play/a.json")).unwrap(), b"{}");
        let e = store_resident(&d.join("pack.zip!/a.json"), b"{}".to_vec()).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
        assert!(!d.join("pack.zip!").exists());
        assert!(store_resident(&d.join("Skin/play/a.json/b.json"), b"{}".to_vec()).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A name Windows keeps for a device is no file's, in a song's folder
    /// or a skin's.
    #[test]
    fn device_names_are_no_files() {
        for device in [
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
        ] {
            assert!(bmseeker::fs::device_name(device), "{device}");
        }
        for file in [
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
        ] {
            assert!(!bmseeker::fs::device_name(file), "{file}");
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

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn free_space_is_known() {
        let free = free_space(&std::env::temp_dir()).unwrap();
        assert!(free > 0 && free < 1 << 60, "{free}");
        assert_eq!(free_space(Path::new("/no/such/folder/here")), None);
    }

    /// The settings are their owner's alone, whatever was there before.
    #[cfg(unix)]
    #[test]
    fn config_files_are_the_owners_alone() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("vibebms-mode-{}", std::process::id()));
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        for folder in ["config", "profiles/p1/config"] {
            let file = dir.join(folder).join("config.toml");
            // one written before, and what a write cut short left, open
            // to all
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            for old in [file.clone(), file.with_extension("toml.tmp~")] {
                std::fs::write(&old, "old").unwrap();
                std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o644)).unwrap();
            }
            write(&file, b"[obs]\npassword = \"x\"\n").unwrap();
            assert_eq!(mode(&file), 0o600, "{folder}");
            write(&file.with_extension("toml.bak"), b"x").unwrap();
            assert_eq!(mode(&file.with_extension("toml.bak")), 0o600, "{folder}");
        }
        // other files keep the mode the system gives
        let other = dir.join("cache/songs.json");
        write(&other, b"{}").unwrap();
        let plain = dir.join("cache/plain");
        std::fs::write(&plain, b"").unwrap();
        assert_eq!(mode(&other), mode(&plain));
        std::fs::remove_dir_all(&dir).ok();
    }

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

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn sound_fallback_by_stem() {
        let dir = std::env::temp_dir().join(format!("vibebms-stem-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("wav")).unwrap();
        std::fs::create_dir_all(dir.join("tom.wav")).unwrap();
        for f in [
            "Kick.OGG",
            "snare.mp3",
            "snare.ogg",
            "movie.mpg",
            "wav/Hat.ogg",
        ] {
            std::fs::write(dir.join(f), b"x").unwrap();
        }
        assert_eq!(
            find_by_stem(&dir, "kick.wav", AUDIO_EXTS),
            Some(dir.join("Kick.OGG"))
        );
        assert_eq!(find_by_stem(&dir, "../kick.wav", AUDIO_EXTS), None);
        let index = DirIndex::new(&dir);
        let found = |name| index.find(name, AUDIO_EXTS);
        assert_eq!(found("kick.wav"), Some(dir.join("Kick.OGG")));
        assert_eq!(found("SNARE.wav"), Some(dir.join("snare.ogg")));
        assert_eq!(found("snare.mp3"), Some(dir.join("snare.mp3")));
        // the file named is taken whatever its extension
        assert_eq!(found("movie.mpg"), Some(dir.join("movie.mpg")));
        assert_eq!(found("movie.wav"), None);
        assert_eq!(found("wav\\hat.wav"), Some(dir.join("wav/Hat.ogg")));
        assert_eq!(found("none/hat.wav"), None);
        assert_eq!(found("tom.ogg"), None);
        assert_eq!(found("../kick.wav"), None);
        assert_eq!(found(""), None);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn letter_case_differs() {
        let dir = std::env::temp_dir().join(format!("vibebms-case-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("play/Img")).unwrap();
        std::fs::write(dir.join("play/Img/A.png"), b"").unwrap();
        assert_eq!(
            resolve_case(&dir.join("Play/img/a.PNG")),
            dir.join("play/Img/A.png")
        );
        assert_eq!(
            resolve_case(&dir.join("PLAY/IMG/*.png")),
            dir.join("play/Img/*.png")
        );
        assert_eq!(
            resolve_case(&dir.join("play/none.png")),
            dir.join("play/none.png")
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}
