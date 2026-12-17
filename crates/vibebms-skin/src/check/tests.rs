use super::cli::{self, Args, Tools};
use super::*;
use crate::findings::{code_of, CODES};

/// A skins folder of a test's own, removed when dropped.
struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(name: &str) -> Fixture {
        let root = std::env::temp_dir()
            .join(format!("vibebms-check-{name}-{}", std::process::id()))
            .join("skins");
        std::fs::remove_dir_all(&root).ok();
        std::fs::create_dir_all(root.join("t")).unwrap();
        Fixture { root }
    }

    /// `rel` in the skin's folder (`skins/t`).
    fn path(&self, rel: &str) -> PathBuf {
        self.root.join("t").join(rel)
    }

    fn write(&self, rel: &str, data: impl AsRef<[u8]>) -> PathBuf {
        let p = self.path(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, data).unwrap();
        p
    }

    fn png(&self, rel: &str, w: u32, h: u32) -> PathBuf {
        self.write(rel, png(w, h))
    }

    fn check(&self, p: &Path) -> Report {
        self.check_with(p, Sweep::EachChoice, &[])
    }

    fn check_with(&self, p: &Path, sweep: Sweep, options: &[(&str, &str)]) -> Report {
        let mut o = CheckOptions::new(&Still);
        o.skins_root = Some(self.root.clone());
        o.sweep = sweep;
        o.decode = Some(&decode_image);
        o.options = (options.iter())
            .map(|(n, c)| (n.to_string(), c.to_string()))
            .collect();
        check_file(p, &o)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        std::fs::remove_dir_all(self.root.parent().unwrap()).ok();
    }
}

fn png(w: u32, h: u32) -> Vec<u8> {
    let mut b = Vec::new();
    image::RgbaImage::new(w, h)
        .write_to(&mut std::io::Cursor::new(&mut b), image::ImageFormat::Png)
        .unwrap();
    b
}

/// The start of a PNG file that says it is `w` x `h`: its size is read,
/// its pixels are not there.
fn png_head(w: u32, h: u32) -> Vec<u8> {
    let mut ihdr = b"IHDR".to_vec();
    ihdr.extend(w.to_be_bytes());
    ihdr.extend(h.to_be_bytes());
    ihdr.extend([8, 6, 0, 0, 0]);
    let mut crc = flate2::Crc::new();
    crc.update(&ihdr);
    let mut b = b"\x89PNG\r\n\x1a\n".to_vec();
    b.extend(13u32.to_be_bytes());
    b.extend(ihdr);
    b.extend(crc.sum().to_be_bytes());
    b.extend(b"\0\0\0\x10IDATnot a zlib stream");
    b
}

/// The finding `code` of a report (the only one).
fn found<'a>(r: &'a Report, code: &str) -> &'a Finding {
    let all: Vec<&Finding> = r.findings.iter().filter(|f| f.code == code).collect();
    assert_eq!(all.len(), 1, "{code} once in {:#?}", r.findings);
    let f = all[0];
    assert_eq!(Some(f.severity), code_of(code).map(|c| c.severity));
    f
}

fn codes(r: &Report) -> Vec<&'static str> {
    r.findings.iter().map(|f| f.code).collect()
}

/// An LR2 play skin with an image drawn: nothing to say of it.
const LR2: &str = "#INFORMATION,0,T,me\n#RESOLUTION,1\n#IMAGE,a.png\n\
#SRC_IMAGE,0,0,0,0,10,10,1,1,0,0\n#DST_IMAGE,0,0,0,0,10,10,0,255,255,255,255\n";

/// [`LR2`] and `more` (from line 6), checked.
fn lr2(name: &str, more: &str) -> (Fixture, Report) {
    let fx = Fixture::new(name);
    fx.png("a.png", 64, 64);
    let p = fx.write("play.lr2skin", format!("{LR2}{more}"));
    let r = fx.check(&p);
    (fx, r)
}

/// A beatoraja JSON play skin with an image drawn.
fn json(more_images: &str, more_dst: &str) -> String {
    format!(
        r#"{{"type": 0, "name": "J", "w": 1280, "h": 720,
"source": [{{"id": "s", "path": "a.png"}}],
"image": [{{"id": "i", "src": "s", "x": 0, "y": 0, "w": 10, "h": 10}}{more_images}],
"destination": [{{"id": "i", "dst": [{{"x": 0, "y": 0, "w": 10, "h": 10}}]}}{more_dst}]
}}"#
    )
}

/// A beatoraja Lua play skin with an image drawn; `top` runs first,
/// `more` once there are settings.
fn lua(top: &str, more: &str) -> String {
    format!(
        r#"{top}
local s = {{ type = 0, name = "L", w = 1280, h = 720,
  property = {{ {{ name = "Mode", item = {{ {{ name = "X", op = 910 }}, {{ name = "Y", op = 911 }} }} }} }} }}
if not skin_config then return s end
s.source = {{ {{ id = 1, path = "a.png" }} }}
s.image = {{ {{ id = "i", src = 1, x = 0, y = 0, w = 10, h = 10 }} }}
s.destination = {{ {{ id = "i", dst = {{ {{ x = 0, y = 0, w = 10, h = 10 }} }} }} }}
{more}
return s
"#
    )
}

