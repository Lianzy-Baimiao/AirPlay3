//! 从界面动作到曲库的回归测试，不创建可见窗口，不读取用户配置。

use super::*;
use crate::config::{DataDirs, Settings};
use crate::gui::app::{PANES, Sizes, Win};
use crate::gui::canvas::Canvas;
use crate::gui::panels::playlist;
use crate::gui::state::UiState;
use crate::gui::window::Surface;
use crate::library::Library;
use crate::player::Player;
use std::time::{Duration, Instant};

fn test_app(name: &str, lib: Library) -> App {
    let root = std::env::temp_dir().join(format!("ap3_playlist_{}_{name}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let settings = Settings::default();
    let sizes = Sizes::from_settings(&settings.window);
    let player = Player::new(DataDirs { root }, settings, lib, std::sync::Arc::new(|| {}));
    let ui = UiState::new(&player);
    let wins = PANES.into_iter().map(|pane| (pane, Win {
        hwnd: HWND::default(), canvas: Canvas::new(1, 1), surface: Surface::new(1, 1),
        dirty: false, visible: false, pos: (0, 0), anim: None,
    })).collect();
    let (async_tx, async_rx) = crossbeam_channel::unbounded();
    App {
        player, ui, sizes, wins, now: Default::default(), cmds: crossbeam_channel::unbounded().0,
        started: Instant::now(), quitting: false, menu: None, search: None, cfgdir: None, name_prompt: None,
        after: None, away: None, settings_win: None, desk: None, taskbar: None, minibar: None, halo: None,
        thumbbar: None, thumbbar_ready: false, thumbbar_retry_at: None,
        smtc: None, smtc_retry_at: None, captions: Default::default(), hotkey_failed: Vec::new(), async_tx, async_rx,
    }
}

#[test]
fn playlist_restart_keeps_browsed_list_independent_of_playback() {
    let mut app = test_app("restart", Library::default());
    let default = app.ui.list.list.unwrap();
    let user = {
        let mut g = app.player.core.lock();
        g.settings.playback.resume_last = false;
        g.settings.playback.last = Some(crate::config::LastPlayed { list_id: default, track_id: 123, position: 20.0 });
        g.lib.create_list("通勤")
    };
    app.select_music_list(user);
    app.player.save(true);
    let mut g = app.player.core.lock();
    let saved = crate::config::store::load_json::<Settings>(&g.dirs.settings_file()).expect("切换列表要保存设置");
    assert_eq!(saved.playback.last.as_ref().unwrap().list_id, default);
    g.settings = saved;
    g.lib = Library::load(&g.dirs.library_file());
    drop(g);
    let restored = UiState::new(&app.player);
    assert_eq!(restored.list.list, Some(user));
    assert!(restored.list.reveal_tab);
    app.player.core.lock().lib.lists.retain(|l| l.id != user);
    assert_eq!(UiState::new(&app.player).list.list, Some(default));
}

#[test]
fn playlist_restart_centers_selection_once_and_falls_back_to_playback() {
    let mut lib = Library::default();
    let list = lib.create_list("长歌单");
    let ids: Vec<_> = (0..90).map(|n| lib.upsert(crate::library::Track {
        path: format!("{n}.wav").into(), ..Default::default()
    })).collect();
    lib.add_to_list(list, &ids, None);
    let mut app = test_app("restart_row", lib);
    app.player.core.lock().lib.touch(); // 测试新建的曲库也需要写到磁盘
    app.select_music_list(list);
    app.player.core.lock().queue.current = Some(ids[25]);
    app.ui.list.scroll = 61 * playlist::ROW_H;
    let lay = app.list_layout();
    app.mouse_down(Pane::List, lay.rows.x + 50, lay.rows.y + 6, false, false, false);
    assert!(app.ui.list.selected.contains(&ids[61]));
    app.save_layout();
    app.player.save(true);
    {
        let mut g = app.player.core.lock();
        g.settings = crate::config::store::load_json(&g.dirs.settings_file()).unwrap();
        g.lib = Library::load(&g.dirs.library_file());
        g.lib.list_mut(list).unwrap().tracks.swap(61, 48);
    }
    app.ui = UiState::new(&app.player);
    app.refresh_list();
    assert_eq!(app.ui.list.anchor_row(), Some(48));
    assert!(app.ui.list.selected.contains(&ids[61]));
    assert_eq!(lay.row_at(lay.rows.y + lay.rows.h / 2, app.ui.list.scroll), 48);
    app.ui.list.scroll = 0;
    app.ui.list.ids_key = None;
    app.refresh_list();
    assert_eq!(app.ui.list.scroll, 0, "刷新不能抢走用户的滚动位置");
    app.set_visible(Pane::List, false);
    app.set_visible(Pane::List, true);
    assert_eq!(lay.row_at(lay.rows.y + lay.rows.h / 2, app.ui.list.scroll), 48);
    app.ui.list.search = "没有这首歌".into();
    app.refresh_list();
    app.center_list_selection();
    assert!(app.ui.list.ids.is_empty());
    assert_eq!(app.ui.list.search, "没有这首歌");
    app.player.core.lock().lib.list_mut(list).unwrap().tracks.remove(48);
    app.ui = UiState::new(&app.player);
    app.refresh_list();
    assert_eq!(app.ui.list.anchor_row(), Some(25));
    assert_eq!(app.player.core.lock().queue.current, Some(ids[25]));
    {
        let mut g = app.player.core.lock();
        g.queue.current = None;
        g.settings.playback.resume_last = false;
        g.settings.playback.last = Some(crate::config::LastPlayed { list_id: list, track_id: ids[89], position: 1.0 });
        g.settings.list.selected_track = None;
    }
    app.ui = UiState::new(&app.player);
    app.refresh_list();
    assert_eq!(app.ui.list.anchor_row(), Some(88));
    assert_eq!(app.ui.list.scroll, lay.max_scroll(89));
    assert_eq!(app.player.core.lock().queue.current, None, "定位不能自动开始播放");
    app.player.core.lock().queue.current = Some(ids[35]);
    app.tick();
    assert!(app.ui.list.selected.is_empty(), "自动切歌不选中屏幕外的曲目");
    assert_eq!(app.ui.list.scroll, lay.max_scroll(89), "换歌时不抢滚动位置");
    app.away = Some(crate::gui::anim::Away::Tray);
    app.restore();
    assert_eq!(app.ui.list.anchor_row(), Some(35));
    assert_eq!(lay.row_at(lay.rows.y + lay.rows.h / 2, app.ui.list.scroll), 35);
}

fn selection_app(name: &str) -> (App, Vec<crate::library::TrackId>) {
    let mut lib = Library::default();
    let list = lib.create_list("播放列表");
    let ids: Vec<_> = (0..80).map(|i| lib.upsert(crate::library::Track {
        path: format!("{}-{i}.wav", if i == 2 || i == 59 { "match" } else { "other" }).into(),
        ..Default::default()
    })).collect();
    lib.add_to_list(list, &ids, None);
    let mut app = test_app(name, lib);
    app.select_music_list(list);
    (app, ids)
}

fn select_row(app: &mut App, row: usize, shift: bool) {
    let lay = app.list_layout();
    app.ui.list.scroll = row as i32 * playlist::ROW_H;
    app.mouse_down(Pane::List, lay.rows.x + 50, lay.rows.y + 6, false, false, shift);
}

#[test]
fn playlist_selection_shift_after_filter() {
    let (mut app, ids) = selection_app("shift_filter");
    select_row(&mut app, 59, false);
    app.ui.list.search = "match".into();
    app.refresh_list();
    assert_eq!(app.ui.list.ids, [ids[2], ids[59]]);
    select_row(&mut app, 0, true);
    assert_eq!(app.ui.list.selected, [ids[2], ids[59]].into_iter().collect());
}

#[test]
fn playlist_selection_hidden_anchor_restarts_shift_and_protects_hidden_song() {
    use windows::Win32::UI::Input::KeyboardAndMouse::VK_DELETE;
    let (mut app, ids) = selection_app("hidden_anchor");
    select_row(&mut app, 60, false);
    app.ui.list.search = "match".into();
    app.refresh_list();
    app.on_key(VK_DELETE);
    select_row(&mut app, 0, true);
    assert_eq!(app.ui.list.selected, [ids[2]].into_iter().collect());
    select_row(&mut app, 1, true);
    assert_eq!(app.ui.list.selected, [ids[2], ids[59]].into_iter().collect());
    app.ui.list.search.clear();
    app.refresh_list();
    assert_eq!(app.ui.list.ids, ids);
}

#[test]
fn playlist_selection_tracks_reorder_and_manual_delete() {
    use windows::Win32::UI::Input::KeyboardAndMouse::VK_DELETE;
    let (mut app, ids) = selection_app("reorder");
    select_row(&mut app, 59, false);
    let list = app.ui.list.list.unwrap();
    app.player.core.lock().lib.list_mut(list).unwrap().tracks.swap(59, 1);
    app.refresh_list();
    select_row(&mut app, 2, true);
    app.player.core.lock().queue.current = Some(ids[20]);
    app.tick();
    app.on_key(VK_DELETE);
    app.refresh_list();
    assert_eq!(app.ui.list.ids.len(), ids.len() - 2);
    assert!(!app.ui.list.ids.contains(&ids[59]) && !app.ui.list.ids.contains(&ids[2]));
    assert!(app.ui.list.ids.contains(&ids[20]));
}

#[test]
fn playlist_selection_hidden_at_exit() {
    let (mut app, ids) = selection_app("hidden_at_exit");
    select_row(&mut app, 60, false);
    app.ui.list.search = "match".into();
    app.refresh_list();
    app.save_layout();
    app.player.save(true);
    {
        let mut g = app.player.core.lock();
        g.settings = crate::config::store::load_json(&g.dirs.settings_file()).unwrap();
    }
    app.ui = UiState::new(&app.player);
    app.refresh_list();
    assert_eq!(app.ui.list.selected, [ids[60]].into_iter().collect());
    assert_eq!(app.ui.list.anchor_row(), Some(60));
}

#[test]
fn playlist_selection_delete_after_auto_advance() {
    use windows::Win32::UI::Input::KeyboardAndMouse::VK_DELETE;
    let (mut app, ids) = selection_app("advance_delete");
    app.player.core.lock().queue.current = Some(ids[0]);
    app.tick();
    app.locate_current_track();
    app.scroll_list(50 * playlist::ROW_H);
    let scroll = app.ui.list.scroll;
    app.player.core.lock().queue.current = Some(ids[1]);
    app.tick();
    assert_eq!(app.ui.list.scroll, scroll);
    app.on_key(VK_DELETE);
    app.refresh_list();
    assert_eq!(app.ui.list.ids, ids);
}

#[test]
fn playlist_controls_can_start_without_a_restored_queue() {
    let mut lib = Library::default();
    let default = lib.special_id(ListKind::Audition);
    let user = lib.create_list("通勤");
    let first = lib.upsert(crate::library::Track { path: "first.wav".into(), ..Default::default() });
    let second = lib.upsert(crate::library::Track { path: "second.wav".into(), ..Default::default() });
    lib.add_to_list(default, &[first], None);
    lib.add_to_list(user, &[second], None);
    let mut app = test_app("empty_queue", lib);
    let playable = |a: &App| a.player.current_or_first(&a.player.core.lock());
    assert_eq!(playable(&app), Some(first), "默认列表有歌曲，任务栏播放键不应禁用");
    app.select_music_list(user);
    assert_eq!(playable(&app), Some(second));
    app.player.core.lock().queue.set_source(crate::player::Source::List(default));
    assert_eq!(playable(&app), Some(first), "已有播放队列时浏览其它歌单不应换歌");
}

#[test]
fn thumbnail_click_during_window_update_is_not_lost() {
    use crate::gui::{app::APP, window, wnd};
    use windows::Win32::UI::Shell::THBN_CLICKED;
    let mut app = test_app("thumbnail", Library::default());
    let (tx, rx) = crossbeam_channel::unbounded();
    app.cmds = tx;
    window::register(Some(wnd::wndproc));
    let hwnd = window::create_px("AirPlay3 test", 0, 0, 1, 1, true, None);
    assert!(!hwnd.is_invalid());
    app.win(Pane::Bar).hwnd = hwnd;
    APP.with(|slot| {
        slot.replace(Some(app));
        let wp = WPARAM(((THBN_CLICKED as usize) << 16) | 0xA311);
        let busy = slot.borrow_mut();
        unsafe {
            SendMessageW(hwnd, WM_COMMAND, Some(wp), Some(LPARAM(0)));
            let next = WPARAM(((THBN_CLICKED as usize) << 16) | 0xA312);
            SendMessageW(hwnd, WM_COMMAND, Some(next), Some(LPARAM(hwnd.0 as isize)));
            assert!(!PeekMessageW(&mut MSG::default(), Some(hwnd), WM_COMMAND, WM_COMMAND, PM_NOREMOVE).as_bool());
        }
        drop(busy);
        unsafe { SendMessageW(hwnd, WM_NULL, None, None); }
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, Some(hwnd), WM_COMMAND, WM_COMMAND, PM_REMOVE).as_bool() {
                DispatchMessageW(&msg);
            }
        }
        slot.take();
        unsafe { DestroyWindow(hwnd).unwrap(); }
    });
    assert!(matches!(rx.try_recv(), Ok(crate::controller::Command::PlayPause)), "界面忙时丢失了任务栏点击");
    assert!(matches!(rx.try_recv(), Ok(crate::controller::Command::Next)), "带窗口句柄的点击丢失");
    assert!(rx.try_recv().is_err());
}

