//! The made-up world a skin is previewed in (`vibebms skin render`): the
//! game's own scenes on a temporary data folder, with default settings in
//! English, a small song list and the test bot's chart, and the skin
//! chosen for its screen; each drawn at a time of its own clock into a
//! batch, as `scene/skinned/frames.rs` draws them.

use crate::ctx::Ctx;
use crate::gfx::text::Text;
use crate::gfx::{Batch, Draw, Gfx};
use crate::library::{BestScore, RecordKey, Song};
use crate::paths::Paths;
use crate::platform::{Duration, Instant};
use crate::scene::play::{PlayRequest, PlayScene};
use crate::scene::result::{ResultData, ResultScene};
use crate::scene::select::{Bar, Node, SelectScene};
use crate::scene::Scene;
use crate::skin::SkinType;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use vibebms_core::bot;
use vibebms_core::gauge::GaugeAutoShift;
use vibebms_core::play::{build_chart, build_engine};
use vibebms_core::score::{Assist, ClearType};
use vibebms_core::{LnType, PlayMode};

/// The screens a skin can be previewed on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PreviewScreen {
    Select,
    /// A play of the bot's chart of this many keys (5, 7, 10, 14), by
    /// autoplay.
    Play(usize),
    Result,
}

impl PreviewScreen {
    /// The screen a skin of `kind` is shown on, if it can be previewed.
    pub fn of(kind: SkinType) -> Result<PreviewScreen, String> {
        Ok(match kind {
            SkinType::Select => PreviewScreen::Select,
            SkinType::Result => PreviewScreen::Result,
            SkinType::Play5 => PreviewScreen::Play(5),
            SkinType::Play7 => PreviewScreen::Play(7),
            SkinType::Play10 => PreviewScreen::Play(10),
            SkinType::Play14 => PreviewScreen::Play(14),
            k => {
                return Err(format!(
                    "a {} skin cannot be previewed yet (select, result, and play of 5, 7, 10 \
                     and 14 keys can)",
                    vibebms_skin::check::kind_name(k)
                ))
            }
        })
    }

    /// Its name on the command line.
    pub fn name(self) -> &'static str {
        match self {
            PreviewScreen::Select => "select",
            PreviewScreen::Play(_) => "play",
            PreviewScreen::Result => "result",
        }
    }

    /// The skin type whose `config.skins` entry it is drawn with.
    fn kind(self) -> SkinType {
        match self {
            PreviewScreen::Select => SkinType::Select,
            PreviewScreen::Result => SkinType::Result,
            PreviewScreen::Play(5) => SkinType::Play5,
            PreviewScreen::Play(10) => SkinType::Play10,
            PreviewScreen::Play(14) => SkinType::Play14,
            PreviewScreen::Play(_) => SkinType::Play7,
        }
    }

    /// The keys of the chart played (and shown on the result).
    fn keys(self) -> usize {
        match self {
            PreviewScreen::Play(k) => k,
            _ => 7,
        }
    }
}

/// What a preview is made of.
pub struct Sample<'a> {
    pub skin: &'a Path,
    pub skins_root: PathBuf,
    pub screen: PreviewScreen,
    /// Custom options chosen, (name, choice).
    pub options: &'a [(String, String)],
    pub size: (u32, u32),
    /// The time on the screen's clock (from its start; a play's from its
    /// lead-in).
    pub time: Duration,
}

/// The date and time the screens' clocks show, and skins' scripts read:
/// 2026-06-01 12:00:00 UTC, a Monday at noon.
pub const CLOCK: i64 = 1_780_315_200;

/// While it is held, skins loaded on this thread are loaded the same each
/// time and the clocks show [`CLOCK`] ([`vibebms_skin::fixed`]).
pub struct Fixed(Option<i64>);

impl Fixed {
    pub fn on() -> Fixed {
        Fixed(vibebms_skin::fixed::set(Some(CLOCK)))
    }
}