#[test]
fn a_sound_skin_has_nothing_to_say() {
    let (_fx, r) = lr2("clean", "");
    assert_eq!(r.findings, [], "{:#?}", r.findings);
    assert_eq!(r.kind, Some(SkinType::Play7));
    let fx = Fixture::new("clean-json");
    fx.png("a.png", 64, 64);
    let r = fx.check(&fx.write("play.json", json("", "")));
    assert_eq!(r.findings, [], "{:#?}", r.findings);
    let r = fx.check(&fx.write("play.luaskin", lua("", "")));
    assert_eq!(r.findings, [], "{:#?}", r.findings);
}

#[test]
fn lr2_lines_are_said_with_their_line() {
    let cases: [(&str, &str, u32); 9] = [
        ("#SRC_IMAGE,0,0,0,0,10x,10,1,1,0,0\n", "field-not-number", 6),
        ("#FOO,1\n", "lr2-unsupported-command", 6),
        ("#IF,abc\n#ENDIF\n", "lr2-if-not-number", 6),
        ("\n#IF,950\n#ENDIF\n", "option-undeclared", 7),
        (
            "#SRC_NUMBER,0,0,0,0,50,10,5,1,0,0,71,0,3\n#DST_NUMBER,0,0,100,0,10,10,0,255,255,255,255\n",
            "number-too-few-frames",
            6,
        ),
        ("#DST_NOTE,9,0,30,0,20,400,0,255,255,255,255\n", "lane-out-of-mode", 6),
        (
            "#SRC_IMAGE,0,0,0,0,10,10,1,1,0,0\n#DST_IMAGE,0,0,0,0,10,10,0,255,255,255,255,7\n",
            "blend-unknown",
            7,
        ),
        ("#INCLUDE,nothere.csv\n", "include-missing", 6),
        ("#SRC_BAR_GRAPH,1,0,0,0,10,10,1,1,0,0\n", "lr2-bar-graph-type", 6),
    ];
    for (more, code, line) in cases {
        let (fx, r) = lr2(code, more);
        let f = found(&r, code);
        assert_eq!(
            (f.file.as_deref(), f.line),
            (Some(&*fx.path("play.lr2skin")), Some(line)),
            "{code}"
        );
    }
}

#[test]
fn lr2_files_are_said_where_they_are() {
    let (fx, r) = lr2("unclosed", "#IF,1\n");
    let f = found(&r, "lr2-unclosed-if");
    assert_eq!(
        (f.file.as_deref(), f.line),
        (Some(&*fx.path("play.lr2skin")), None)
    );

    // a destination before any source
    let fx = Fixture::new("nosrc");
    fx.png("a.png", 64, 64);
    let p = fx.write(
        "play.lr2skin",
        "#INFORMATION,0,T,me\n#RESOLUTION,1\n#IMAGE,a.png\n#DST_IMAGE,0,0,0,0,10,10,0,255,255,255,255\n\
#SRC_IMAGE,0,0,0,0,10,10,1,1,0,0\n#DST_IMAGE,0,0,0,0,10,10,0,255,255,255,255\n",
    );
    assert_eq!(found(&fx.check(&p), "dst-without-src").line, Some(4));

    // no #RESOLUTION
    let p = fx.write("guess.lr2skin", LR2.replace("#RESOLUTION,1\n", ""));
    found(&fx.check(&p), "resolution-guessed");

    // nothing to draw: not loaded, said once
    let p = fx.write("empty.lr2skin", "#INFORMATION,0,T,me\n");
    let r = fx.check(&p);
    assert_eq!(codes(&r), ["no-drawable-objects"]);

    // an include of itself
    let p = fx.write("self.lr2skin", format!("{LR2}#INCLUDE,b.csv\n"));
    fx.write("b.csv", "#INCLUDE,b.csv\n");
    let r = fx.check(&p);
    let f = found(&r, "include-limit");
    assert_eq!(
        (f.file.as_deref(), f.line),
        (Some(&*fx.path("b.csv")), Some(1))
    );

    // a .csv is not listed; nor what says no type
    let p = fx.write("play.csv", LR2);
    assert_eq!(codes(&fx.check(&p)), ["not-listed"]);
    let p = fx.write("none.lr2skin", LR2.replace("#INFORMATION,0,T,me\n", ""));
    assert!(codes(&fx.check(&p)).contains(&"not-listed"));
    // nor what is deeper than the list looks
    let p = fx.write("1/2/3/4/play.lr2skin", LR2);
    fx.png("1/2/3/4/a.png", 64, 64);
    assert_eq!(codes(&fx.check(&p)), ["not-listed"]);

    let r = fx.check(&fx.path("nothere.lr2skin"));
    assert_eq!(codes(&r), ["file-unreadable"]);
}

