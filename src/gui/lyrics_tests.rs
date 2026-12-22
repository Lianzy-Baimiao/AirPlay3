//! 歌词下载、替换及封面等待时间的回归；不创建桌面窗口。
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use super::app::{App, Sizes};
use super::state::UiState;
use crate::config::{DataDirs, Settings};
use crate::library::{Library, Track};
use crate::lyrics::{lrc, online::{self, Candidate, Provider}};
use crate::player::{Player, nowplaying::{Link, NowPlaying}};

pub(super) fn headless() -> (App, mpsc::Receiver<()>) {
    let root = std::env::temp_dir().join(format!("airplay3-lyrics-ui-{}", fastrand::u64(..)));
    let mut settings = Settings::default();
    settings.lyrics.embedded_pic = false;
    settings.lyrics.local_pic = false;
    let mut lib = Library::default();
    let id = lib.upsert(Track { path: root.join("song.wav"), title: "测试歌曲".into(), ..Default::default() });
    let (tx, rx) = mpsc::channel();
    let player = Player::new(DataDirs { root }, settings, lib, Arc::new(move || { let _ = tx.send(()); }));
    player.core.lock().queue.current = Some(id);
    let now = Arc::new(parking_lot::Mutex::new(NowPlaying {
        track: Some(id), lyrics: Some(Arc::new(lrc::parse("[00:01]繁體第一句\n[00:03]繁體第二句"))), ..Default::default()
    }));
    let mut ui = UiState::new(&player);
    ui.snap.current = Some(id);
    let sizes = Sizes::from_settings(&player.core.lock().settings.window);
    let (cmds, _) = crossbeam_channel::unbounded();
    let (async_tx, async_rx) = crossbeam_channel::unbounded();
    (App { player, now, cmds, wins: Vec::new(), ui, started: Instant::now(), quitting: false, sizes, menu: None, search: None, cfgdir: None, name_prompt: None, after: None, away: None, settings_win: None, hotkey_failed: Vec::new(), desk: None, taskbar: None, thumbbar: None, thumbbar_ready: false, thumbbar_retry_at: None, minibar: None, halo: None, smtc: None, smtc_retry_at: None, captions: Default::default(), async_tx, async_rx }, rx)
}

#[test]
fn lyric_drag_previews_with_offsets_and_rejects_stale_tracks() {
    let (mut app, _) = headless();
    app.ui.snap.dur = 10.;
    app.ui.snap.pos = 1.;
    {
        let mut n = app.now.lock();
        n.lyric_offset_ms = 250;
        n.lyrics = Some(Arc::new(lrc::parse("[offset:500]\n[00:00]开头\n[00:02]\n[00:05]副歌\n[00:12]超出时长")));
    }
    let mut drag = app.lyric_drag(40, 20).unwrap();
    drag.update(&app, 38);
    assert!(drag.preview.is_none());
    for y in [20, -1000] {
        drag.update(&app, y);
        let t = drag.preview.unwrap();
        assert_eq!((t.index, t.time), (2, 4.25));
        assert_eq!(app.ui.snap.pos, 1.);
    }
    app.ui.snap.pos = 6.;
    let mut drag = app.lyric_drag(40, 20).unwrap();
    drag.update(&app, 60);
    assert_eq!(drag.preview.unwrap().time, 0.);
    app.now.lock().rev += 1;
    drag.update(&app, 60);
    assert!(drag.preview.is_none());
    let mut drag = app.lyric_drag(40, 20).unwrap();
    app.ui.snap.token += 1;
    drag.update(&app, 60);
    assert!(drag.preview.is_none());
    app.ui.snap.radio = Some("live".into());
    assert!(app.lyric_drag(40, 20).is_none());
    app.ui.snap.radio = None;
    app.now.lock().lyrics = Some(Arc::new(lrc::parse("没有时间轴")));
    assert!(app.lyric_drag(40, 20).is_none());
}

