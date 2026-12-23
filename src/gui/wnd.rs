//! 窗口过程：把 Win32 消息分发给 App。

use windows::Win32::Foundation::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
use windows::Win32::UI::WindowsAndMessaging::*;

use super::app::{APP, App, Pane, TIMER_ANIM, WM_APP_ASYNC, WM_APP_REPAINT, WM_APP_TRAY};
use super::scale;

const TIMER_LOCATE: usize = 2;

/// 调试构建的自测：等有歌曲后打开「下载歌词」窗口
#[cfg(debug_assertions)]
const TIMER_TEST_SEARCH: usize = 7;

const WM_MOUSELEAVE: u32 = 0x02A3;

pub fn lo(l: LPARAM) -> i32 {
    (l.0 & 0xFFFF) as i16 as i32
}
pub fn hi(l: LPARAM) -> i32 {
    ((l.0 >> 16) & 0xFFFF) as i16 as i32
}

// Shell 可在更新窗口时同步回调。等外层处理结束再投递，避免嵌套消息循环反复取出同一消息。
thread_local! {
    static DEFERRED_TASKBAR: std::cell::RefCell<Vec<(HWND, u32, WPARAM, LPARAM)>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn post_deferred_taskbar() {
    DEFERRED_TASKBAR.with_borrow_mut(|pending| {
        for (hwnd, msg, wp, lp) in pending.drain(..) {
            if let Err(e) = unsafe { PostMessageW(Some(hwnd), msg, wp, lp) } {
                log::warn!("转发任务栏消息失败: {e}");
            }
        }
    });
}

pub unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let r = APP.with(|a| {
        let Ok(mut g) = a.try_borrow_mut() else {
            // 只暂存缩略图点击和重建通知，由 handle 再校验主窗口。
            let click = msg == WM_COMMAND && super::thumbbar::command(hwnd, wp, lp).is_some();
            if click || (msg >= 0xC000 && msg == super::thumbbar::taskbar_button_created_msg()) {
                DEFERRED_TASKBAR.with_borrow_mut(|pending| pending.push((hwnd, msg, wp, lp)));
                return Some(LRESULT(0));
            }
            return None;
        };
        let app = g.as_mut()?;
        let r = app.handle(hwnd, msg, wp, lp);
        app.flush();
        drop(g);
        post_deferred_taskbar();
        r
    });
    match r {
        Some(v) => v,
        None => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

/// 创建后：显示窗口、启动动画定时器、托盘、热键、拖放
pub fn after_create(start_hidden: bool) {
    APP.with(|a| {
        let mut g = a.borrow_mut();
        let Some(app) = g.as_mut() else { return };
        let bar = app.bar_hwnd();
        let show = app.ui.snap.show;
        let s = app.player.core.lock().settings.window.clone();
        // 原版启动时的动画：面板的框从中心长出来、播放条等 0.17 秒再淡入；直接缩到托盘启动时不画
        if start_hidden {
            app.away = Some(super::anim::Away::Tray);
        } else {
            for (p, on) in [(Pane::Bar, true), (Pane::Cover, s.show_cover), (Pane::Eq, s.show_eq), (Pane::List, s.show_list)] {
                if on {
                    let delay = if p == Pane::Bar { super::anim::BAR_DELAY } else { 0.0 };
                    app.win(p).anim = Some(super::anim::Anim::open(delay));
                }
            }
        }
        app.tick();
        app.flush();
        unsafe {
            for (p, w) in &app.wins {
                DragAcceptFiles(w.hwnd, true);
                let on = match p {
                    Pane::Bar => true,
                    Pane::Cover => s.show_cover,
                    Pane::Eq => s.show_eq,
                    Pane::List => s.show_list,
                };
                if !start_hidden && on {
                    let _ = ShowWindow(w.hwnd, if *p == Pane::Bar { SW_SHOW } else { SW_SHOWNOACTIVATE });
                }
            }
            SetTimer(Some(bar), TIMER_ANIM, 30, None);
        }
        let _ = show;
        for (i, p) in [Pane::Cover, Pane::Eq, Pane::List].into_iter().enumerate() {
            app.win(p).visible = [s.show_cover, s.show_eq, s.show_list][i];
        }
        // 上次是在小一点的缩放下存的位置：放大后超出屏幕的话整组挪回来
        app.keep_layout_on_screen();
        super::tray::add(bar);
        app.register_hotkeys();
        app.apply_topmost();
        app.sync_desk_lyric();
        app.sync_taskbar_lyric();
        // 整理旧版本留下的文件关联（多关联的格式、所有文件的「打开方式」里都有本程序、exe 移动过）
        if !(cfg!(debug_assertions) && std::env::var_os("AIRPLAY3_TEST_ALONE").is_some()) {
            std::thread::spawn(|| crate::platform::shell::tidy_associations(&super::settings_layout::group_exts(None)));
        }
        // 仅调试构建：自动化自测时直接打开某个窗口
        #[cfg(debug_assertions)]
        match std::env::var("AIRPLAY3_TEST_OPEN").as_deref() {
            Ok("settings") => app.open_settings(),
            Ok(s) if s.starts_with("settings:") => app.act(super::menu::Act::SettingsTab(s[9..].parse().unwrap_or(0))),
            Ok("minibar") => app.toggle_minibar(),
            Ok("search") => unsafe {
                SetTimer(Some(app.bar_hwnd()), TIMER_TEST_SEARCH, 200, None);
            },
            Ok("radio") => app.show_radio_tab(true),
            // 播放第一个清单的第一个电台（主界面）
            Ok("radio-play") => app.play_radio(0),
            // 播放第一个清单的第一个电台，再换成迷你条
            Ok("radio-minibar") => {
                app.play_radio(0);
                app.toggle_minibar();
            }
            _ => {}
        }
        #[cfg(debug_assertions)]
        if let Ok(spec) = std::env::var("AIRPLAY3_TEST_DRAG") {
            app.test_drags(&spec);
        }
    });
    post_deferred_taskbar();
}

impl App {
    /// 定位期间只给音乐列表补帧。普通刷新也推进动画，计时器不可用时仍能到达目标。
    pub(super) fn start_locate_timer(&self) {
        let hwnd = self.win_ref(Pane::List).hwnd;
        if !hwnd.is_invalid() {
            unsafe { SetTimer(Some(hwnd), TIMER_LOCATE, 15, None) };
        }
    }

    pub fn handle(&mut self, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        if hwnd == self.bar_hwnd() {
            if msg == super::thumbbar::taskbar_button_created_msg() {
                self.thumbbar = None;
                self.thumbbar_ready = true;
                self.thumbbar_retry_at = None;
                self.tick_thumbbar();
                return Some(LRESULT(0));
            }
            if msg == WM_COMMAND && let Some(command) = super::thumbbar::command(hwnd, wp, lp) {
                log::debug!("任务栏媒体按钮: {command:?}，附带窗口: {}", lp.0 != 0);
                let _ = self.cmds.send(command);
                return Some(LRESULT(0));
            }
        }
        if let Some(r) = self.list_name_msg(hwnd, msg, wp, lp) { return Some(r); }
        if let Some(r) = self.menu_msg(hwnd, msg, wp, lp) {
            return Some(r);
        }
        if let Some(r) = self.search_msg(hwnd, msg, wp, lp) {
            return Some(r);
        }
        if let Some(r) = self.cfgdir_msg(hwnd, msg, wp, lp) {
            return Some(r);
        }
        if let Some(r) = self.settings_msg(hwnd, msg, wp, lp) {
            return Some(r);
        }
        if let Some(r) = self.desk_msg(hwnd, msg, wp, lp) {
            return Some(r);
        }
        if let Some(r) = self.taskbar_msg(hwnd, msg, wp, lp) {
            return Some(r);
        }
        if msg == super::taskbar::taskbar_created_msg() && hwnd == self.bar_hwnd() {
            // 资源管理器重启：重新加托盘图标、重新嵌入任务栏
            super::tray::add(hwnd);
            self.taskbar = None;
            self.sync_taskbar_lyric();
            return Some(LRESULT(0));
        }
        // 播放条（迷你条模式下是迷你条的控制条）到了另一个显示缩放的显示器上，或系统里改了显示缩放：
        // 跟随系统时按新缩放重画（不用系统建议的窗口大小，窗口大小由画布决定）
        if msg == WM_DPICHANGED {
            let lead = self.minibar.as_ref().map_or(self.bar_hwnd(), |m| m.top.hwnd);
            if hwnd == lead {
                self.on_dpi_changed(((wp.0 >> 16) & 0xFFFF) as u32);
            }
            return Some(LRESULT(0));
        }
        // 仅调试构建：自测时模拟显示缩放变了（WM_DPICHANGED 带指针，不能跨进程投递）；wParam = 新的 DPI
        #[cfg(debug_assertions)]
        if msg == WM_APP + 9 {
            self.on_dpi_changed(wp.0 as u32);
            return Some(LRESULT(0));
        }
        // 仅调试构建：自测迷你条。wParam 低 4 位：0 = 进入 / 退出迷你条，1 = 拖控制条，2 = 拖歌词条；
        // 拖动的位移在 4..16 位（dx + 2048）和 16..28 位（dy + 2048）
        #[cfg(debug_assertions)]
        if msg == WM_APP + 10 {
            let (op, dx, dy) = (wp.0 & 0xF, ((wp.0 >> 4) & 0xFFF) as i32 - 2048, ((wp.0 >> 16) & 0xFFF) as i32 - 2048);
            match op {
                0 => self.toggle_minibar(),
                1 | 2 => {
                    let r = self.test_minibar_drag(op - 1, dx, dy);
                    log::info!("自测拖动迷你条 {op} ({dx}, {dy}) -> {r:?}");
                }
                _ => {}
            }
            return Some(LRESULT(0));
        }
        // 仅调试构建：自测自动渐隐。wParam：0 = 用真实的鼠标位置，1 = 当作鼠标在主界面上，2 = 当作不在
        #[cfg(debug_assertions)]
        if msg == WM_APP + 11 {
            self.ui.fade.test_cursor = match wp.0 {
                1 => Some(true),
                2 => Some(false),
                _ => None,
            };
            log::info!("自测自动渐隐：鼠标 {:?}，不透明度 {:.2}", self.ui.fade.test_cursor, self.ui.fade.level);
            return Some(LRESULT(0));
        }
        if let Some(r) = self.minibar_msg(hwnd, msg, wp, lp) {
            return Some(r);
        }
        let pane = self.pane_of(hwnd)?;
        match msg {
            WM_TIMER if wp.0 == TIMER_ANIM => self.tick(),
            WM_TIMER if wp.0 == TIMER_LOCATE && pane == Pane::List => {
                self.tick_locate(std::time::Instant::now());
                if self.ui.list.locate.is_none() {
                    unsafe { let _ = KillTimer(Some(hwnd), TIMER_LOCATE); }
                }
            }
            // 仅调试构建：等开始播放后再打开「下载歌词」窗口（AIRPLAY3_TEST_OPEN=search）
            #[cfg(debug_assertions)]
            WM_TIMER if wp.0 == TIMER_TEST_SEARCH => {
                if self.ui.snap.current.is_some() {
                    unsafe {
                        let _ = KillTimer(Some(hwnd), TIMER_TEST_SEARCH);
                    }
                    self.open_lyric_search();
                }
            }
            WM_APP_REPAINT => self.tick(),
            WM_APP_ASYNC => self.drain_async(),
            WM_APP_TRAY => self.on_tray(lp.0 as u32),
            WM_MOUSEMOVE => {
                self.track_leave(hwnd);
                self.mouse_move(pane, scale::lx(lp), scale::ly(lp));
            }
            WM_MOUSELEAVE => self.mouse_leave(pane),
            WM_MOUSEACTIVATE if pane != Pane::Bar => {
                self.raise_main_group();
                return None;
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                if pane != Pane::Bar {
                    self.raise_main_group();
                }
                unsafe { SetCapture(hwnd) };
                let ctrl = wp.0 & 0x0008 != 0;
                let shift = wp.0 & 0x0004 != 0;
                self.mouse_down(pane, scale::lx(lp), scale::ly(lp), msg == WM_LBUTTONDBLCLK, ctrl, shift);
            }
            WM_CAPTURECHANGED | WM_CANCELMODE if matches!(self.ui.drag, super::state::Drag::Lyric(_) | super::state::Drag::CoverBrightness) => {
                let save = matches!(self.ui.drag, super::state::Drag::CoverBrightness);
                self.ui.drag = super::state::Drag::None;
                if msg == WM_CANCELMODE { unsafe { let _ = ReleaseCapture(); } }
                if save { self.player.save(false); }
                self.dirty(Pane::Cover);
            }
            WM_LBUTTONUP => {
                unsafe {
                    let _ = ReleaseCapture();
                }
                self.mouse_up(pane, scale::lx(lp), scale::ly(lp));
            }
            WM_RBUTTONUP => self.right_click(pane, scale::lx(lp), scale::ly(lp)),
            WM_MOUSEWHEEL => {
                // 全局鼠标滚轮关着时，只有本程序在前台才响应滚轮
                if !self.player.core.lock().settings.general.global_wheel && !super::window::foreground_is_ours() {
                    return Some(LRESULT(0));
                }
                let delta = ((wp.0 >> 16) & 0xFFFF) as i16 as i32;
                let mut pt = POINT { x: lo(lp), y: hi(lp) };
                unsafe {
                    let _ = windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut pt);
                }
                self.wheel(pane, scale::point_logical(pt.x), scale::point_logical(pt.y), delta);
            }
            super::ime::WM_IME_STARTCOMPOSITION if self.ui.list.search_focus => {
                self.place_caret_ime();
                return None;
            }
            WM_SETFOCUS if pane == Pane::List && self.ui.list.search_focus => {
                unsafe {
                    let _ = CreateCaret(hwnd, None, scale::to_px(2).max(1), scale::to_px(13).max(1));
                }
                self.place_caret();
                return None;
            }
            WM_CHAR => self.on_char(wp.0 as u32),
            WM_KEYDOWN => self.on_key(VIRTUAL_KEY(wp.0 as u16)),
            WM_DROPFILES => {
                let files = drop_files(HDROP(wp.0 as _));
                self.drop_files(pane, files);
            }
            WM_HOTKEY => self.on_hotkey(wp.0 as i32),
            crate::platform::mediakeys::WM_APP_MEDIAKEY => {
                use crate::controller::Command as C;
                let c = match wp.0 {
                    0 => C::Mute,
                    1 => C::VolumeDown,
                    _ => C::VolumeUp,
                };
                let _ = self.cmds.send(c);
            }
            WM_COPYDATA => {
                // 第二个实例转交的文件
                let Some(files) = crate::platform::instance::parse(lp) else { return None };
                if !files.is_empty() {
                    crate::controller::open_files(&self.player, files);
                }
                self.restore();
                return Some(LRESULT(1));
            }
            WM_SETCURSOR => {
                let (cx, cy) = scale::cursor_px();
                let mut pt = POINT { x: cx, y: cy };
                unsafe {
                    let _ = windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut pt);
                    SetCursor(LoadCursorW(None, self.cursor_for(pane, scale::point_logical(pt.x), scale::point_logical(pt.y))).ok());
                }
                return Some(LRESULT(1));
            }
            WM_CLOSE => {
                self.request_close();
                return Some(LRESULT(0));
            }
            // 系统发来的最小化 / 还原命令（Alt+空格菜单、任务栏按钮等）：和我们自己的按钮一样播动画
            WM_SYSCOMMAND if pane == Pane::Bar && (wp.0 & 0xFFF0) as u32 == SC_MINIMIZE => self.minimize(),
            WM_SYSCOMMAND if pane == Pane::Bar && (wp.0 & 0xFFF0) as u32 == SC_RESTORE && unsafe { IsIconic(hwnd).as_bool() } => self.restore(),
            // 不经过上面的最小化（Win+M、显示桌面……）也记下来；从任务栏还原时把面板显示出来
            WM_SIZE if pane == Pane::Bar => {
                if wp.0 as u32 == SIZE_MINIMIZED && self.away.is_none() {
                    self.away = Some(super::anim::Away::Iconic);
                } else if wp.0 as u32 == SIZE_RESTORED && self.away == Some(super::anim::Away::Iconic) {
                    self.on_restored();
                }
                return None;
            }
            // 关机、注销：立刻保存退出（来不及播动画）
            WM_ENDSESSION if pane == Pane::Bar && wp.0 != 0 => {
                self.quit();
                self.quit_now();
                return Some(LRESULT(0));
            }
            WM_DESTROY if pane == Pane::Bar => {
                super::tray::remove(hwnd);
                unsafe { PostQuitMessage(0) };
            }
            _ => return None,
        }
        Some(LRESULT(0))
    }

    pub(super) fn track_leave(&mut self, hwnd: HWND) {
        // 仅调试构建：自测脚本用投递的鼠标消息模拟悬停，此时真实光标不在窗口上，不能注册离开通知
        #[cfg(debug_assertions)]
        if std::env::var_os("AIRPLAY3_TEST_NOLEAVE").is_some() {
            return;
        }
        let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
        unsafe {
            let _ = TrackMouseEvent(&mut t);
        }
    }
}

fn drop_files(h: HDROP) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    unsafe {
        let n = DragQueryFileW(h, u32::MAX, None);
        for i in 0..n {
            let len = DragQueryFileW(h, i, None) as usize;
            let mut buf = vec![0u16; len + 1];
            DragQueryFileW(h, i, Some(&mut buf));
            out.push(std::path::PathBuf::from(String::from_utf16_lossy(&buf[..len])));
        }
        DragFinish(h);
    }
    out
}
