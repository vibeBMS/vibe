//! `vibebms-skin check` run as a program.

use std::path::PathBuf;
use std::process::Command;

/// A skins folder of the test's own, removed when dropped.
struct Skins(PathBuf);

impl Skins {
    fn new(name: &str) -> Skins {
        let d = std::env::temp_dir()
            .join(format!("vibebms-skin-cli-{name}-{}", std::process::id()))
            .join("skins");
        std::fs::remove_dir_all(&d).ok();
        std::fs::create_dir_all(d.join("t")).unwrap();
        Skins(d)
    }

    fn write(&self, rel: &str, data: impl AsRef<[u8]>) -> PathBuf {
        let p = self.0.join("t").join(rel);
        std::fs::write(&p, data).unwrap();
        p
    }
}

impl Drop for Skins {
    fn drop(&mut self) {
        std::fs::remove_dir_all(self.0.parent().unwrap()).ok();
    }
}

fn png(w: u32, h: u32) -> Vec<u8> {
    let mut b = Vec::new();
    image::RgbaImage::new(w, h)
        .write_to(&mut std::io::Cursor::new(&mut b), image::ImageFormat::Png)
        .unwrap();
    b
}

fn check(args: &[&std::ffi::OsStr]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_vibebms-skin"))
        .arg("check")
        .args(args)
        .output()
        .unwrap();
    let s = |b: Vec<u8>| String::from_utf8(b).unwrap();
    (out.status.code().unwrap(), s(out.stdout), s(out.stderr))
}

#[test]
fn what_a_skin_prints_is_not_in_the_report() {
    let skins = Skins::new("print");
    skins.write("a.png", png(64, 64));
    let p = skins.write(
        "play.luaskin",
        r#"print("from the skin") warn("@on") warn("a warning")
local s = { type = 0, name = "L", w = 1280, h = 720 }
if not skin_config then return s end
print("loading", 1, nil, {})
s.source = { { id = 1, path = "a.png" } }
s.image = { { id = "i", src = 1, x = 0, y = 0, w = 10, h = 10 } }
s.destination = { { id = "i", dst = { { x = 0, y = 0, w = 10, h = 10 } },
  draw = function() print("drawn") return true end } }
return s
"#,
    );
    let (status, out, _) = check(&[p.as_os_str(), "--json".as_ref()]);
    let j: serde_json::Value = serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}"));
    assert_eq!((status, &j["errors"]), (0, &serde_json::json!(0)), "{out}");
    let (_, out, _) = check(&[p.as_os_str()]);
    assert!(
        !out.contains("from the skin") && !out.contains("drawn"),
        "{out}"
    );
}

#[cfg(unix)]
#[test]
fn arguments_that_are_no_text_are_refused() {
    use std::os::unix::ffi::OsStrExt;
    let (status, _, err) = check(&[std::ffi::OsStr::from_bytes(b"skin\xff.lr2skin")]);
    assert_eq!(status, 2);
    assert!(err.contains("not UTF-8"), "{err}");
}