impl Drop for Fixed {
    fn drop(&mut self) {
        vibebms_skin::fixed::set(self.0);
    }
}

/// A temporary data folder, removed when dropped.
struct TempRoot(PathBuf);

impl TempRoot {
    /// A new folder in the system's temporary one, by a name no other
    /// program knows before it is made, and on Unix its owner's alone.
    fn new() -> Result<TempRoot, String> {
        let mut random = [0u8; 8];
        getrandom::fill(&mut random)
            .map_err(|e| format!("cannot name a temporary folder ({e})"))?;
        let name = format!("vibebms-skin-render-{}", vibebms_core::hex(&random));
        let dir = std::env::temp_dir().join(name);
        #[cfg(unix)]
        let made = std::os::unix::fs::DirBuilderExt::mode(&mut std::fs::DirBuilder::new(), 0o700)
            .create(&dir);
        #[cfg(not(unix))]
        let made = std::fs::create_dir(&dir);
        made.map_err(|e| format!("{}: cannot make the folder ({e})", dir.display()))?;
        Ok(TempRoot(dir))
    }
}

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The play mode of a chart of `keys` keys (5, 7, 10, 14).
fn mode(keys: usize) -> PlayMode {
    match keys {
        5 => PlayMode::Beat5K,
        10 => PlayMode::Beat10K,
        14 => PlayMode::Beat14K,
        _ => PlayMode::Beat7K,
    }
}

/// The songs of the list (their charts the bot's, at `root/songs/<n>`).
fn songs(root: &Path, keys: usize) -> Result<Vec<Song>, String> {
    let one = |n: usize, title: &str, level: &str, difficulty: i32| -> Result<Song, String> {
        let dir = root.join(format!("songs/{n}"));
        let chart = dir.join("chart.bme");
        let head = format!(
            "#TITLE {title}\n#SUBTITLE [ANOTHER]\n#ARTIST Composer\n#SUBARTIST obj: Charter\n\
             #GENRE SAMPLE\n#PLAYLEVEL {level}\n#DIFFICULTY {difficulty}\n"
        );
        std::fs::create_dir_all(&dir)
            .and_then(|()| std::fs::write(&chart, head + &bot::chart_text(keys, 21 + n as i64)))
            .map_err(|e| format!("{}: cannot write a sample chart ({e})", chart.display()))?;
        Ok(Song {
            path: chart.to_string_lossy().into_owned(),
            folder: dir.to_string_lossy().into_owned(),
            md5: format!("{n:032x}"),
            sha256: format!("{n:064x}"),
            title: title.into(),
            subtitle: "[ANOTHER]".into(),
            artist: "Composer".into(),
            subartist: "obj: Charter".into(),
            genre: "SAMPLE".into(),
            level: level.into(),
            difficulty,
            mode: mode(keys),
            min_bpm: 120.0,
            max_bpm: 180.0,
            main_bpm: 150.0,
            start_bpm: 150.0,
            notes: 1000,
            length_ms: 125_000,
            total: 300.0,
            has_ln: true,
            has_stop: true,
            note_kinds: [800, 100, 80, 20, 0],
            judge: Some(2),
            density: [8.0, 15.5, 10.25],
            ..Song::default()
        })
    };
    Ok(vec![
        one(1, "Sample Song", "11", 4)?,
        one(2, "Another Sample", "7", 3)?,
        one(3, "Third Sample", "3", 2)?,
    ])
}