#[test]
fn manual_synced_replacement_reloads_same_path() {
    let (mut app, rx) = headless();
    let root = app.player.core.lock().dirs.root.clone();
    let id = app.now.lock().track.unwrap();
    let mut candidate = Candidate { provider: Provider::LrcApi, key: String::new(), title: "测试歌曲".into(), artist: String::new(), album: String::new(), duration: 250.0, lyrics: None, cover: String::new() };
    let mut previous_path = None;
    for (text, expected) in [("[00:01]繁體第一句\n[00:03]繁體第二句", "繁體第二句"), ("[00:01]简体第一句\n[00:03]简体第二句", "简体第二句")] {
        candidate.lyrics = Some(text.into());
        let text = online::fetch(&Default::default(), &candidate).unwrap();
        let path = online::save(&text, &candidate, &root, &candidate.title, &candidate.artist).unwrap();
        if let Some(previous) = &previous_path { assert_eq!(previous, &path); }
        previous_path = Some(path.clone());
        let rev = app.now.lock().rev;
        app.player.set_lyric_link(id, Link::File(path), &app.now);
        let deadline = Instant::now() + Duration::from_secs(2);
        while !app.now.lock().loaded {
            assert!(rx.recv_timeout(deadline.saturating_duration_since(Instant::now())).is_ok());
        }
        app.ui.snap.pos = 3.5;
        let line = app.line_state();
        assert_eq!(line.text, expected);
        assert_eq!(line.idx, Some(1));
        assert!(line.revision > rev);
    }
    assert!(root.is_absolute() && root.starts_with(std::env::temp_dir()));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn cover_intro_duration_defaults_shortens_and_disables() {
    let (mut app, _) = headless();
    let started = Instant::now();
    app.tick_cover(started);
    app.tick_cover(started + Duration::from_secs(7));
    assert_eq!(app.ui.lyric_mode, 0.0, "默认八秒内展示封面");
    app.tick_cover(started + Duration::from_secs(8));
    assert!(app.ui.lyric_mode > 0.0);
    app.player.core.lock().settings.lyrics.cover_intro_secs = 2;
    app.ui.lyric_mode = 0.0;
    app.tick_cover(started + Duration::from_secs(1));
    assert_eq!(app.ui.lyric_mode, 0.0);
    app.tick_cover(started + Duration::from_secs(2));
    assert!(app.ui.lyric_mode > 0.0, "缩短时长即时生效");
    app.player.core.lock().settings.lyrics.cover_intro_secs = 0;
    app.ui.cover_track = None; // 新一首歌，播放刚开始。
    app.tick_cover(started);
    assert_eq!((app.ui.lyric_mode, app.ui.info), (1.0, 0.0), "关闭时直接展示歌词，不闪现信息遮罩");
    if let Some(dir) = std::env::var_os("AP3_LYRICS_PREVIEW").map(std::path::PathBuf::from) {
        use super::panels::settings::{self, State, SettingsModel};
        use super::settings_layout::{self as lay, Toggle, Widget};
        use super::settings_model::{self as model, TAB_LYRICS};
        std::fs::create_dir_all(&dir).unwrap();
        let s = app.player.core.lock().settings.clone();
        let items: Vec<_> = lay::layout(TAB_LYRICS, true).into_iter().map(|it| {
            let mut st = State { enabled: true, ..Default::default() };
            match &it.w {
                Widget::Pill { act: Toggle::Key(k), .. } | Widget::Check(k, _) => { st.on = model::get(&s, *k); st.enabled = model::enabled(&s, *k); st.dim = !st.enabled; }
                Widget::Edit(f, _) | Widget::Path(f, _) => st.value = model::text(&s, *f),
                Widget::Drop(_) => st.value = s.lyrics.source.label().into(),
                _ => {}
            }
            (it, st)
        }).collect();
        let original = super::theme::get();
        for (name, body) in [("dark", [0x20, 0x20, 0x20]), ("blue", [0x10, 0x20, 0x40]), ("light", [0xd0, 0xd0, 0xd0]), ("rose", [0xd0, 0xb0, 0xb0])] {
            super::theme::set(super::theme::Theme { body, ..original });
            let mut canvas = super::canvas::Canvas::with_scale(settings::W, settings::H, 1.25);
            settings::paint(&mut canvas, &SettingsModel { tab: TAB_LYRICS, items: &items, hover: None, hover_tab: None, hover_cell: None, strip: 1.0, colorful: true });
            canvas.save_png(&dir.join(format!("lyrics-settings-{name}.png"))).unwrap();
        }
        super::theme::set(original);
    }
    app.now.lock().lyrics = None;
    app.tick_cover(started);
    assert_eq!(app.ui.lyric_mode, 0.0, "没有歌词时仍可展示封面");
}

#[test]
fn cover_hover_toolbar_controls_brightness_offset_and_download() {
    use super::app::Pane;
    use super::canvas::Canvas;
    use super::panels::cover::{self, Hot, Toolbar};

    for w in [cover::MIN.0, cover::W, cover::MAX.0] {
        let tb = Toolbar::of(w);
        assert!(tb.moon.right() <= tb.slider.x && tb.slider.right() <= tb.sun.x);
        assert!(tb.sun.right() < tb.back.x);
        assert!(tb.back.right() < tb.reset.x && tb.reset.right() < tb.forward.x);
        assert!(tb.forward.right() < tb.download.x && tb.download.right() <= tb.bar.right());
    }

    let (mut app, _) = headless();
    let root = app.player.core.lock().dirs.root.clone();
    app.wins = super::app::PANES
        .into_iter()
        .map(|p| {
            (
                p,
                super::app::Win {
                    hwnd: windows::Win32::Foundation::HWND::default(),
                    canvas: Canvas::new(1, 1),
                    surface: super::window::Surface::new(1, 1),
                    dirty: false,
                    visible: true,
                    pos: (0, 0),
                    anim: None,
                },
            )
        })
        .collect();

    // 鼠标移入歌词面板后淡入顶部小面板
    let tb = Toolbar::of(app.sizes.cover.0);
    app.mouse_move(Pane::Cover, tb.slider.x + 4, tb.slider.y + 8);
    assert_eq!(app.ui.cover_hot, Hot::Slider);
    app.ui.strip_hover[1] = 1.0;

    // 拖动背景明暗滑块到最暗与最亮，并校验绘制不污染全局主题
    let orig_theme = super::theme::get();
    app.mouse_down(Pane::Cover, 25, 30, false, false, false);
    assert_eq!(app.player.core.lock().settings.lyrics.bg_brightness, 0);
    let mut dark_canvas = Canvas::new(cover::W, cover::H);
    app.paint(Pane::Cover, &mut dark_canvas);
    assert_eq!(super::theme::get(), orig_theme);

    app.mouse_move(Pane::Cover, 65, 30);
    app.mouse_up(Pane::Cover, 65, 30);
    assert_eq!(app.player.core.lock().settings.lyrics.bg_brightness, 255);
    let mut light_canvas = Canvas::new(cover::W, cover::H);
    app.paint(Pane::Cover, &mut light_canvas);
    assert_eq!(super::theme::get(), orig_theme);
    assert!(light_canvas.px[(80 * cover::W + 10) as usize][0] > dark_canvas.px[(80 * cover::W + 10) as usize][0]);

    // 点击月亮/太阳按钮步进调节
    app.mouse_down(Pane::Cover, tb.moon.x + 5, tb.moon.y + 8, false, false, false);
    assert_eq!(app.player.core.lock().settings.lyrics.bg_brightness, 231);
    app.mouse_down(Pane::Cover, tb.sun.x + 5, tb.sun.y + 8, false, false, false);
    assert_eq!(app.player.core.lock().settings.lyrics.bg_brightness, 255);

    // 歌词前进 / 后退 / 复位按钮
    app.mouse_down(Pane::Cover, tb.forward.x + 8, tb.forward.y + 8, false, false, false);
    assert_eq!(app.now.lock().lyric_offset_ms, 500);
    app.mouse_down(Pane::Cover, tb.back.x + 8, tb.back.y + 8, false, false, false);
    app.mouse_down(Pane::Cover, tb.back.x + 8, tb.back.y + 8, false, false, false);
    assert_eq!(app.now.lock().lyric_offset_ms, -500);
    app.mouse_down(Pane::Cover, tb.reset.x + 20, tb.reset.y + 8, false, false, false);
    assert_eq!(app.now.lock().lyric_offset_ms, 0);

    // 超长单句歌词保持一行并随播放进度横滚；300% 缩放下工具栏矢量重绘正常
    let long_lines = vec!["你要争什么闭月又羞花 要什么绝代风华 瑶台月下却等来一句红颜祸水的笑话".to_string()];
    let make_model = |prog: f32| cover::CoverModel {
        cover: None,
        title: "告女子书",
        artist: "歌手",
        album: "",
        active: true,
        lines: &long_lines,
        current: Some(0),
        current_progress: prog,
        captions: &[],
        lyric_mode: 1.0,
        info: 0.0,
        strip_hover: 1.0,
        status: None,
        brightness: 128,
        lyric_offset_ms: 500,
        can_offset: true,
        can_download: true,
        hot: Hot::Download,
        hide_toolbar: false,
        karaoke: true,
        show_cover: true,
        show_lyric: true,
    };
    let mut c_start = Canvas::with_scale(cover::W, cover::H, 3.0);
    cover::paint(&mut c_start, &make_model(0.0));
    let mut c_end = Canvas::with_scale(cover::W, cover::H, 3.0);
    cover::paint(&mut c_end, &make_model(1.0));
    assert_ne!(c_start.px, c_end.px, "超长当前句在句首与句末的横向滚动画面应不同");

    // 校验普通长度句子的逐字卡拉 OK 填色以及「显示图片 / 显示歌词」开关生效
    let short_lines = vec!["短句逐字填色测试".to_string()];
    let mut k0 = Canvas::new(cover::W, cover::H);
    let mut k1 = Canvas::new(cover::W, cover::H);
    let short_model = |prog: f32, show_cover: bool| cover::CoverModel {
        lines: &short_lines,
        current_progress: prog,
        show_cover,
        ..make_model(prog)
    };
    cover::paint(&mut k0, &short_model(0.0, true));
    cover::paint(&mut k1, &short_model(1.0, true));
    assert_ne!(k0.px, k1.px, "当前句卡拉 OK 进度 0 与 1 应有明显的焦点色填色差异");
    let mut no_cov = Canvas::new(cover::W, cover::H);
    cover::paint(&mut no_cov, &short_model(0.5, false));
    assert!(cover::lyric_area_ex((cover::W, cover::H), false).w > cover::lyric_area_ex((cover::W, cover::H), true).w);
    assert_ne!(no_cov.px, k1.px);

    let _ = std::fs::remove_dir_all(root);
}
