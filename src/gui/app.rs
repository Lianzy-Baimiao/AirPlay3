//! 原生界面主体：一组吸附在一起的分层窗口（播放条 + 歌词图片 + 均衡器 + 音乐列表），与原版布局一致。

use std::cell::RefCell;
use std::time::Instant;

use crossbeam_channel::Sender;
use windows::Win32::Foundation::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use super::canvas::{Canvas, R};
use super::panels::{bar, cover, eq, playlist};
use super::window::{self, Surface};
use crate::controller::Command;
use crate::player::Player;
use crate::player::nowplaying::SharedNow;

pub const WM_APP_REPAINT: u32 = WM_APP + 1;
pub const WM_APP_ASYNC: u32 = WM_APP + 2;
pub const WM_APP_TRAY: u32 = WM_APP + 3;
pub const TIMER_ANIM: usize = 1;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pane {
    Bar,
    Cover,
    Eq,
    List,
}

pub const PANES: [Pane; 4] = [Pane::Bar, Pane::Cover, Pane::Eq, Pane::List];

/// 可调整的面板尺寸（外框）
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sizes {
    pub list: (i32, i32),
    pub cover: (i32, i32),
    /// 播放条宽度（原版可调，高度固定）
    pub bar_w: i32,
}

impl Sizes {
    pub fn size(&self, p: Pane) -> (i32, i32) {
        match p {
            Pane::Bar => (self.bar_w, bar::H),
            Pane::Cover => self.cover,
            Pane::Eq => (eq::W, eq::H),
            Pane::List => self.list,
        }
    }
    /// 默认位置：相对播放条左上角（默认尺寸时与原版布局一致）
    pub fn default_offset(&self, p: Pane) -> (i32, i32) {
        match p {
            Pane::Bar => (0, 0),
            Pane::Cover => (0, 65),
            Pane::Eq => (0, 65 + self.cover.1 - 3),
            Pane::List => (self.bar_w - 3, 0),
        }
    }
    pub fn from_settings(w: &crate::config::WindowState) -> Sizes {
        let fit = |v: [i32; 2], (min, max): ((i32, i32), (i32, i32))| (v[0].clamp(min.0, max.0), v[1].clamp(min.1, max.1));
        Sizes { list: fit(w.list_size, (playlist::MIN, playlist::MAX)), cover: fit([w.cover_w, w.cover_h], (cover::MIN, cover::MAX)), bar_w: w.bar_w.clamp(bar::MIN_W, bar::MAX_W) }
    }
}

pub struct Win {
    pub hwnd: HWND,
    pub canvas: Canvas,
    pub surface: Surface,
    pub dirty: bool,
    pub visible: bool,
    /// 窗口左上角（屏幕坐标）
    pub pos: (i32, i32),
    /// 正在播放的出现 / 关闭动画（见 anim.rs）
    pub anim: Option<super::anim::Anim>,
}

pub struct App {
    pub player: Player,
    pub now: SharedNow,
    pub cmds: Sender<Command>,
    pub wins: Vec<(Pane, Win)>,
    pub ui: super::state::UiState,
    pub started: Instant,
    pub quitting: bool,
    pub sizes: Sizes,
    pub menu: Option<super::menu::Menu>,
    pub search: Option<super::lyricdlwin::LyricSearch>,
    /// 「设置用户配置数据及歌词图片缓存保存位置」窗口
    pub cfgdir: Option<super::cfgdirwin::CfgDirWin>,
    pub name_prompt: Option<super::nameprompt::NamePrompt>,
    /// 主界面的关闭动画播完以后要做的事（最小化、退出……，见 anim.rs）
    pub after: Option<super::anim::After>,
    /// 主界面不在屏幕上：最小化了 / 缩到托盘了
    pub away: Option<super::anim::Away>,
    pub settings_win: Option<super::settingswin::SettingsWin>,
    pub desk: Option<super::desklyric::DeskLyric>,
    pub taskbar: Option<super::taskbar::TaskbarLyric>,
    pub thumbbar: Option<super::thumbbar::Thumbbar>,
    pub thumbbar_ready: bool,
    pub thumbbar_retry_at: Option<Instant>,
    pub minibar: Option<super::minibar::Minibar>,
    /// 系统媒体控制（「启用全局多媒体键盘支持」开启时）
    pub smtc: Option<crate::platform::smtc::Smtc>,
    pub smtc_retry_at: Option<Instant>,
    /// 电台字幕（Windows 的实时辅助字幕）；没开时什么也不做
    pub captions: crate::platform::livecaptions::Captions,
    pub hotkey_failed: Vec<crate::config::HotkeyAction>,
    pub async_tx: crossbeam_channel::Sender<super::actions::AsyncMsg>,
    pub async_rx: crossbeam_channel::Receiver<super::actions::AsyncMsg>,
}