/// A context on `root` with default settings, the sample songs (records
/// of the first two), and `s.skin` chosen for its screen with its options.
fn context(root: &Path, s: &Sample) -> Result<Ctx, String> {
    crate::i18n::set(crate::i18n::Lang::En);
    let mut paths = Paths::at(root.to_path_buf());
    paths.skins = s.skins_root.clone();
    let mut config = crate::config::Config::default();
    // (the whole screen the skin's)
    config.touch.mode = crate::config::TouchMode::Off;
    let audio = crate::config::AudioSettings::default();
    let mixer = vibebms_audio::Mixer::offline(&audio.mixer_config(16), 44100);
    let (w, h) = s.size;
    let screen = crate::platform::screen::Screen {
        size_px: (w as f32, h as f32),
        points_per_inch: 96.0,
    };
    let size = winit::dpi::PhysicalSize::new(w, h);
    let view = crate::ctx::View::new(size, 1.0, screen, "");
    let profiles = crate::profiles::Profiles::open(&paths);
    let mut ctx = Ctx::new(paths, profiles, config, Default::default(), mixer, view);
    let songs = songs(root, s.screen.keys())?;
    let rule = ctx.config.play.judge_preset;
    let ln = songs[0].score_ln(ctx.config.play.ln_pref()) as i32;
    for (song, clear, ex) in [
        (&songs[0], ClearType::Hard, 1500),
        (&songs[1], ClearType::Failed, 800),
    ] {
        let best = BestScore {
            clear,
            ex_score: ex,
            notes: 1000,
            judges: [600, 300, 50, 20, 10, 20],
            max_combo: 400,
            min_bp: 50,
            min_cb: 30,
            play_count: 12,
            clear_count: 5,
            ..Default::default()
        };
        (ctx.lib.scores).insert(RecordKey::new(&song.sha256, ln, rule), best);
    }
    ctx.lib.songs = Arc::new(songs);
    let value = s.skin.to_string_lossy().into_owned();
    let chosen = s.options.iter().cloned().collect();
    ctx.config.skin_options.insert(value.clone(), chosen);
    if let Some(key) = s.screen.kind().key() {
        ctx.config.skins.insert(key.into(), value);
    }
    Ok(ctx)
}

/// The request of a play of the first song.
fn request(ctx: &Ctx, autoplay: bool) -> PlayRequest {
    PlayRequest {
        song: ctx.lib.songs[0].clone(),
        autoplay,
        course: None,
        replay: None,
        vs: None,
        practice: None,
    }
}

/// The result of the bot's play of the first song's chart, to its end.
fn result_data(ctx: &Ctx) -> Result<ResultData, String> {
    let rules = ctx.config.play.rules.clone();
    let path = Path::new(&ctx.lib.songs[0].path);
    let text = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let chart = build_chart(path, &text, &rules, 7, None)?.chart;
    let (mut e, _) = build_engine(&chart, &rules, None, false);
    let inputs = bot::inputs(&chart, None, 99);
    bot::drive(&mut e, &inputs, chart.length() + 2_000_000);
    // its lamp as the play's end gives it
    let gauge = &e.gauge;
    let died = e.is_failed() && gauge.auto_shift != GaugeAutoShift::Continue;
    let gauge_clear = match died {
        true => None,
        false => gauge.final_clear_gauge().map(|g| g.clear_type()),
    };
    let clear = e.score.clear_type(gauge_clear, Assist::None);
    // a play's result, not an autoplay's: nothing is kept or sent all the
    // same, the made-up world having no score database and no IR account
    Ok(ResultData {
        request: request(ctx, false),
        title: chart.meta.title.clone(),
        subtitle: chart.meta.subtitle.clone(),
        artist: chart.meta.artist.clone(),
        level: chart.meta.level.clone(),
        mode: chart.mode(),
        ln: LnType::Ln,
        score: e.score.clone(),
        clear,
        gauge_type: gauge.current_type(),
        gauge_value: e.gauge.value(),
        gauge_log: Vec::new(),
        timing_log: e.timing_log.clone(),
        windows: e.windows().note.clone(),
        judge_log: e.judge_log.clone(),
        notes_graph: Default::default(),
        meta: chart.meta.clone(),
        length_us: chart.length(),
        bpm_log: Vec::new(),
        autoplay: false,
        unranked: None,
        assist: Assist::None,
        options: String::new(),
        course: None,
        p2: None,
        replay: None,
        record: Default::default(),
        course_total: false,
    })
}

