//! The skins compiled into the game load, and fit what the game does
//! with them (the scenes that choose them, the touch layouts they leave
//! room for).

use crate::gfx::Rect;
use crate::platform::vfs;
use crate::skin::*;
use std::collections::HashMap;
use std::path::Path;

/// `beatoraja::load_with` with only options chosen, for a skin in a folder
/// of its own (built-in skins read the game's own files: [`install`]).
fn load(
    path: &Path,
    user_options: &HashMap<i32, bool>,
    image_size: &dyn Fn(&Path) -> Option<(u32, u32)>,
) -> Result<Skin, String> {
    install();
    let user = UserSettings {
        options: user_options.clone(),
        ..Default::default()
    };
    beatoraja::load_with(path, path.parent().unwrap(), &user, None, image_size)
}

#[test]
fn builtin_result_skin_loads() {
    let path = crate::scene::skinned::default_skin(SkinType::Result, false).unwrap();
    let sk = load(&path, &HashMap::new(), &crate::skin::image_size).unwrap();
    assert_eq!(sk.kind, SkinType::Result);
    assert!(sk.images.iter().all(Option::is_some));
    let graphs = sk
        .objects
        .iter()
        .filter(|o| {
            matches!(
                &o.kind,
                Kind::Graph(Graph::Gauge(GaugeGraph { colors: None, .. }))
                    | Kind::Graph(Graph::Timing(TimingGraph { colors: None, .. }))
            )
        })
        .count();
    // our own skin asks for the built-in graph look
    assert_eq!(graphs, 2);
    assert!(sk
        .objects
        .iter()
        .any(|o| matches!(&o.kind, Kind::ImageSet { srcs, id: 370 } if srcs.len() == 11)));
}

#[test]
fn builtin_select_skins_load() {
    for portrait in [false, true] {
        let path = crate::scene::skinned::default_skin(SkinType::Select, portrait).unwrap();
        let sk = load(&path, &HashMap::new(), &crate::skin::image_size).unwrap();
        assert_eq!(sk.kind, SkinType::Select);
        let sl = sk.songlist.as_ref().expect("songlist");
        assert!(sl.off.len() > 10 && sl.off.len() == sl.on.len());
        // a body for each bar type, vibeBMS's too
        assert_eq!(
            sl.body.iter().flatten().count(),
            crate::skin::BAR_VIRTUAL + 1
        );
        assert!(sl.text.is_some() && sl.level.len() == 7 && sl.lamp.len() == 11);
        assert!(sl.folder_text.is_some() && sl.count.is_some() && sl.graph.is_some());
        // the IR lamp beside the player's
        assert!(sl.my_lamp.len() == 11 && sl.rival_lamp.len() == 11);
        // the tabs (stepped by halves), back, settings, the song's charts,
        // the buttons, the search box and the panel buttons are clickable
        let acts: std::collections::HashSet<_> = sk.objects.iter().filter_map(|o| o.act).collect();
        for act in [
            9900, 9009, 9910, 9914, 8, 9901, 16, 9902, 9903, 9905, 1, 3, 4, 5, 6, 7,
        ] {
            assert!(acts.contains(&(act, 0)), "{act}");
        }
        for tab in [10, 11, 12] {
            assert!(acts.contains(&(tab, 2)), "{tab}");
        }
        // each panel's page loads when the panel is first drawn
        assert_eq!(sk.lazy_images.len(), 8, "{:?}", sk.lazy_images);
        let path = crate::scene::skinned::default_skin(SkinType::Result, portrait).unwrap();
        assert!(load(&path, &HashMap::new(), &crate::skin::image_size).is_ok());
    }
}

/// No built-in image is over 2048 on a side: a GPU that allows no more
/// (WebGL2's least) would draw it scaled down and blurred.
#[test]
fn builtin_images_fit_small_gpus() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/builtin/skins/default");
    for e in std::fs::read_dir(&dir).unwrap() {
        let p = e.unwrap().path();
        if p.extension().is_some_and(|x| x == "png") {
            let (w, h) = image::image_dimensions(&p).unwrap();
            assert!(w <= 2048 && h <= 2048, "{}: {w}x{h}", p.display());
        }
    }
}