#[test]
fn images_are_said_of() {
    // outside the skins folder
    let (_fx, r) = lr2("outside", "#IMAGE,../../../x.png\n");
    assert_eq!(found(&r, "path-outside-skins").line, Some(6));
    // not there
    let (_fx, r) = lr2(
        "missing",
        "#IMAGE,nothere.png\n#SRC_IMAGE,0,1,0,0,10,10,1,1,0,0\n#DST_IMAGE,0,0,0,0,10,10,0,255,255,255,255\n",
    );
    found(&r, "image-missing");
    // a source of an image never declared
    let (_fx, r) = lr2(
        "undeclared",
        "#SRC_IMAGE,0,5,0,0,10,10,1,1,0,0\n#DST_IMAGE,0,0,0,0,10,10,0,255,255,255,255\n",
    );
    found(&r, "image-missing");
    // nothing draws from it
    let fx = Fixture::new("unused");
    fx.png("a.png", 64, 64);
    fx.png("b.png", 8, 8);
    let r = fx.check(&fx.write("play.lr2skin", format!("{LR2}#IMAGE,b.png\n")));
    assert!(found(&r, "image-unused").message.contains("b.png"));

    let cases: [(&str, Vec<u8>, &str); 4] = [
        (
            "broken",
            [&png(16, 16)[..33], b"garbage"].concat(),
            "image-undecodable",
        ),
        ("huge", png_head(40_000, 40_000), "image-too-large"),
        ("wide", png(4096, 8), "image-scaled-on-small-gpus"),
        ("video", b"not a video".to_vec(), "video-needs-ffmpeg"),
    ];
    for (name, bytes, code) in cases {
        let fx = Fixture::new(name);
        fx.png("a.png", 64, 64);
        let file = if code == "video-needs-ffmpeg" {
            "b.mp4"
        } else {
            "b.png"
        };
        fx.write(file, bytes);
        let more = format!(
            "#IMAGE,{file}\n#SRC_IMAGE,0,1,0,0,8,8,1,1,0,0\n#DST_IMAGE,0,0,0,0,8,8,0,255,255,255,255\n"
        );
        let r = fx.check(&fx.write("play.lr2skin", format!("{LR2}{more}")));
        assert_eq!(codes(&r), [code], "{name}: {:#?}", r.findings);
    }
}

#[test]
fn what_a_loaded_skin_draws_is_said_of() {
    let draw = |src: &str, dst: &str| {
        format!("#SRC_IMAGE,0,0,{src},1,1,0,0\n#DST_IMAGE,0,0,{dst},0,255,255,255,255\n")
    };
    let cases = [
        (draw("0,0,10,10", "5000,0,10,10"), "dst-offscreen"),
        (draw("0,0,10,10", "0,0,0,10"), "dst-zero-size"),
        (draw("0,0,100,100", "0,0,10,10"), "src-past-image-edge"),
        (draw("70,0,10,10", "0,0,10,10"), "src-outside-image"),
        (
            "#SRC_IMAGE,0,0,0,0,10,10,3,1,0,0\n#DST_IMAGE,0,0,0,0,10,10,0,255,255,255,255\n".into(),
            "src-grid-uneven",
        ),
        (
            "#SRC_IMAGE,0,0,0,0,10,10,1,1,0,0\n#DST_IMAGE,0,0,0,0,10,10,0,255,255,255,255,0,0,0,0,0,0,950\n".into(),
            "option-undeclared",
        ),
    ];
    for (more, code) in cases {
        let (_fx, r) = lr2(code, &more);
        let f = found(&r, code);
        assert_eq!(f.at.as_deref(), Some("object 1 (image)"), "{code}");
    }
    // a slider's knob moves onto the screen
    let (_fx, r) = lr2(
        "slider",
        "#SRC_SLIDER,0,0,0,0,10,10,1,1,0,0,2,500,1\n#DST_SLIDER,0,0,0,-400,10,10,0,255,255,255,255\n",
    );
    assert_eq!(r.findings, [], "{:#?}", r.findings);
}