/// Draws scenes into a batch.
struct Frames<'a> {
    gfx: &'a mut Gfx,
    text: Text,
    batch: Batch,
}

impl Frames<'_> {
    /// `scene` updated and drawn at `t` twice (what the first frame asks
    /// for, such as a font's sheets, is there for the second), its skin's
    /// images waited for (`wait`).
    fn draw<S: Scene>(
        &mut self,
        ctx: &mut Ctx,
        scene: &mut S,
        t: Instant,
        wait: impl Fn(&mut S, &mut Gfx),
    ) {
        for _ in 0..2 {
            // (what comes next is not shown: the frame at `t` is)
            let _ = scene.update(ctx, self.gfx, t);
            wait(scene, self.gfx);
            self.batch.clear();
            let mut d = Draw {
                gfx: self.gfx,
                text: &mut self.text,
                b: &mut self.batch,
                pointer: None,
                text_input: false,
            };
            scene.draw(ctx, &mut d, t);
        }
    }
}

/// The screen of `s` with its skin drawn at its time, into a batch of
/// textures of `gfx`: the batch, and the skin file the screen drew with
/// (another than `s.skin` when the screen did not take it).
pub fn draw(gfx: &mut Gfx, s: &Sample) -> Result<(Batch, Option<PathBuf>), String> {
    let _fixed = Fixed::on();
    let root = TempRoot::new()?;
    let mut ctx = context(&root.0, s)?;
    let mut f = Frames {
        gfx,
        text: Text::built_in(),
        batch: Batch::default(),
    };
    let skin_of = |host: &mut crate::scene::skin_host::SkinHost| {
        (host.skin.as_ref()).map(|sk| sk.skin.path.clone())
    };
    let drawn = match s.screen {
        PreviewScreen::Select => {
            let mut select = SelectScene::new(&mut ctx);
            select.bars = vec![
                Bar::Song(0),
                Bar::Song(1),
                Bar::Song(2),
                Bar::Folder {
                    label: "SAMPLE FOLDER".into(),
                    sub: "3 songs".into(),
                    node: Node::Folder("sample".into()),
                    count: 3,
                },
            ];
            let t = select.host().created + s.time;
            // (the cursor has rested since the start)
            select.set_clock(t);
            let wait = |s: &mut SelectScene, gfx: &mut Gfx| {
                if let Some(sk) = s.host().skin.as_mut() {
                    sk.wait(gfx)
                }
            };
            f.draw(&mut ctx, &mut select, t, wait);
            skin_of(select.host())
        }
        PreviewScreen::Play(_) => {
            let req = request(&ctx, true);
            let mut play = PlayScene::new(&mut ctx, req);
            let until = Instant::now() + Duration::from_secs(60);
            let began = loop {
                if Instant::now() > until {
                    return Err("the play did not start in 60 s".into());
                }
                let _ = play.update(&mut ctx, f.gfx, Instant::now());
                if let Some(b) = play.began() {
                    break b;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            };
            // the skin's clock from the lead-in too (not from the load's
            // start, which takes its own time)
            play.set_scene_start(began);
            // (the play's skin is waited for as it loads)
            f.draw(&mut ctx, &mut play, began + s.time, |_, _| {});
            play.skin_file().map(Path::to_path_buf)
        }
        PreviewScreen::Result => {
            let data = result_data(&ctx)?;
            let mut res = ResultScene::new(&mut ctx, data);
            let t = res.host.created + s.time;
            let wait = |s: &mut ResultScene, gfx: &mut Gfx| {
                if let Some(sk) = s.host.skin.as_mut() {
                    sk.wait(gfx)
                }
            };
            f.draw(&mut ctx, &mut res, t, wait);
            skin_of(&mut res.host)
        }
    };
    Ok((f.batch, drawn))
}