#[test]
fn builtin_default_skins_load() {
    use crate::scene::play::choice::default_skin;
    use vibebms_core::PlayMode;
    let size = |p: &Path| {
        let b = vfs::read(p).ok()?;
        image::ImageReader::new(std::io::Cursor::new(b))
            .with_guessed_format()
            .ok()?
            .into_dimensions()
            .ok()
    };
    for mode in PlayMode::ALL {
        for (p2, portrait, touch) in [
            (false, false, false),
            (true, false, false),
            (false, true, false),
            (true, true, false),
            (false, false, true),
            (true, false, true),
        ] {
            let path = default_skin(mode, p2, portrait, touch);
            let sk = load(&path, &HashMap::new(), &size)
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            assert_eq!(sk.kind.mode(), Some(mode), "{}", path.display());
            assert_eq!(sk.lanes.len(), mode.lane_count());
            assert!(sk
                .lanes
                .iter()
                .all(|l| l.rect.is_some() && l.note.is_some()));
            assert!(sk.images.iter().all(Option::is_some), "{}", path.display());
            assert!(sk.judges[0].judge.iter().all(Option::is_some));
            assert_eq!(sk.bar_lines.len(), mode.players(), "{}", path.display());
            if mode.is_double() {
                assert!(sk.judges[1].judge.iter().all(Option::is_some));
            }
        }
    }
}

#[test]
fn builtin_battle_skins_load() {
    use crate::scene::play::choice::battle_skin;
    use vibebms_core::PlayMode;
    for (mode, kind) in [
        (PlayMode::Beat14K, SkinType::Battle7),
        (PlayMode::Beat10K, SkinType::Battle5),
    ] {
        for touch in [false, true] {
            let path = battle_skin(mode, touch);
            let sk = load(&path, &HashMap::new(), &crate::skin::image_size)
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            assert_eq!(sk.kind, kind);
            assert_eq!(sk.kind.battle_pair().and_then(|t| t.mode()), Some(mode));
            assert_eq!(sk.lanes.len(), mode.lane_count());
            // a gauge for each side, a judge region for each
            let sides: Vec<usize> = sk
                .objects
                .iter()
                .filter_map(|o| match o.kind {
                    Kind::Gauge { side, .. } => Some(side),
                    _ => None,
                })
                .collect();
            assert_eq!(sides, vec![0, 1], "{}", path.display());
            assert!(sk.judges[1].judge.iter().all(Option::is_some));
        }
    }
}