#[test]
fn playlist_add_menu_offers_creation() {
    assert!(add_menu().iter().any(|i| matches!(i, Item::Do { label, act: Act::NewList, .. } if label == "新建播放列表…")),
        "点击 + 必须能新建播放列表，不能只有添加文件/文件夹");
}

#[test]
fn playlist_sidebar_click_selects_user_list() {
    let mut lib = Library::default();
    let user = lib.create_list("通勤");
    let mut app = test_app("select", lib);
    let lay = app.list_layout();
    app.mouse_down(Pane::List, lay.tabs.x + 25, lay.tabs.y + playlist::TAB_H + 10, false, false, false);
    assert_eq!(app.ui.list.list, Some(user), "点击左侧第二个列表必须切换导入目标");
    assert_eq!(app.ui.drag, crate::gui::state::Drag::None, "点列表不能变成拖动窗口");
}

#[test]
fn playlist_locate_returns_to_source_and_centers_track_after_search() {
    use crate::library::Track;
    use crate::player::Source;

    let mut lib = Library::default();
    let default = lib.special_id(ListKind::Audition);
    let source = (1..=20).map(|n| lib.create_list(&format!("歌单 {n}"))).last().unwrap();
    let ids: Vec<_> = (1..=80)
        .map(|n| lib.upsert(Track { path: format!("{n}.wav").into(), ..Default::default() }))
        .collect();
    lib.add_to_list(source, &ids, None);
    lib.add_to_list(default, &[ids[40]], None);
    let mut app = test_app("locate", lib);
    app.player.core.lock().queue.set_source(Source::List(source));
    app.ui.list.search = "无匹配".into();
    app.refresh_list();
    assert!(app.ui.list.ids.is_empty());
    for (i, x) in [25, 49, 73, 97].into_iter().enumerate() {
        app.mouse_move(Pane::List, x, 31);
        assert_eq!(app.ui.list.hot_tool, Some(i));
    }
    let click = |app: &mut App| app.mouse_down(Pane::List, 97, 31, false, false, false);
    click(&mut app);
    assert_eq!(app.ui.list.search, "无匹配", "没有当前曲目时保留搜索");

    let mut canvas = Canvas::new(app.sizes.list.0, app.sizes.list.1);
    for row in [40, 79, 0] {
        app.player.core.lock().queue.current = Some(ids[row]);
        app.ui.snap.current = Some(ids[row]);
        let before = app.ui.list.scroll;
        click(&mut app);
        assert_eq!(app.ui.list.scroll, before, "定位时从当前位置起步");
        let start = app.ui.list.locate.unwrap().started;
        app.tick_locate(start + Duration::from_millis(120));
        let midway = app.ui.list.scroll;
        app.tick_locate(start + Duration::from_millis(500));
        assert!(app.ui.list.locate.is_none());
        let end = app.ui.list.scroll;
        assert!(before.min(end) < midway && midway < before.max(end));
        app.paint(Pane::List, &mut canvas);
        let lay = app.list_layout();
        let l = &app.ui.list;
        assert_eq!(l.list, Some(source));
        assert!(l.search.is_empty() && l.tab_scroll > 0);
        assert_eq!(l.selected, [ids[row]].into_iter().collect());
        assert_eq!(l.anchor_row(), Some(row));
        let top = row as i32 * playlist::ROW_H - l.scroll;
        assert!(top >= 0 && top + playlist::ROW_H <= lay.rows.h);
        if row == 40 {
            assert_eq!(lay.row_at(lay.rows.y + lay.rows.h / 2, l.scroll), row);
        }
    }

    app.scroll_list(500);
    click(&mut app);
    let start = app.ui.list.locate.unwrap().started;
    app.tick_locate(start + Duration::from_millis(100));
    app.scroll_list(playlist::ROW_H * 3);
    let manual = app.ui.list.scroll;
    app.tick_locate(start + Duration::from_secs(1));
    assert_eq!(app.ui.list.scroll, manual, "滚轮接管后不能再拉回目标行");

    app.player.core.lock().lib.delete_list(source);
    app.player.core.lock().queue.current = Some(ids[40]);
    click(&mut app);
    assert_eq!(app.ui.list.list, Some(default));
    assert_eq!(app.ui.list.anchor_row(), Some(0));
    assert_eq!(app.player.core.lock().queue.source, Some(Source::List(source)));
}