#[test]
fn json_skins_are_said_of() {
    let fx = Fixture::new("json");
    fx.png("a.png", 64, 64);
    let p = fx.write("bad.json", r#"{"type": 0, "name": "#);
    assert!(codes(&fx.check(&p)).contains(&"json-invalid"));
    // a comma missing, read as beatoraja reads it
    let p = fx.write("comma.json", json("", "").replacen(r#""J","#, "\"J\"\n", 1));
    assert_eq!(codes(&fx.check(&p)), ["json-repaired"]);
    let p = fx.write(
        "unknown.json",
        json(
            "",
            r#", {"id": "nothing", "dst": [{"x": 0, "y": 0, "w": 1, "h": 1}]}"#,
        ),
    );
    let r = fx.check(&p);
    let f = found(&r, "unsupported-object");
    assert_eq!(f.at.as_deref(), Some("destination[1]"));
    let p = fx.write(
        "nosrc.json",
        json(
            r#", {"id": "j", "src": "t", "x": 0, "y": 0, "w": 1, "h": 1}"#,
            r#", {"id": "j", "dst": [{"x": 0, "y": 0, "w": 1, "h": 1}]}"#,
        ),
    );
    found(&fx.check(&p), "image-missing");
    let p = fx.write("inc.json", json("", r#", {"include": "nothere.json"}"#));
    found(&fx.check(&p), "include-missing");
    fx.write("f.ttf", "not a font");
    let font = r#"], "font": [{"id": "f", "path": "nothere.ttf"}], "text": [{"id": "t", "font": "f", "size": 10, "ref": 10}"#;
    let p = fx.write(
        "font.json",
        json(
            font,
            r#", {"id": "t", "dst": [{"x": 0, "y": 0, "w": 100, "h": 10}]}"#,
        ),
    );
    found(&fx.check(&p), "font-unreadable");
}

#[test]
fn lua_skins_are_said_of() {
    let fx = Fixture::new("lua");
    fx.png("a.png", 64, 64);
    let p = fx.write("syntax.luaskin", lua("", "s.x = = 1"));
    let r = fx.check(&p);
    let f = found(&r, "lua-error");
    assert_eq!((f.file.as_deref(), f.line), (Some(&*p), Some(8)));
    assert_eq!(r.errors(), 1, "{:#?}", r.findings);

    let p = fx.write(
        "runtime.luaskin",
        lua("", r#"s.destination[1].draw = function() error("no") end"#),
    );
    let r = fx.check(&p);
    let f = found(&r, "lua-runtime-error");
    assert_eq!(f.line, Some(8));
    assert!(!f.message.contains("traceback"), "{}", f.message);

    let p = fx.write("slow.luaskin", lua("while true do end", ""));
    assert!(codes(&fx.check(&p)).contains(&"lua-time-limit"));
    let p = fx.write(
        "big.luaskin",
        lua(r#"local t = string.rep("x", 1 << 30)"#, ""),
    );
    assert!(codes(&fx.check(&p)).contains(&"lua-memory-limit"));
}

#[test]
fn a_choice_that_fails_is_said_with_it() {
    let fx = Fixture::new("choice");
    fx.png("a.png", 64, 64);
    let p = fx.write(
        "play.luaskin",
        lua(
            "",
            r#"if skin_config.option["Mode"] == 911 then error("not with Y") end"#,
        ),
    );
    let r = fx.check(&p);
    let f = found(&r, "custom-option-combo-fails");
    assert_eq!(f.options, [[("Mode".to_string(), "Y".to_string())]]);
    let f = found(&r, "lua-error");
    assert_eq!(f.options, [[("Mode".to_string(), "Y".to_string())]]);
    // with Y given, it is the skin that fails
    let r = fx.check_with(&p, Sweep::EachChoice, &[("Mode", "Y")]);
    assert!(codes(&r).contains(&"load-failed") || codes(&r).contains(&"lua-error"));
    assert!(!codes(&r).contains(&"custom-option-combo-fails"));
    // checked with the defaults only, nothing is found
    assert_eq!(fx.check_with(&p, Sweep::Defaults, &[]).findings, []);
}

#[test]
fn too_many_combinations_are_checked_a_choice_at_a_time() {
    let fx = Fixture::new("sweep");
    fx.png("a.png", 64, 64);
    let p = fx.write(
        "play.luaskin",
        lua(
            "",
            r#"if skin_config.option["Mode"] == 911 then error("not with Y") end"#,
        ),
    );
    let r = fx.check_with(&p, Sweep::All { max: 1 }, &[]);
    found(&r, "sweep-capped");
    found(&r, "custom-option-combo-fails");
    let r = fx.check_with(&p, Sweep::All { max: 2 }, &[]);
    assert!(!codes(&r).contains(&"sweep-capped"));
    found(&r, "custom-option-combo-fails");
}

#[test]
fn every_combination_is_loaded_defaults_first() {
    let o = |name: &str, n: usize| crate::CustomOption {
        name: name.into(),
        first_id: 0,
        labels: (0..n).map(|k| format!("{name}{k}")).collect(),
        ops: Vec::new(),
        default: 0,
    };
    let opts = [o("A", 2), o("B", 3), o("C", 1)];
    let (sets, capped) = option_sets(&opts, &[], Sweep::All { max: 6 }, ALL_MAX);
    assert!(capped.is_none());
    assert_eq!(sets.len(), 6);
    assert_eq!(sets[0], []);
    let (sets, capped) = option_sets(&opts, &[], Sweep::All { max: 5 }, ALL_MAX);
    assert!(capped.unwrap().contains("each choice is loaded instead"));
    assert_eq!(sets.len(), 1 + 1 + 2);
    let given = [("B".to_string(), "B2".to_string())];
    let (sets, _) = option_sets(&opts, &given, Sweep::EachChoice, ALL_MAX);
    assert_eq!(sets, [vec![], vec![("A".to_string(), "A1".to_string())]]);
    assert_eq!(
        option_sets(&opts, &[], Sweep::Defaults, ALL_MAX).0,
        [Vec::<(String, String)>::new()]
    );
    // each choice too is loaded at most so many times, the defaults first
    let (sets, capped) = option_sets(&opts, &[], Sweep::EachChoice, 3);
    assert_eq!(sets.len(), 3);
    assert_eq!(sets[0], []);
    assert!(capped.unwrap().contains("4 option sets"));
    let (sets, capped) = option_sets(&opts, &[], Sweep::All { max: 100 }, 2);
    assert_eq!(sets.len(), 2);
    assert!(capped.is_some());
}

/// Each file a skin folder holds, with its bytes.
fn contents(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut out = BTreeMap::new();
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            out.extend(contents(&p));
        } else {
            out.insert(p.clone(), std::fs::read(&p).unwrap());
        }
    }
    out
}

#[test]
fn a_checked_skin_is_left_as_it_was() {
    let fx = Fixture::new("unchanged");
    fx.png("a.png", 64, 64);
    let p = fx.write(
        "play.luaskin",
        lua(
            r#"local f = io.open("written.txt", "w") if f then f:write("x") f:close() end
pcall(function() os.remove("a.png") end)"#,
            r#"s.destination[1].draw = function()
  local g = io.open("drawn.txt", "w") if g then g:write("x") g:close() end
  return true
end"#,
        ),
    );
    let lr2 = fx.write("play.lr2skin", LR2);
    let before = contents(&fx.root);
    fx.check(&p);
    fx.check_with(&p, Sweep::All { max: 4 }, &[]);
    fx.check(&lr2);
    assert_eq!(contents(&fx.root), before);
}

#[test]
fn a_check_changes_no_model() {
    let fx = Fixture::new("same");
    fx.png("a.png", 64, 64);
    fx.png("b.png", 4096, 8);
    let files = [
        fx.write("a.lr2skin", format!("{LR2}#FOO,1\n#IF,abc\n#ENDIF\n#SRC_IMAGE,0,1,0,0,8,8,1,1,0,0\n#DST_IMAGE,0,0,5000,0,8,8,0,255,255,255,255,7\n")),
        fx.write("b.lr2skin", LR2.replace("#RESOLUTION,1\n", "")),
        fx.write("c.json", json("", r#", {"id": "nothing", "dst": [{"x": 0, "y": 0, "w": 1, "h": 1}]}"#)),
        fx.write("d.json", json("", "").replacen(r#""J","#, "\"J\"\n", 1)),
        fx.write("e.luaskin", lua("", r#"s.destination[1].draw = function() error("no") end"#)),
    ];
    fx.write("b.csv", "#IMAGE,b.png\n");
    for p in files {
        same_when_checked(&p, &fx.root, &Still, &|p| {
            crate::image_size_with(p, &|_| None)
        });
    }
}

#[test]
fn a_report_as_json() {
    let fx = Fixture::new("json-report");
    fx.png("a.png", 64, 64);
    let p = fx.write("play.lr2skin", format!("{LR2}#FOO,1\n"));
    let j = fx.check(&p).to_json();
    let p = p.to_string_lossy().into_owned();
    assert_eq!(
        j,
        serde_json::json!({
            "file": p,
            "kind": "play7",
            "skins_root": fx.root.to_string_lossy(),
            "type": 0,
            "findings": [{
                "severity": "warning",
                "code": "lr2-unsupported-command",
                "message": "#FOO is not read: no LR2 command vibeBMS knows (a typo?)",
                "file": p,
                "line": 6,
                "at": null,
                "options": [],
            }],
        })
    );
}

#[test]
fn every_code_is_documented() {
    let docs = include_str!("../../../../docs/SKINS.md");
    for c in CODES {
        let row = format!("| `{}` | {} |", c.code, c.severity.name());
        assert!(docs.contains(&row), "docs/SKINS.md has no row {row}");
    }
}

fn args(a: &[&str]) -> Vec<String> {
    a.iter().map(|s| s.to_string()).collect()
}

#[test]
fn the_command_line() {
    let a = Args::parse(&args(&[
        "a.json",
        "--json",
        "--option",
        "Mode = Y",
        "--all-options=8",
        "--deny",
        "warnings",
        "b",
    ]))
    .unwrap();
    assert_eq!(a.paths, [PathBuf::from("a.json"), PathBuf::from("b")]);
    assert!(a.json && a.deny_warnings && a.decode && !a.quiet);
    assert_eq!(a.options, [("Mode".to_string(), "Y".to_string())]);
    assert_eq!(a.sweep, Sweep::All { max: 8 });
    assert_eq!(
        Args::parse(&args(&["a", "--all-options"])).unwrap().sweep,
        Sweep::All { max: ALL_MAX }
    );
    assert_eq!(
        Args::parse(&args(&["a", "--defaults"])).unwrap().sweep,
        Sweep::Defaults
    );
    assert_eq!(
        Args::parse(&args(&["a", "--skins-root=/s"]))
            .unwrap()
            .skins_root,
        Some(PathBuf::from("/s"))
    );
    for wrong in [
        &["a", "--frobnicate"][..],
        &[],
        &["a", "--defaults", "--each-option"],
        &["a", "--deny", "infos"],
        &["a", "--option", "Mode"],
        &["a", "--all-options=0"],
        &["a", "--skins-root"],
    ] {
        assert!(Args::parse(&args(wrong)).is_err(), "{wrong:?}");
    }
    assert!(Args::parse(&args(&["--help"])).unwrap().help);
}

/// `check` run as a command: (status, out, err).
fn run(a: &[&str], builtin: bool) -> (i32, String, String) {
    let tools = Tools {
        program: "vibebms-skin check",
        state: &Still,
        video_size: &|_| None,
        decode: &decode_image,
        skins_root: None,
        builtin,
    };
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let status = cli::run(&args(a), &tools, &mut out, &mut err, false);
    let s = |b: Vec<u8>| String::from_utf8(b).unwrap();
    (status, s(out), s(err))
}

#[test]
fn the_command_says_and_exits() {
    let fx = Fixture::new("cli");
    fx.png("a.png", 64, 64);
    let clean = fx.write("clean.lr2skin", LR2);
    let warned = fx.write("warned.lr2skin", format!("{LR2}#FOO,1\n"));
    let failed = fx.write("failed.lr2skin", format!("{LR2}#INCLUDE,nothere.csv\n"));
    // a part of a skin (no type) is not checked on its own
    fx.write("part.json", r#"{"image": []}"#);
    let s = |p: &Path| p.to_string_lossy().into_owned();

    let (status, out, _) = run(&[&s(&clean)], false);
    assert_eq!(
        (status, out.as_str()),
        (
            0,
            format!(
                "skins folder: {}\n0 errors, 0 warnings, 0 infos in 1 file\n",
                fx.root.display()
            )
            .as_str()
        )
    );
    let (status, out, _) = run(&[&s(&warned)], false);
    assert_eq!(status, 0);
    assert_eq!(
        out,
        format!(
            "skins folder: {}\n{}:6: warning[lr2-unsupported-command]: \
             #FOO is not read: no LR2 command vibeBMS knows (a typo?)\n\
             0 errors, 1 warning, 0 infos in 1 file\n",
            fx.root.display(),
            warned.display()
        )
    );
    assert_eq!(run(&[&s(&warned), "--deny", "warnings"], false).0, 1);
    assert_eq!(run(&[&s(&failed)], false).0, 1);
    assert_eq!(run(&[&s(&fx.path("nothere.lr2skin"))], false).0, 2);
    assert_eq!(run(&["--frobnicate"], false).0, 2);
    let (status, out, _) = run(&["--help"], false);
    assert_eq!(status, 0);
    assert!(out.contains("--deny warnings"));

    // a folder: its skin files
    let (status, out, _) = run(&[&s(&fx.root), "--json"], false);
    assert_eq!(status, 1);
    let j: serde_json::Value = serde_json::from_str(&out).unwrap();
    let files: Vec<&str> = (j["files"].as_array().unwrap().iter())
        .map(|f| f["file"].as_str().unwrap())
        .collect();
    assert_eq!(files, [s(&clean), s(&failed), s(&warned)]);
    assert_eq!(
        (
            j["version"].as_u64(),
            j["errors"].as_u64(),
            j["warnings"].as_u64()
        ),
        (Some(2), Some(1), Some(1))
    );

    // built-in skins are read where the game's files are
    let builtin = format!("{}/skins/default/play7.json", crate::fs::BUILTIN);
    let (status, out, _) = run(&[&builtin], false);
    assert_eq!(status, 1);
    assert!(out.contains("error[builtin-path]"), "{out}");
}

#[test]
fn lr2_commands_vibebms_leaves_out_are_infos() {
    let fx = Fixture::new("ignored");
    fx.png("a.png", 64, 64);
    let more: String = (crate::lr2::LR2_IGNORED.iter())
        .map(|c| format!("{c},0,0,0,0,10,10,1,1,0,0\n"))
        .collect();
    let p = fx.write(
        "play.lr2skin",
        format!("{LR2}{more}#DST_README,0,0,0,0,10,10\n"),
    );
    let r = fx.check(&p);
    assert!(
        (r.findings.iter())
            .all(|f| f.code == "lr2-ignored-command" && f.severity == Severity::Info),
        "{:#?}",
        r.findings
    );
    assert_eq!(r.findings.len(), crate::lr2::LR2_IGNORED.len());
    let s = p.to_string_lossy().into_owned();
    assert_eq!(run(&[&s, "--deny", "warnings"], false).0, 0);

    // what is no LR2 command is a warning
    let (_fx, r) = lr2("typo", "#IMAEG,a.png\n");
    assert_eq!(found(&r, "lr2-unsupported-command").line, Some(6));
    // a bar graph type not drawn is an info
    let (_fx, r) = lr2("graph", "#SRC_BAR_GRAPH,1,0,0,0,10,10,1,1,0,0\n");
    assert_eq!(found(&r, "lr2-bar-graph-type").severity, Severity::Info);
}

#[test]
fn number_fields_are_those_read() {
    for more in [
        // a comment after the fields
        "#SRC_IMAGE,0,0,0,0,10,10,1,1,0,0,//x1.5 wide\n",
        "#SRC_IMAGE,0,0,0,0,10,10,1,1,0,0, // 2x\n",
        // fields past those the command reads
        "#SRC_IMAGE,0,0,0,0,10,10,1,1,0,0,0,x1.5\n",
        // lines an #IF leaves out
        "#IF,abc\n#SRC_IMAGE,0,0,0,0,10x,10,1,1,0,0\n#ENDIF\n",
    ] {
        let (_fx, r) = lr2("fields", more);
        assert!(
            !codes(&r).contains(&"field-not-number"),
            "{more}: {:#?}",
            r.findings
        );
    }
    // a command not read, its fields neither
    let (_fx, r) = lr2("fields-unread", "#SRC_README,0,0,0,0,10x,10,1,1,0,0\n");
    assert_eq!(codes(&r), ["lr2-ignored-command"]);
}

/// A folder of the test's own below the temporary folder, removed when
/// dropped.
struct Tree(PathBuf);

impl Tree {
    fn new(name: &str) -> Tree {
        let d = std::env::temp_dir().join(format!("vibebms-check-{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&d).ok();
        std::fs::create_dir_all(&d).unwrap();
        Tree(d)
    }

    fn write(&self, rel: &str, data: impl AsRef<[u8]>) -> PathBuf {
        let p = self.0.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, data).unwrap();
        p
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

/// `p` checked with the skins folder guessed.
fn check_guessed(p: &Path) -> Report {
    let mut o = CheckOptions::new(&Still);
    o.decode = Some(&decode_image);
    check_file(p, &o)
}

#[test]
fn the_skins_folder_is_the_games() {
    // LR2: the theme folder, which LR2files\Theme\ paths name
    let t = Tree::new("root-lr2");
    t.write("LR2files/Theme/Mine/img/a.png", png(64, 64));
    let skin = LR2.replace("#IMAGE,a.png", "#IMAGE,LR2files\\Theme\\Mine\\img\\a.png");
    let p = t.write("LR2files/Theme/Mine/play/play7.lr2skin", &skin);
    let r = check_guessed(&p);
    assert_eq!(r.skins_root, t.0.join("LR2files/Theme"));
    assert_eq!(r.findings, [], "{:#?}", r.findings);
    // a theme copied elsewhere: above the theme its paths name
    let p = t.write("copied/Mine/play/play7.lr2skin", &skin);
    t.write("copied/Mine/img/a.png", png(64, 64));
    assert_eq!(super::theme_root(&p), Some(t.0.join("copied")));
    let r = check_guessed(&p);
    assert_eq!(r.skins_root, t.0.join("copied"));
    assert_eq!(r.findings, [], "{:#?}", r.findings);

    // beatoraja: its skin folder, which a skin's ../ paths stay in
    let t = Tree::new("root-beatoraja");
    t.write("skin/common/a.png", png(64, 64));
    let p = t.write(
        "skin/mine/play.json",
        json("", "").replace("\"a.png\"", "\"../common/a.png\""),
    );
    let r = check_guessed(&p);
    assert_eq!(r.skins_root, t.0.join("skin"));
    assert_eq!(r.findings, [], "{:#?}", r.findings);
    assert_eq!(
        r.to_json()["skins_root"],
        t.0.join("skin").to_string_lossy().as_ref()
    );

    // built-in skins: their own folder, as the game reads them
    let builtin = Path::new(crate::fs::BUILTIN).join("skins/default/play7.json");
    assert_eq!(skins_root_of(&builtin), builtin.parent().unwrap());

    // a folder named: its skins folder, or the one above a skin's own
    let t = Tree::new("root-folder");
    t.write("all/mine/a.png", png(64, 64));
    let p = t.write("all/mine/play.lr2skin", LR2);
    let s = |p: &Path| p.to_string_lossy().into_owned();
    let root = |out: &str| {
        let j: serde_json::Value = serde_json::from_str(out).unwrap();
        j["files"][0]["skins_root"].as_str().unwrap().to_string()
    };
    let (status, out, _) = run(&[&s(p.parent().unwrap()), "--json"], false);
    assert_eq!((status, root(&out)), (0, s(&t.0.join("all"))));
    let deeper = t.write("deep/mine/play/play.lr2skin", LR2);
    t.write("deep/mine/play/a.png", png(64, 64));
    let (status, out, _) = run(&[&s(&t.0.join("deep")), "--json"], false);
    assert_eq!(
        (status, root(&out)),
        (0, s(&t.0.join("deep"))),
        "{deeper:?}"
    );
}

#[cfg(unix)]
#[test]
fn the_games_skins_folder_is_found_through_links() {
    let t = Tree::new("below");
    let skin = t.write("real/skins/mine/play.lr2skin", LR2);
    std::os::unix::fs::symlink(t.0.join("real"), t.0.join("link")).unwrap();
    let linked = t.0.join("link/skins/mine/play.lr2skin");
    let root = t.0.join("real/skins");
    assert_eq!(cli::below(&linked, &root), Some(t.0.join("link/skins")));
    assert_eq!(cli::below(&skin, &root), Some(root.clone()));
    assert_eq!(cli::below(&skin, &t.0.join("link/skins/mine/play")), None);
}

#[cfg(unix)]
#[test]
fn a_folder_is_walked_once() {
    let fx = Fixture::new("walk");
    fx.png("a.png", 64, 64);
    let p = fx.write("play.lr2skin", LR2);
    // links back to the folder and above it
    std::os::unix::fs::symlink(fx.path(""), fx.path("again")).unwrap();
    std::os::unix::fs::symlink(&fx.root, fx.path("sub/up")).unwrap_or_else(|_| {
        std::fs::create_dir_all(fx.path("sub")).unwrap();
        std::os::unix::fs::symlink(&fx.root, fx.path("sub/up")).unwrap()
    });
    let files = cli::skin_files(&fx.root, &|_| fx.root.clone());
    assert_eq!(files, [p]);
}

#[cfg(unix)]
#[test]
fn includes_are_read_inside_the_skins_folder() {
    let fx = Fixture::new("linked-include");
    fx.png("a.png", 64, 64);
    let outside = fx.root.parent().unwrap().join("outside.csv");
    std::fs::write(&outside, "#IMAGE,a.png\n").unwrap();
    std::os::unix::fs::symlink(&outside, fx.path("in.csv")).unwrap();
    let r = fx.check(&fx.write("play.lr2skin", format!("{LR2}#INCLUDE,in.csv\n")));
    assert_eq!(codes(&r), ["path-outside-skins"], "{:#?}", r.findings);
    // a skin's folder kept elsewhere: what is in it is read
    let kept = fx.root.parent().unwrap().join("kept");
    std::fs::create_dir_all(&kept).unwrap();
    std::fs::write(kept.join("a.png"), png(64, 64)).unwrap();
    std::fs::write(kept.join("part.csv"), "#FOO,1\n").unwrap();
    std::fs::write(
        kept.join("play.lr2skin"),
        format!("{LR2}#INCLUDE,part.csv\n"),
    )
    .unwrap();
    std::os::unix::fs::symlink(&kept, fx.root.join("kept")).unwrap();
    let r = fx.check(&fx.root.join("kept/play.lr2skin"));
    let f = found(&r, "lr2-unsupported-command");
    assert_eq!(f.file.as_deref(), Some(&*fx.root.join("kept/part.csv")));
}

#[test]
fn the_loads_are_limited() {
    let fx = Fixture::new("limits");
    fx.png("a.png", 64, 64);
    let p = fx.write("play.luaskin", lua("", ""));
    let mut o = CheckOptions::new(&Still);
    o.skins_root = Some(fx.root.clone());
    o.max_loads = 1;
    let r = check_file(&p, &o);
    assert_eq!(codes(&r), ["sweep-capped"]);
    o.max_loads = ALL_MAX;
    o.time_limit = std::time::Duration::ZERO;
    let r = check_file(&p, &o);
    assert_eq!(codes(&r), ["check-time-limit"]);
    // the defaults are loaded all the same
    o.options = vec![];
    let p = fx.write("bad.luaskin", lua("", r#"error("broken")"#));
    assert_eq!(
        codes(&check_file(&p, &o)),
        ["check-time-limit", "lua-error"]
    );
}

#[test]
fn every_option_set_is_said() {
    let fx = Fixture::new("sets");
    fx.png("a.png", 64, 64);
    let p = fx.write(
        "play.luaskin",
        lua(
            "",
            r#"if skin_config.option["Mode"] ~= 910 then s.destination[1].dst[1].w = 0 end"#,
        )
        .replace(
            r#"{ name = "Y", op = 911 }"#,
            r#"{ name = "Y", op = 911 }, { name = "Z", op = 912 }"#,
        ),
    );
    let r = fx.check_with(&p, Sweep::All { max: 8 }, &[]);
    let f = found(&r, "dst-zero-size");
    let set = |c: &str| vec![("Mode".to_string(), c.to_string())];
    assert_eq!(f.options, [set("Y"), set("Z")]);
    assert_eq!(
        r.to_json()["findings"][0]["options"],
        serde_json::json!([[{"name": "Mode", "choice": "Y"}], [{"name": "Mode", "choice": "Z"}]])
    );
    let mut out = Vec::new();
    r.write_human(&mut out, false, false).unwrap();
    let out = String::from_utf8(out).unwrap();
    assert!(
        out.ends_with("  with options: Mode = Y; Mode = Z\n"),
        "{out}"
    );
}

#[test]
fn what_a_skin_says_is_written_on_its_line() {
    let (_fx, r) = lr2("escaped", "#FO\x1b[2JO,1\n#BA\u{202e}R,1\n");
    let mut out = Vec::new();
    r.write_human(&mut out, false, false).unwrap();
    let out = String::from_utf8(out).unwrap();
    assert!(!out.contains('\x1b') && !out.contains('\u{202e}'), "{out}");
    assert!(
        out.contains("#FO\\u{1b}[2JO") && out.contains("#BA\\u{202e}R"),
        "{out}"
    );
    assert_eq!(plain("a\nb\rc\td"), "a\\nb\\rc d");
}

#[test]
fn src_rectangles_past_the_edge() {
    // the whole image (-1)
    let (_fx, r) = lr2(
        "whole",
        "#SRC_IMAGE,0,0,0,0,-1,-1,1,1,0,0\n#DST_IMAGE,0,0,0,0,10,10,0,255,255,255,255\n",
    );
    assert_eq!(r.findings, [], "{:#?}", r.findings);
    let (_fx, r) = lr2(
        "edge",
        "#SRC_IMAGE,0,0,60,60,10,10,1,1,0,0\n#DST_IMAGE,0,0,0,0,10,10,0,255,255,255,255\n",
    );
    assert_eq!(found(&r, "src-past-image-edge").severity, Severity::Info);
}

#[test]
fn the_command_line_edges() {
    for wrong in [
        &["a", "--json=x"][..],
        &["a", "--quiet=1"],
        &["a", "--all-options", "300"],
        &["a", "--skins-root", "--json"],
        &["a", "--max-loads", "0"],
        &["a", "--time-limit", "x"],
        &["a", "-x"],
    ] {
        assert!(Args::parse(&args(wrong)).is_err(), "{wrong:?}");
    }
    let a = Args::parse(&args(&["--all-options=300", "--", "--json", "300"])).unwrap();
    assert_eq!(a.sweep, Sweep::All { max: 300 });
    assert_eq!(a.paths, [PathBuf::from("--json"), PathBuf::from("300")]);
    assert!(!a.json);
    let a = Args::parse(&args(&["a", "--max-loads", "9", "--time-limit=2"])).unwrap();
    assert_eq!((a.max_loads, a.time_limit.as_secs()), (9, 2));

    let fx = Fixture::new("cli-edges");
    fx.png("a.png", 64, 64);
    let s = |p: &Path| p.to_string_lossy().into_owned();
    let p = s(&fx.write("play.luaskin", lua("", "")));
    // options the skins do not have
    let (status, _, err) = run(&[&p, "--option", "Mood=Y"], false);
    assert_eq!(status, 2);
    assert!(err.contains("has an option \"Mood\""), "{err}");
    let (status, _, err) = run(&[&p, "--option", "Mode=W"], false);
    assert_eq!(status, 2);
    assert!(err.contains("no choice \"W\""), "{err}");
    assert_eq!(run(&[&p, "--option", "Mode=Y"], false).0, 0);
    // nothing to check
    let empty = fx.root.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    let (status, _, err) = run(&[&s(&empty)], false);
    assert_eq!(status, 2);
    assert!(err.contains("no skin files in it"), "{err}");
}

#[test]
fn a_check_that_fails_is_said_of_its_file() {
    let o = CheckOptions::new(&Still);
    let r = cli::panic_report(Path::new("/s/t/play.lr2skin"), &o);
    assert_eq!(codes(&r), ["reader-panic"]);
    assert_eq!(r.skins_root, Path::new("/s/t"));
}

#[test]
fn files_in_an_archive_are_there() {
    let fx = Fixture::new("dxa");
    fx.png("a.png", 64, 64);
    fx.write("pack.dxa", crate::formats::dxa::tests::archive());
    assert!(crate::fs::is_there(&fx.path("pack/a.txt")));
    assert!(!crate::fs::is_there(&fx.path("pack/none.txt")));
    // there, but no image
    let r = fx.check(&fx.write(
        "play.lr2skin",
        format!("{LR2}#IMAGE,pack/a.txt\n#SRC_IMAGE,0,1,0,0,8,8,1,1,0,0\n#DST_IMAGE,0,0,0,0,8,8,0,255,255,255,255\n"),
    ));
    assert_eq!(codes(&r), ["image-undecodable"], "{:#?}", r.findings);
}