#[test]
fn builtin_perspective_skins_load_and_reflow() {
    use crate::scene::play::choice::perspective_skin;
    use vibebms_core::PlayMode;
    let size = |p: &Path| {
        let b = vfs::read(p).ok()?;
        image::ImageReader::new(std::io::Cursor::new(b))
            .with_guessed_format()
            .ok()?
            .into_dimensions()
            .ok()
    };
    for mode in PlayMode::ALL {
        for portrait in [false, true] {
            let path = perspective_skin(mode, portrait);
            let mut sk = load(&path, &HashMap::new(), &size)
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            assert!(sk.perspective, "{}", path.display());
            // the touch zones are hidden unless the TOUCH AREA option shows them
            let area = crate::perspective::touch_area_opacity;
            assert_eq!(area(&sk.options_on, 0.85), 0.0, "{}", path.display());
            let half = load(&path, &HashMap::from([(962, true)]), &size).unwrap();
            assert_eq!(area(&half.options_on, 0.85), 0.5, "{}", path.display());
            assert_eq!(sk.kind.mode(), Some(mode));
            assert_eq!(sk.lanes.len(), mode.lane_count());
            assert_eq!(sk.width > sk.height, !portrait);
            assert!(sk.images.iter().all(Option::is_some), "{}", path.display());
            assert!(sk.objects.iter().any(|o| matches!(o.kind, Kind::Notes)));
            assert!(sk.objects.iter().all(|o| o.dst.anchor.is_some()));
            // START / SELECT's corners are left free
            let (w, h) = (sk.width, sk.height);
            for right in [false, true] {
                for [x, y, bw, bh] in crate::perspective::system_buttons(w, h, right) {
                    let b = Rect::new(x, y, bw, bh);
                    for o in &sk.objects {
                        let Some(k) = o.dst.keys.first() else {
                            continue;
                        };
                        let r = k.rect;
                        let full = r.w >= w && r.h >= h;
                        let apart = r.right() <= b.x
                            || r.x >= b.right()
                            || r.bottom() <= b.y
                            || r.y >= b.bottom();
                        assert!(full || apart, "{}: {r:?}", path.display());
                    }
                }
            }
            // the panels around the lanes stay clear of them on the
            // screens the skin is reflowed to
            let aspects: &[f32] = if portrait {
                &[9.0 / 16.0, 9.0 / 19.5, 3.0 / 4.0]
            } else {
                &[16.0 / 9.0, 19.5 / 9.0, 4.0 / 3.0, 16.0 / 10.0, 2.4]
            };
            for &aspect in aspects {
                let (rw, rh) = crate::perspective::reflowed_size(w, h, aspect);
                let mut re = sk.clone();
                re.reflow(rw, rh);
                // the scratch on either side (1P, 2P)
                let fans: Vec<_> = [false, true]
                    .into_iter()
                    .flat_map(|side2| {
                        crate::perspective::layout(mode, side2, rw, rh, &Default::default())
                    })
                    .collect();
                for o in &re.objects {
                    let (Some(k), Some(a)) = (o.dst.keys.first(), o.dst.anchor) else {
                        continue;
                    };
                    let r = k.rect;
                    // the background, and what is shown over the lanes
                    // (judgements, READY, the hi-speed panel)
                    if r.w >= rw || a[1] == 0.5 || o.dst.timer != 0 {
                        continue;
                    }
                    for f in &fans {
                        let yb = r.bottom().min(f.bottom);
                        let Some(d) = f.depth(yb).filter(|_| yb > f.y(1.0)) else {
                            continue;
                        };
                        let (x0, x1) = (f.point(0.0, d)[0], f.point(1.0, d)[0]);
                        assert!(
                            r.right() <= x0 || r.x >= x1,
                            "{} at {rw}x{rh}: {r:?} over the lanes ({x0}..{x1} at {yb})",
                            path.display()
                        );
                    }
                }
            }
            // a taller screen: the background stretches, the bottom
            // half's objects come down with the lanes
            let bg = sk.objects[0].dst.keys[0].rect;
            let judge = sk.judges[0].judge[0].as_ref().unwrap().1.keys[2].rect;
            sk.reflow(w, h + 200.0);
            assert_eq!(sk.height, h + 200.0);
            let bg2 = sk.objects[0].dst.keys[0].rect;
            assert_eq!((bg2.y, bg2.h), (bg.y, bg.h + 200.0));
            let judge2 = sk.judges[0].judge[0].as_ref().unwrap().1.keys[2].rect;
            assert_eq!(judge2.y, judge.y + 100.0);
        }
    }
}

/// The built-in skins, files the skin list shows.
fn builtin_skin_files() -> Vec<std::path::PathBuf> {
    install();
    let disk = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/builtin/skins/default");
    let dir = Path::new(vfs::BUILTIN).join("skins/default");
    let mut files: Vec<_> = std::fs::read_dir(disk)
        .unwrap()
        .map(|e| dir.join(e.unwrap().file_name()))
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    files.sort();
    assert!(files.len() > 40, "{files:?}");
    files
}

/// A check of each built-in skin, as `vibebms skin check` does it, finds
/// no error and no warning, with each choice of their options.
#[test]
fn builtin_skins_check_clean() {
    use vibebms_skin::check::{check_file, CheckOptions};
    let decode = |p: &Path| {
        crate::gfx::load_picture(p, &|_| {})
            .map(|pic| (pic.w, pic.h))
            .ok_or_else(|| "not decoded".to_string())
    };
    let mut o = CheckOptions::new(&crate::scene::skinselect::PreviewState);
    o.video_size = &crate::gfx::video::size;
    o.decode = Some(&decode);
    for p in builtin_skin_files() {
        let r = check_file(&p, &o);
        let bad: Vec<_> = (r.findings.iter())
            .filter(|f| f.severity >= vibebms_skin::findings::Severity::Warning)
            .collect();
        assert!(bad.is_empty(), "{}: {bad:#?}", p.display());
    }
}

/// A check loads the built-in skins to the model the game loads.
#[test]
fn a_check_loads_the_builtin_skins_as_the_game_does() {
    for p in builtin_skin_files() {
        vibebms_skin::check::same_when_checked(
            &p,
            p.parent().unwrap(),
            &crate::scene::skinselect::PreviewState,
            &crate::skin::image_size,
        );
    }
}