thread_local! {
    pub static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

impl App {
    pub fn win(&mut self, p: Pane) -> &mut Win {
        &mut self.wins.iter_mut().find(|(q, _)| *q == p).expect("pane").1
    }

    pub fn win_ref(&self, p: Pane) -> &Win {
        &self.wins.iter().find(|(q, _)| *q == p).expect("pane").1
    }

    /// 播放条窗口左上角（屏幕坐标）
    pub fn bar_pos(&self) -> (i32, i32) {
        self.wins[0].1.pos
    }

    /// 面板外框（屏幕坐标）
    pub fn rect_of(&self, p: Pane) -> R {
        let (x, y) = self.win_ref(p).pos;
        let (w, h) = self.sizes.size(p);
        R::new(x, y, w, h)
    }

    /// 只移动一个面板
    pub fn place(&mut self, p: Pane, x: i32, y: i32) {
        let w = self.win(p);
        if w.pos == (x, y) {
            return;
        }
        w.pos = (x, y);
        unsafe {
            let _ = SetWindowPos(w.hwnd, None, super::scale::to_px(x), super::scale::to_px(y), 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }

    /// 保存播放条位置、各面板相对播放条的位置与尺寸
    pub fn save_layout(&mut self) {
        let (bx, by) = self.bar_pos();
        let off = [Pane::Cover, Pane::Eq, Pane::List].map(|p| {
            let (x, y) = self.win_ref(p).pos;
            [x - bx, y - by]
        });
        let px = |p: (i32, i32)| [super::scale::to_px(p.0), super::scale::to_px(p.1)];
        let mini = self.minibar.as_ref().map(|m| (m.normal, [px(m.top.pos), px(m.bottom.pos)]));
        let mut g = self.player.core.lock();
        let w = &mut g.settings.window;
        // 播放条的位置存实际像素（换了缩放也还在屏幕上原来的地方）；面板相对它的位置、尺寸是逻辑像素。
        // 迷你条模式下隐藏的主界面跟着控制条走：存的是进入迷你条之前的位置，另外记下两条迷你条的位置
        let (mx, my) = mini.map_or((super::scale::to_px(bx), super::scale::to_px(by)), |m| m.0);
        w.main = Some(crate::config::WinRect { x: mx as f32, y: my as f32, w: 625.0, h: 431.0 });
        if let Some((_, strips)) = mini {
            w.mini_strips = Some(strips);
        }
        w.list_size = [self.sizes.list.0, self.sizes.list.1];
        (w.cover_w, w.cover_h) = self.sizes.cover;
        w.bar_w = self.sizes.bar_w;
        w.pane_offsets = Some(off);
        let list = &self.ui.list;
        if list.ids_key.is_some() {
            g.settings.list.selected = list.list;
            // 搜索仅隐藏曲目，保存时从完整歌单校验选择。
            g.settings.list.selected_track = list.list.and_then(|id| g.lib.list(id))
                .and_then(|playlist| list.selected_track(&playlist.tracks));
        }
        g.touch_settings();
    }

    pub fn pane_of(&self, hwnd: HWND) -> Option<Pane> {
        self.wins.iter().find(|(_, w)| w.hwnd == hwnd).map(|(p, _)| *p)
    }

    pub fn bar_hwnd(&self) -> HWND {
        self.wins[0].1.hwnd
    }

    pub fn dirty(&mut self, p: Pane) {
        self.win(p).dirty = true;
    }

    /// 「颜色透明」改了：换主题、所有窗口按新的「透明雾化」设置，然后全部重画
    pub fn apply_theme(&mut self) {
        let t = super::theme::Theme::from_settings(&self.player.core.lock().settings.theme);
        let frost_changed = super::theme::get().frost != t.frost;
        super::theme::set(t);
        if frost_changed {
            let mut hwnds: Vec<HWND> = self.wins.iter().map(|(_, w)| w.hwnd).collect();
            if let Some(m) = &self.minibar {
                hwnds.extend([m.top.hwnd, m.bottom.hwnd]);
            }
            hwnds.extend(self.settings_win.as_ref().map(|s| s.win.hwnd));
            for h in hwnds {
                super::window::set_frost(h, t.frost);
            }
            // 自动渐隐期间隐去的面板雾化关着（见 autofade.rs），完全显示后再按设置打开
            self.sync_pane_frost();
        }
        self.dirty_all();
        if let Some(m) = self.minibar.as_mut() {
            m.top.dirty = true;
            m.bottom.dirty = true;
        }
        if let Some(w) = self.search.as_mut().map(|s| &mut s.win) {
            w.dirty = true;
        }
    }

    pub fn dirty_all(&mut self) {
        for (_, w) in &mut self.wins {
            w.dirty = true;
        }
        // 配置窗口里的值可能被菜单、拖动改了
        if let Some(s) = self.settings_win.as_mut() {
            s.win.dirty = true;
        }
        if let Some(n) = self.name_prompt.as_mut() { n.win.dirty = true; }
    }

    /// 把所有需要重绘的窗口画好并提交
    pub fn flush(&mut self) {
        if self.name_prompt.as_ref().is_some_and(|n| n.win.dirty) { self.paint_list_name(); }
        if self.search.as_ref().is_some_and(|s| s.win.dirty) {
            self.paint_search();
        }
        if self.settings_win.as_ref().is_some_and(|s| s.win.dirty) {
            self.paint_settings();
        }
        if self.cfgdir.as_ref().is_some_and(|w| w.win.dirty) {
            self.paint_cfgdir();
        }
        for i in 0..self.wins.len() {
            let (p, ref w) = self.wins[i];
            // 关掉的面板在播关闭动画时也要画
            let closing = w.anim.is_some_and(|a| a.dir == super::anim::Dir::Out);
            if !w.dirty || !(self.pane_shown(i) || closing) || !self.paints(p) {
                continue;
            }
            // 自动渐隐已经隐完的面板不用画（重新显示时会再标记重画）
            if self.ui.fade.hidden(p) {
                continue;
            }
            self.paint_pane(i);
        }
    }

    /// 画第 i 个窗口并提交（出现动画还没完时画动画的这一帧，并保持待重画）
    pub fn paint_pane(&mut self, i: usize) {
        {
            let pane = self.wins[i].0;
            let (cw, ch) = self.sizes.size(pane);
            let mut canvas = std::mem::replace(&mut self.wins[i].1.canvas, Canvas::new(0, 0));
            if canvas.w != cw || canvas.h != ch || canvas.scale != super::scale::get() {
                canvas = Canvas::new(cw, ch);
            }
            self.paint(pane, &mut canvas);
            let animating = self.apply_anim(i, &mut canvas);
            if super::resize::limits(pane).is_some() {
                super::resize::grip_margins(&mut canvas, pane);
            }
            // 自动渐隐：面板整体变透明（连调整大小用的边一起，隐去后整个窗口点不到）
            super::anim::fade(&mut canvas, self.ui.fade.level_of(pane));
            // 仅调试构建：AIRPLAY3_DUMP=<目录> 时把各面板（含透明通道）存成 PNG，用于制作说明文档截图
            #[cfg(debug_assertions)]
            if let Some(dir) = std::env::var_os("AIRPLAY3_DUMP") {
                let dir = std::path::PathBuf::from(dir);
                let tmp = dir.join(format!("{pane:?}.tmp.png"));
                if canvas.save_png(&tmp).is_ok() {
                    let _ = std::fs::rename(&tmp, dir.join(format!("{pane:?}.png")));
                }
                // AIRPLAY3_DUMP_SEQ：动画的每一帧另存一份（文件名里是启动后的毫秒数），和原版逐帧对比
                if self.wins[i].1.anim.is_some() || animating {
                    canvas.dump_seq(&format!("{pane:?}"), self.started.elapsed().as_millis());
                }
            }
            let w = &mut self.wins[i].1;
            w.surface.present(w.hwnd, &canvas, w.pos.0, w.pos.1);
            w.canvas = canvas;
            w.dirty = animating;
        }
    }

    /// 「恢复默认位置」：播放条回到主显示器中央，各面板回到默认的相对位置（大小不变）；迷你条一起回来
    pub fn reset_layout(&mut self) {
        let (x, y) = super::state::default_origin();
        for p in [Pane::Bar, Pane::Cover, Pane::Eq, Pane::List] {
            let (ox, oy) = self.sizes.default_offset(p);
            self.place(p, x + ox, y + oy);
        }
        match self.minibar.as_mut() {
            // 迷你条模式下：退出时主界面也回到默认位置
            Some(m) => m.normal = (super::scale::to_px(x), super::scale::to_px(y)),
            // 下次进入迷你条模式时也从默认位置开始
            None => self.player.core.lock().settings.window.mini_strips = None,
        }
        self.reset_minibar();
        self.save_layout();
        self.player.save(false);
        self.dirty_all();
    }

    /// 把播放条移到 (x, y)，所有面板（含已脱离的）平移同样的距离（迷你条拖动时用）
    pub fn move_to(&mut self, x: i32, y: i32) {
        let (bx, by) = self.bar_pos();
        let (dx, dy) = (x - bx, y - by);
        for (_, w) in &mut self.wins {
            w.pos = (w.pos.0 + dx, w.pos.1 + dy);
            unsafe {
                let _ = SetWindowPos(w.hwnd, None, super::scale::to_px(w.pos.0), super::scale::to_px(w.pos.1), 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
            }
        }
    }
}

/// 矩形（逻辑像素）是否有一部分在某个显示器上（拔掉显示器后，留在那边的面板回到默认位置）
pub(super) fn on_screen(r: R) -> bool {
    on_screen_px(super::scale::rect_px(r))
}

/// 同 `on_screen`，矩形是实际像素
pub(super) fn on_screen_px(r: R) -> bool {
    use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONULL, MonitorFromRect};
    let rc = RECT { left: r.x, top: r.y, right: r.right(), bottom: r.bottom() };
    !unsafe { MonitorFromRect(&rc, MONITOR_DEFAULTTONULL) }.is_invalid()
}

/// 任意线程：请求界面刷新
pub fn post_repaint(bar: isize) {
    unsafe {
        let _ = PostMessageW(Some(HWND(bar as _)), WM_APP_REPAINT, WPARAM(0), LPARAM(0));
    }
}

/// 创建窗口并运行消息循环（阻塞直到退出）。`bar_slot` 用于让后台线程投递重绘消息。
pub fn run(player: Player, now: SharedNow, cmds: Sender<Command>, start_hidden: bool, bar_slot: &std::sync::atomic::AtomicIsize) {
    // 声明在 App 之前，消息循环结束、App 释放后才反初始化。
    let _apartment = crate::platform::com::UiApartment::new().map_err(|e| log::warn!("UI COM / WinRT 初始化失败: {e}")).ok();
    super::thumbbar::taskbar_button_created_msg();
    // 按显示器声明 DPI 感知（系统不再把窗口拉伸变糊，换了显示缩放会发 WM_DPICHANGED），由程序自己按缩放画：
    // 跟随播放条所在显示器的显示缩放，或用户选的百分比
    unsafe {
        use windows::Win32::UI::HiDpi::*;
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let (sx, sy) = super::state::saved_origin_px(&player).unwrap_or((0, 0));
    super::scale::set_system(super::scale::monitor_percent(sx + 40, sy + 20));
    #[allow(unused_mut)]
    let mut zoom = player.core.lock().settings.window.zoom;
    // 仅调试构建：AIRPLAY3_ZOOM=<百分比> 时用这个缩放（自测）
    #[cfg(debug_assertions)]
    if let Some(z) = std::env::var("AIRPLAY3_ZOOM").ok().and_then(|v| v.parse().ok()) {
        zoom = Some(z);
    }
    super::scale::set_percent(super::scale::effective(zoom));
    log::info!("界面缩放 {}%（系统 {}%）", super::scale::percent(), super::scale::system());
    window::register(Some(super::wnd::wndproc));
    let (x, y) = super::state::initial_origin(&player);
    let (sizes, saved) = {
        let g = player.core.lock();
        // 先设好颜色透明（新建的窗口按它决定是否雾化）
        super::theme::set(super::theme::Theme::from_settings(&g.settings.theme));
        (Sizes::from_settings(&g.settings.window), g.settings.window.pane_offsets)
    };
    let mut wins = Vec::new();
    let bar_hwnd = window::create("AirPlay3", x, y, sizes.bar_w, bar::H, true, None);
    for p in PANES {
        let (w, h) = sizes.size(p);
        // 上次保存的位置（面板可能已脱离）；不在任何显示器上时回到默认位置
        let saved = match p {
            Pane::Cover => saved.map(|o| o[0]),
            Pane::Eq => saved.map(|o| o[1]),
            Pane::List => saved.map(|o| o[2]),
            Pane::Bar => None,
        };
        let def = sizes.default_offset(p);
        let (dx, dy) = saved.map(|o| (o[0], o[1])).filter(|&(dx, dy)| on_screen(R::new(x + dx, y + dy, w, h))).unwrap_or(def);
        let (px, py) = (x + dx, y + dy);
        let hwnd = if p == Pane::Bar { bar_hwnd } else { window::create("AirPlay3", px, py, w, h, false, Some(bar_hwnd)) };
        wins.push((p, Win { hwnd, canvas: Canvas::new(w, h), surface: Surface::new(w, h), dirty: true, visible: true, pos: (px, py), anim: None }));
    }
    bar_slot.store(bar_hwnd.0 as isize, std::sync::atomic::Ordering::Release);
    let ui = super::state::UiState::new(&player);
    let (async_tx, async_rx) = crossbeam_channel::unbounded();
    let app = App { player, now, cmds, wins, ui, started: Instant::now(), quitting: false, sizes, menu: None, search: None, cfgdir: None, name_prompt: None, after: None, away: None, settings_win: None, hotkey_failed: Vec::new(), desk: None, taskbar: None, thumbbar: None, thumbbar_ready: false, thumbbar_retry_at: None, minibar: None, smtc: None, smtc_retry_at: None, captions: Default::default(), async_tx, async_rx };
    APP.with(|a| *a.borrow_mut() = Some(app));
    super::wnd::after_create(start_hidden);
    unsafe {
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    APP.with(|a| a.borrow_mut().take());
}