fn send(app: &mut App, msg: AsyncMsg) {
    app.async_tx.send(msg).unwrap();
    app.drain_async();
}

fn wait_for(mut check: impl FnMut() -> bool) {
    let until = Instant::now() + std::time::Duration::from_secs(5);
    while !check() {
        assert!(Instant::now() < until, "后台导入或保存未完成");
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

fn wav_folder(app: &App) -> std::path::PathBuf {
    let folder = app.player.core.lock().dirs.root.join("测试专辑");
    std::fs::create_dir_all(&folder).unwrap();
    let mut wav = Vec::new();
    wav.extend(b"RIFF");
    wav.extend(38u32.to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend(1u16.to_le_bytes()); // PCM
    wav.extend(1u16.to_le_bytes()); // mono
    wav.extend(44100u32.to_le_bytes());
    wav.extend(88200u32.to_le_bytes());
    wav.extend(2u16.to_le_bytes());
    wav.extend(16u16.to_le_bytes());
    wav.extend(b"data");
    wav.extend(2u32.to_le_bytes());
    wav.extend(0i16.to_le_bytes());
    std::fs::write(folder.join("一首歌.wav"), wav).unwrap();
    folder
}

#[test]
fn playlist_creation_rename_and_reload() {
    let mut app = test_app("create", Library::default());
    app.finish_list_name(None, "  通勤歌单  ");
    let id = app.ui.list.list.unwrap();
    assert!(app.music_lists().contains(&(id, "通勤歌单".into())), "新建的空列表必须立即显示");
    assert_eq!(app.player.core.lock().lib.list(id).unwrap().kind, ListKind::User);
    let file = app.player.core.lock().dirs.library_file();
    wait_for(|| Library::load(&file).list(id).is_some());
    let count = app.player.core.lock().lib.lists.len();
    app.finish_list_name(None, "  ");
    assert_eq!(app.player.core.lock().lib.lists.len(), count, "空名称不能创建列表");
    app.finish_list_name(Some(id), "夜间音乐");
    wait_for(|| Library::load(&file).list(id).is_some_and(|l| l.name == "夜间音乐"));
    let restored = test_app("reload", Library::load(&file));
    assert!(restored.music_lists().contains(&(id, "夜间音乐".into())), "重新加载后保留名称和空列表");
}

#[test]
fn playlist_folder_import_keeps_captured_target_after_switch() {
    let mut app = test_app("import", Library::default());
    app.finish_list_name(None, "导入目标");
    let target = app.ui.list.list.unwrap();
    let default = app.player.core.lock().lib.special_id(ListKind::Audition);
    let folder = wav_folder(&app);
    app.ui.list.search = "找不到".into();
    app.ui.list.selected.insert(999);
    app.ui.list.anchor_track = Some(999);
    app.ui.list.scroll = 200;
    let lay = app.list_layout();
    app.mouse_down(Pane::List, lay.tabs.x + 25, lay.tabs.y + 10, false, false, false);
    assert_eq!(app.ui.list.list, Some(default));
    assert!(app.ui.list.search.is_empty() && app.ui.list.selected.is_empty());
    assert_eq!((app.ui.list.anchor_track, app.ui.list.scroll), (None, 0));
    // 选文件夹期间切换了列表，返回结果仍使用打开对话框时捕获的目标。
    send(&mut app, AsyncMsg::Files(vec![folder], target));
    wait_for(|| app.player.core.lock().lib.list(target).unwrap().tracks.len() == 1);
    assert!(app.player.core.lock().lib.list(default).unwrap().tracks.is_empty());
    app.select_music_list(target);
    assert_eq!(app.ui.list.ids.len(), 1);
    app.select_music_list(default);
    assert!(app.ui.list.ids.is_empty(), "切换后不能残留另一个列表的歌曲");
    app.player.save(true);
    let lib = Library::load(&app.player.core.lock().dirs.library_file());
    assert_eq!(lib.list(target).unwrap().tracks.len(), 1);
    assert!(lib.list(default).unwrap().tracks.is_empty());
}

#[test]
fn playlist_folder_creates_named_list() {
    let mut app = test_app("folder_list", Library::default());
    let default = app.ui.list.list.unwrap();
    let folder = wav_folder(&app);
    send(&mut app, AsyncMsg::FolderList(folder));
    let id = app.ui.list.list.unwrap();
    assert_ne!(id, default);
    assert!(app.music_lists().contains(&(id, "测试专辑".into())));
    wait_for(|| app.player.core.lock().lib.list(id).unwrap().tracks.len() == 1);
    assert!(app.player.core.lock().lib.list(default).unwrap().tracks.is_empty());
}

#[test]
fn playlist_sidebar_reveals_and_selects_scrolled_lists() {
    let mut lib = Library::default();
    let last = (0..25).map(|n| lib.create_list(&format!("我的播放列表 {n}"))).last().unwrap();
    let mut app = test_app("scroll", lib);
    app.select_music_list(last);
    let mut canvas = Canvas::new(app.sizes.list.0, app.sizes.list.1);
    app.paint(Pane::List, &mut canvas);
    let scroll = app.ui.list.tab_scroll;
    assert!(scroll > 0 && app.list_layout().tabs.w > playlist::TAB_W);
    app.paint(Pane::List, &mut canvas);
    assert_eq!(app.ui.list.tab_scroll, scroll, "重绘不能把左栏滚动重置到顶部");
    let lay = app.list_layout();
    let y = lay.tabs.y + 25 * playlist::TAB_H + 10 - scroll;
    assert_eq!(app.music_list_at(lay.tabs.x + 25, y), Some(last));
    app.mouse_down(Pane::List, lay.tabs.x + 25, y, false, false, false);
    assert_eq!(app.ui.list.list, Some(last));
}

#[test]
fn playlist_name_dialog_confirms_renames_and_cancels() {
    use crate::gui::nameprompt::NamePrompt;
    let mut app = test_app("name_messages", Library::default());
    let h = HWND::default();
    app.name_prompt = Some(NamePrompt::offscreen(None, "新建列表"));
    for unit in "夜间音乐🎵".encode_utf16() {
        app.list_name_msg(h, WM_CHAR, WPARAM(unit as usize), LPARAM(0));
    }
    app.list_name_msg(h, WM_KEYDOWN, WPARAM(13), LPARAM(0));
    assert!(app.name_prompt.is_none());
    let id = app.ui.list.list.unwrap();
    assert_eq!(app.player.core.lock().lib.list(id).unwrap().name, "夜间音乐🎵");
    app.name_prompt = Some(NamePrompt::offscreen(Some(id), "通勤"));
    app.list_name_msg(h, WM_KEYDOWN, WPARAM(13), LPARAM(0));
    assert_eq!(app.player.core.lock().lib.list(id).unwrap().name, "通勤");
    let count = app.player.core.lock().lib.lists.len();
    app.name_prompt = Some(NamePrompt::offscreen(None, "取消的列表"));
    app.list_name_msg(h, WM_KEYDOWN, WPARAM(27), LPARAM(0));
    assert!(app.name_prompt.is_none());
    assert_eq!(app.player.core.lock().lib.lists.len(), count);
}

#[test]
fn playlist_name_dialog_ignores_empty_and_ime_confirmation() {
    use crate::gui::nameprompt::NamePrompt;
    let mut app = test_app("name_ime", Library::default());
    let h = HWND::default();
    let count = app.player.core.lock().lib.lists.len();
    app.name_prompt = Some(NamePrompt::offscreen(None, "  "));
    app.list_name_msg(h, WM_KEYDOWN, WPARAM(13), LPARAM(0));
    assert!(app.name_prompt.is_some());
    app.name_prompt = Some(NamePrompt::offscreen(None, "中文名称"));
    app.list_name_msg(h, WM_IME_STARTCOMPOSITION, WPARAM(0), LPARAM(0));
    app.list_name_msg(h, WM_KEYDOWN, WPARAM(13), LPARAM(0));
    app.list_name_msg(h, WM_KEYDOWN, WPARAM(27), LPARAM(0));
    assert!(app.name_prompt.is_some(), "输入法选择候选词时不能关闭弹框");
    assert_eq!(app.player.core.lock().lib.lists.len(), count);
    app.list_name_msg(h, WM_IME_ENDCOMPOSITION, WPARAM(0), LPARAM(0));
    app.list_name_msg(h, WM_KEYDOWN, WPARAM(13), LPARAM(0));
    assert!(app.name_prompt.is_none());
    assert_eq!(app.player.core.lock().lib.lists.len(), count + 1);
}

fn offers(items: &[Item], act: Act) -> bool {
    items.iter().any(|i| matches!(i, Item::Do { act: a, .. } if *a == act))
}

#[test]
fn playlist_delete_is_offered_only_for_user_lists() {
    let mut app = test_app("delete_menu", Library::default());
    assert!(!offers(&app.music_list_menu(), Act::DeleteList) && !offers(&app.row_menu(), Act::DeleteList), "默认列表不能删除");
    app.prompt_delete_list();
    assert!(app.name_prompt.is_none(), "默认列表不弹删除确认");
    app.finish_list_name(None, "通勤");
    assert!(offers(&app.music_list_menu(), Act::DeleteList), "左栏右键菜单必须能删除自建列表");
    assert!(offers(&app.row_menu(), Act::DeleteList), "歌曲区右键菜单必须能删除自建列表");
}

#[test]
fn playlist_delete_confirms_cancels_and_persists() {
    use crate::gui::nameprompt::NamePrompt;
    let mut app = test_app("delete", Library::default());
    let default = app.ui.list.list.unwrap();
    let h = HWND::default();
    app.finish_list_name(None, "第一个");
    let first = app.ui.list.list.unwrap();
    app.finish_list_name(None, "第二个");
    let second = app.ui.list.list.unwrap();
    let folder = wav_folder(&app);
    send(&mut app, AsyncMsg::Files(vec![folder], second));
    wait_for(|| app.player.core.lock().lib.list(second).unwrap().tracks.len() == 1);
    app.refresh_list();
    assert_eq!(app.ui.list.ids.len(), 1);

    // 取消（Esc、Tab 到「取消」再回车）不删除
    app.name_prompt = Some(NamePrompt::offscreen_delete(second, "第二个", 1));
    app.list_name_msg(h, WM_KEYDOWN, WPARAM(27), LPARAM(0));
    assert!(app.name_prompt.is_none() && app.player.core.lock().lib.list(second).is_some());
    app.name_prompt = Some(NamePrompt::offscreen_delete(second, "第二个", 1));
    app.list_name_msg(h, WM_KEYDOWN, WPARAM(9), LPARAM(0));
    app.list_name_msg(h, WM_KEYDOWN, WPARAM(13), LPARAM(0));
    assert!(app.name_prompt.is_none() && app.player.core.lock().lib.list(second).is_some());
    // 确认框里打字不改列表名
    app.name_prompt = Some(NamePrompt::offscreen_delete(second, "第二个", 1));
    app.list_name_msg(h, WM_CHAR, WPARAM('x' as usize), LPARAM(0));
    app.list_name_msg(h, WM_KEYDOWN, WPARAM(8), LPARAM(0));

    // 回车确认：列表没了，换到左栏里上面的那个，歌曲区不残留它的歌
    app.list_name_msg(h, WM_KEYDOWN, WPARAM(13), LPARAM(0));
    assert!(app.name_prompt.is_none());
    assert!(app.player.core.lock().lib.list(second).is_none());
    assert_eq!(app.ui.list.list, Some(first));
    app.refresh_list();
    assert!(app.ui.list.ids.is_empty());
    assert!(!app.music_lists().iter().any(|t| t.0 == second));
    let file = app.player.core.lock().dirs.library_file();
    wait_for(|| { let l = Library::load(&file); l.list(first).is_some() && l.list(second).is_none() });

    // 没选中它时删除（确认框开着的时候换了列表）：选中的列表不变
    app.select_music_list(default);
    app.delete_music_list(first);
    assert_eq!(app.ui.list.list, Some(default));
    assert_eq!(app.music_lists().len(), 1);
    // 内置列表删不掉
    app.delete_music_list(default);
    assert!(app.player.core.lock().lib.list(default).is_some());
    app.player.save(true);
    let restored = test_app("delete_reload", Library::load(&file));
    assert_eq!(restored.music_lists(), vec![(default, "默认".to_string())], "重启后删掉的列表不能回来");
}

#[test]
fn main_bar_and_owned_panes_share_topmost_and_group_z_order() {
    use crate::gui::window;

    let mut app = test_app("topmost_sync", Library::default());
    window::register(Some(crate::gui::wnd::wndproc));
    let bar = window::create_px("ap3-bar-test", -20_000, -20_000, 10, 10, true, None);
    let cover = window::create_px("ap3-cover-test", -20_000, -19_980, 10, 10, false, Some(bar));
    let eq = window::create_px("ap3-eq-test", -20_000, -19_960, 10, 10, false, Some(bar));
    let list = window::create_px("ap3-list-test", -19_980, -20_000, 10, 10, false, Some(bar));
    let foreign = window::create_px("ap3-foreign-test", -19_950, -20_000, 10, 10, true, None);
    for (p, h) in [(Pane::Bar, bar), (Pane::Cover, cover), (Pane::Eq, eq), (Pane::List, list)] {
        assert!(!h.is_invalid());
        app.win(p).hwnd = h;
        app.win(p).visible = true;
    }
    unsafe {
        for h in [bar, cover, eq, list, foreign] {
            let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
        }
    }
    let is_top = |h: HWND| unsafe { GetWindowLongW(h, GWL_EXSTYLE) & WS_EX_TOPMOST.0 as i32 != 0 };

    // 默认开启始终置顶：主播放条与三个附属面板都必须拿到 WS_EX_TOPMOST
    app.apply_topmost();
    assert_eq!([bar, cover, eq, list].map(is_top), [true, true, true, true], "主播放窗体与附属面板必须同时置顶");

    // 关闭始终置顶：四个窗口一起取消置顶
    app.act(Act::ToggleTopmost);
    assert_eq!([bar, cover, eq, list].map(is_top), [false, false, false, false], "取消置顶时四个窗口同步取消");

    // 非置顶下若有外部窗口夹在附属面板和主播放窗体之间，点击附属面板会把主播放窗体一起提到外部窗口之上
    unsafe {
        let _ = SetWindowPos(foreign, Some(list), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER);
        let _ = SetWindowPos(bar, Some(foreign), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER);
    }
    let bar_above_foreign = || unsafe {
        let mut cur = bar;
        loop {
            let Ok(next) = GetWindow(cur, GW_HWNDNEXT) else { break false };
            if next.is_invalid() {
                break false;
            }
            if next == foreign {
                break true;
            }
            cur = next;
        }
    };
    assert!(!bar_above_foreign());
    app.raise_main_group();
    assert!(bar_above_foreign(), "点击附属面板后主播放窗体也必须高于外部窗口");

    // 再次开启始终置顶：主窗体依然保持置顶
    app.act(Act::ToggleTopmost);
    assert_eq!([bar, cover, eq, list].map(is_top), [true, true, true, true]);

    unsafe {
        for h in [list, eq, cover, bar, foreign] {
            let _ = DestroyWindow(h);
        }
    }
}

#[test]
fn sort_menu_offers_all_display_toggles_and_auto_hide_sidebar() {
    let mut lib = Library::default();
    let list = lib.special_id(ListKind::Audition);
    let t1 = lib.upsert(crate::library::Track {
        path: "a.wav".into(),
        title: "晴天".into(),
        artist: "周杰伦".into(),
        album: "叶惠美".into(),
        duration: 269.0,
        ..Default::default()
    });
    let t2 = lib.upsert(crate::library::Track {
        path: "b.wav".into(),
        title: "七里香".into(),
        artist: "周杰伦".into(),
        album: "七里香".into(),
        duration: 299.0,
        ..Default::default()
    });
    lib.add_to_list(list, &[t1, t2], None);
    let mut app = test_app("sort_menu_opts", lib);

    let labels: Vec<String> = app
        .sort_menu()
        .into_iter()
        .map(|it| match it {
            Item::Do { label, check, .. } => format!("{}{label}", if check { "✓" } else { "" }),
            Item::Sep => "---".into(),
            _ => "?".into(),
        })
        .collect();
    assert_eq!(
        labels,
        vec![
            "按名称排序",
            "按艺人排序",
            "按专辑排序",
            "按时间长度排序",
            "---",
            "显示序号",
            "✓显示艺人",
            "显示专辑",
            "✓显示时间长度",
            "---",
            "艺人显示在前",
            "---",
            "✓显示斑马线",
            "---",
            "自动隐藏列表分栏",
        ]
    );

    // 斑马线开关确实改变奇数行底色
    let mut c_stripes = Canvas::new(app.sizes.list.0, app.sizes.list.1);
    app.paint(Pane::List, &mut c_stripes);
    app.act(Act::ListOpt(ListOpt::Stripes));
    let mut c_plain = Canvas::new(app.sizes.list.0, app.sizes.list.1);
    app.paint(Pane::List, &mut c_plain);
    assert_ne!(c_stripes.px, c_plain.px);

    // 序号、专辑、艺人在前、隐藏时长都能正常绘制并组合
    for opt in [ListOpt::Index, ListOpt::Album, ListOpt::ArtistFirst, ListOpt::Duration] {
        app.act(Act::ListOpt(opt));
    }
    let mut c_custom = Canvas::new(app.sizes.list.0, app.sizes.list.1);
    app.paint(Pane::List, &mut c_custom);
    assert_ne!(c_custom.px, c_plain.px);

    // 自动隐藏列表分栏：平时收起，移到左边缘展开，移回歌曲区或离开窗口再收起
    app.act(Act::ListOpt(ListOpt::AutoHideSidebar));
    assert_eq!(app.list_layout().tabs.w, 0);
    app.mouse_move(Pane::List, 10, 80);
    assert!(app.ui.list.sidebar_peek && app.list_layout().tabs.w >= playlist::TAB_W);
    app.mouse_move(Pane::List, 35, 120);
    assert!(app.ui.list.sidebar_peek);
    app.mouse_move(Pane::List, 140, 120);
    assert!(!app.ui.list.sidebar_peek && app.list_layout().tabs.w == 0);
    app.mouse_move(Pane::List, 10, 80);
    assert!(app.ui.list.sidebar_peek);
    app.mouse_leave(Pane::List);
    assert!(!app.ui.list.sidebar_peek && app.list_layout().tabs.w == 0);
}
