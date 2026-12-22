//! 界面状态与每帧更新（悬停淡入、标语切换、歌词/封面过渡、列表数据）。

use std::time::{Duration, Instant};

use super::app::{App, Pane};
use super::canvas::R;
use crate::config::PlayMode;
use crate::library::{ListId, ListKind, TrackId};
use crate::player::Player;

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Snap {
    pub token: u64,
    pub playing: bool,
    pub stopped: bool,
    pub can_play: bool,
    pub pos_sec: u64,
    pub pos: f64,
    pub dur: f64,
    pub volume: f32,
    pub muted: bool,
    pub mode: PlayMode,
    pub current: Option<TrackId>,
    /// 正在听的电台（播放地址）
    pub radio: Option<String>,
    pub lib_rev: u64,
    pub topmost: bool,
    pub show: [bool; 3],
    pub eq_enabled: bool,
    pub eq_preamp: f32,
    pub eq_bands: [f32; 10],
    pub eq_preset: String,
    pub desk_visible: bool,
    pub desk_locked: bool,
    pub taskbar_visible: bool,
    pub lyric_show_cover: bool,
    pub lyric_show_lyric: bool,
}

#[derive(Default)]
pub struct ListUi {
    pub list: Option<ListId>,
    pub ids: Vec<TrackId>,
    pub ids_key: Option<(u64, ListId, String)>,
    pub total_duration: f64,
    pub search: String,
    pub search_focus: bool,
    pub scroll: i32,
    pub(super) locate: Option<super::musiclists::LocateScroll>,
    pub hover: Option<usize>,
    pub hot_tool: Option<usize>,
    pub selected: std::collections::HashSet<TrackId>,
    /// 以曲目而非行号记录 Shift 起点；筛选、排序都会改变行号。
    pub anchor_track: Option<TrackId>,
    /// 定位和播放产生的临时选择在换歌时解除；手动选择独立保留。
    pub follow_playback: bool,
    pub thumb_hot: bool,
    /// 列表面板显示的是「网络电台」（标题条上的页签；配置里打开电台后才有）
    pub radio: bool,
    /// 电台：选中的清单（左边一栏）、当前清单里（按搜索过滤后）显示的电台序号、选中的电台
    pub radio_list: usize,
    pub radio_rows: Vec<usize>,
    pub radio_sel: Option<usize>,
    /// 电台页签的工具栏「粘贴电台清单」在鼠标下
    pub radio_paste_hot: bool,
    /// 底部临时显示的提示（粘贴的结果），到时间后换回计数
    pub note: Option<(String, Instant)>,
    /// 左边一栏的滚动量（电台清单多时）；电台页签左边一栏的宽度（按最长的清单名，画的时候更新）
    pub tab_scroll: i32,
    pub radio_tab_w: i32,
    /// 下次画的时候把选中的清单滚到看得见（粘贴、删除清单后）
    pub reveal_tab: bool,
    /// 只在启动后的第一次加载定位，后续刷新不打断滚动。
    pub restore_row: bool,
    /// 鼠标在搜索框上；光标闪烁从什么时候算起（获得输入、打字时重新算，让光标马上亮）
    pub search_hover: bool,
    pub caret_t0: Option<Instant>,
    /// 上次画的时候光标是亮的
    pub caret_drawn: bool,
    /// 开启「自动隐藏列表分栏」时，鼠标移到面板左侧边缘临时展开分栏
    pub sidebar_peek: bool,
    /// 搜索框「按名称搜索」提示淡入程度（0..=1）与框体悬停亮起程度（0..=1）
    pub search_hint_t: f32,
    pub search_box_t: f32,
}

impl ListUi {
    pub(super) fn anchor_row(&self) -> Option<usize> {
        let id = self.anchor_track?;
        self.ids.iter().position(|&t| t == id)
    }

    pub(super) fn selected_track(&self, tracks: &[TrackId]) -> Option<TrackId> {
        if self.selected.is_empty() || self.follow_playback {
            return None;
        }
        self.anchor_track.filter(|id| self.selected.contains(id) && tracks.contains(id))
            .or_else(|| tracks.iter().copied().find(|id| self.selected.contains(id)))
    }

    pub(super) fn thumb_scroll(&self) -> i32 {
        self.locate.as_ref().map_or(self.scroll, |a| a.thumb_scroll)
    }

    /// 现在显示的行数（歌曲或电台）
    pub fn rows_len(&self) -> usize {
        if self.radio { self.radio_rows.len() } else { self.ids.len() }
    }
}

pub struct UiState {
    pub snap: Snap,
    pub hover: [bool; 4],
    pub strip_hover: [f32; 4],
    pub bar_hover: f32,
    pub bar_hot: super::panels::bar::Hot,
    pub slogan: f32,
    pub cover_track: Option<TrackId>,
    pub cover_radio: Option<String>,
    pub now_rev: u64,
    pub track_started: Instant,
    pub lyric_mode: f32,
    pub info: f32,
    pub lyric_idx: Option<usize>,
    /// 当前句内的演唱进度（0..=1，用于超长单句歌词平滑横滚）
    pub lyric_prog: f32,
    pub list: ListUi,
    pub eq_hot: Option<usize>,
    pub cover_hot: super::panels::cover::Hot,
    pub drag: Drag,
    pub last_frame: Instant,
    /// 歌词图片面板顶部临时显示的提示（下载专辑图片的结果），显示几秒后恢复原来的说明文字
    pub cover_status: Option<(String, Instant)>,
    /// 电台字幕（各处歌词位置显示的识别结果）
    pub caption: super::captions::CaptionView,
    /// 自动渐隐：歌词图片、均衡器、音乐列表现在的不透明度
    pub fade: super::autofade::AutoFade,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Drag {
    None,
    /// 移动：按住的面板、按下时的鼠标位置、各面板按下时的外框与是否一起移动（按 `resize::SNAP_ORDER`）
    Move { lead: Pane, cursor: (i32, i32), rects: [R; 4], moving: [bool; 4], taskbar: Option<R> },
    Seek,
    Lyric(super::lyric_seek::LyricDrag),
    CoverBrightness,
    Volume,
    EqSlider(usize),
    /// 拖动滚动条滑块：按下时的 y 与滚动量
    Scroll(i32, i32),
    /// 调整面板大小：面板、拖动的边（`snap::LEFT` 等）、按下时的鼠标位置与各面板外框
    Resize { pane: Pane, edges: u32, cursor: (i32, i32), rects: [R; 4], taskbar: Option<R> },
}

impl UiState {
    pub fn new(p: &Player) -> UiState {
        let list = p.core.lock().selected_list();
        UiState {
            snap: Snap::default(),
            hover: [false; 4],
            strip_hover: [0.0; 4],
            bar_hover: 0.0,
            bar_hot: super::panels::bar::Hot::None,
            slogan: 0.0,
            cover_track: None,
            cover_radio: None,
            now_rev: u64::MAX,
            track_started: Instant::now(),
            lyric_mode: 0.0,
            info: 1.0,
            lyric_idx: None,
            lyric_prog: 0.0,
            list: ListUi { list: Some(list), reveal_tab: true, restore_row: true, ..Default::default() },
            eq_hot: None,
            cover_hot: super::panels::cover::Hot::None,
            drag: Drag::None,
            last_frame: Instant::now(),
            cover_status: None,
            caption: Default::default(),
            fade: super::autofade::AutoFade::new(Instant::now()),
        }
    }
}

/// 上次保存的播放条位置（实际像素；还在某个显示器上时）
pub fn saved_origin_px(p: &Player) -> Option<(i32, i32)> {
    let r = p.core.lock().settings.window.main?;
    // 播放条左上部能被拖到即可（吸附到屏幕边时外框会在 -1）
    let (x, y) = (r.x as i32, r.y as i32);
    crate::platform::window::point_on_screen(x + 40, y + 20).then_some((x, y))
}

/// 启动位置（逻辑像素）：上次保存的位置（在屏幕内时），否则居中
pub fn initial_origin(p: &Player) -> (i32, i32) {
    match saved_origin_px(p) {
        Some((x, y)) => (super::scale::to_logical(x), super::scale::to_logical(y)),
        None => default_origin(),
    }
}

/// 默认位置：主显示器中央（按默认布局 625×431 居中；逻辑像素）
pub fn default_origin() -> (i32, i32) {
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};
    let (sw, sh) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    ((super::scale::to_logical(sw) - 625) / 2, (super::scale::to_logical(sh) - 431) / 2)
}

pub fn approach(v: &mut f32, target: f32, step: f32) -> bool {
    if (*v - target).abs() < 1e-3 {
        return false;
    }
    *v = if *v < target { (*v + step).min(target) } else { (*v - step).max(target) };
    true
}
impl App {
    fn take_snap(&self) -> Snap {
        let (token, pos, dur) = self.player.engine.position();
        let state = self.player.engine.state();
        let g = self.player.core.lock();
        let current = self.player.current(&g);
        let s = &g.settings;
        Snap {
            token,
            playing: state == crate::audio::PlayState::Playing,
            stopped: state == crate::audio::PlayState::Stopped,
            can_play: g.radio.is_some() || state != crate::audio::PlayState::Stopped || self.player.current_or_first(&g).is_some(),
            pos_sec: pos as u64,
            pos,
            dur: if dur > 0.0 { dur } else { current.and_then(|id| g.lib.track(id)).map_or(0.0, |t| t.duration) },
            volume: s.playback.volume,
            muted: s.playback.muted,
            mode: s.playback.mode,
            current,
            radio: g.radio.as_ref().map(|r| r.station.url.clone()),
            lib_rev: g.lib.rev,
            topmost: s.general.always_on_top,
            show: [s.window.show_cover, s.window.show_eq, s.window.show_list],
            eq_enabled: s.eq.enabled,
            eq_preamp: s.eq.preamp_db,
            eq_bands: s.eq.bands,
            eq_preset: s.eq.preset.clone(),
            desk_visible: s.desk_lyric.visible,
            desk_locked: s.desk_lyric.locked,
            taskbar_visible: s.taskbar_lyric.visible,
            lyric_show_cover: s.lyrics.show_cover,
            lyric_show_lyric: s.lyrics.show_lyric,
        }
    }

    /// 每 30 毫秒：同步播放状态、推进动画，标记需要重绘的窗口
    pub fn tick(&mut self) {
        self.tick_list_name();
        self.poll_menu();
        let now = Instant::now();
        let snap = self.take_snap();
        let old = std::mem::replace(&mut self.ui.snap, snap.clone());
        if old.pos_sec != snap.pos_sec || old.playing != snap.playing || old.volume != snap.volume || old.muted != snap.muted
            || old.mode != snap.mode || old.topmost != snap.topmost || old.show != snap.show || old.dur != snap.dur
            || old.current != snap.current || old.radio != snap.radio
        {
            self.dirty(Pane::Bar);
        }
        if old.current != snap.current && snap.current.is_some() && self.ui.list.follow_playback
            && self.ui.list.anchor_track != snap.current
        {
            // 当前歌曲有独立的播放标记；自动切歌不能把下一首变成删除目标。
            let l = &mut self.ui.list;
            l.anchor_track = None;
            l.selected.clear();
        }
        if old.current != snap.current || old.lib_rev != snap.lib_rev {
            self.dirty(Pane::List);
        }
        if old.lyric_show_cover != snap.lyric_show_cover || old.lyric_show_lyric != snap.lyric_show_lyric {
            self.dirty(Pane::Bar);
            self.dirty(Pane::Cover);
        }
        if old.eq_enabled != snap.eq_enabled || old.eq_preamp != snap.eq_preamp || old.eq_bands != snap.eq_bands || old.eq_preset != snap.eq_preset {
            self.dirty(Pane::Eq);
        }
        // 热键 / 设置窗口修改了桌面歌词、任务栏歌词开关时，同步窗口
        if old.desk_visible != snap.desk_visible || old.desk_locked != snap.desk_locked {
            self.sync_desk_lyric();
        }
        if old.taskbar_visible != snap.taskbar_visible {
            self.sync_taskbar_lyric();
        }
        if old.show != snap.show {
            for (i, p) in [Pane::Cover, Pane::Eq, Pane::List].into_iter().enumerate() {
                if self.win(p).visible != snap.show[i] {
                    self.set_visible(p, snap.show[i]);
                }
            }
        }
        let reveal = self.player.core.lock().reveal.take();
        if let Some(id) = reveal {
            self.select_music_list(id);
        }
        self.tick_locate(now);
        let ui = &mut self.ui;
        let mut bar = approach(&mut ui.bar_hover, if ui.hover[0] { 1.0 } else { 0.0 }, 0.16);
        // 标语每 6 秒上下切换一次（0.5 秒滑动）
        let t = (now - self.started).as_secs_f32() % 12.0;
        let target = if t < 5.5 { 0.0 } else if t < 6.0 { (t - 5.5) * 2.0 } else if t < 11.5 { 1.0 } else { 1.0 - (t - 11.5) * 2.0 };
        if (ui.slogan - target).abs() > 1e-3 {
            ui.slogan = target;
            bar |= snap.current.is_none() && snap.radio.is_none();
        }
        let mut strips = [false; 4];
        for i in 0..4 {
            let on = ui.hover[i] || (i == 1 && matches!(ui.drag, Drag::CoverBrightness));
            strips[i] = approach(&mut ui.strip_hover[i], if on { 1.0 } else { 0.0 }, 0.2);
        }
        // 暂停时进度不动，切歌、补全艺人或更新电台节目也要及时重画播放条。
        let previous_rev = ui.now_rev;
        let mut cover = self.tick_cover(now);
        bar |= previous_rev != self.ui.now_rev;
        // 下载提示显示 4 秒（"正在下载"一直显示到有结果）
        if self.ui.cover_status.as_ref().is_some_and(|(s, t)| !s.starts_with("正在") && now - *t > Duration::from_secs(4)) {
            self.ui.cover_status = None;
            cover = true;
        }
        if bar || strips[0] {
            self.dirty(Pane::Bar);
        }
        if cover || strips[1] {
            self.dirty(Pane::Cover);
        }
        if strips[2] {
            self.dirty(Pane::Eq);
        }
        let hint_target = if self.ui.hover[3] || self.ui.list.search_focus { 1.0 } else { 0.0 };
        let box_target = if self.ui.list.search_hover || self.ui.list.search_focus { 1.0 } else { 0.0 };
        let search_anim = approach(&mut self.ui.list.search_hint_t, hint_target, 0.14)
            | approach(&mut self.ui.list.search_box_t, box_target, 0.20);
        if strips[3] || search_anim {
            self.dirty(Pane::List);
        }
        // 搜索框的光标闪烁：亮 / 灭变了才重画
        if self.ui.list.search_focus && self.caret_on() != self.ui.list.caret_drawn {
            self.dirty(Pane::List);
        }
        self.sync_radio();
        self.sync_captions();
        self.tick_desk();
        self.tick_taskbar();
        self.tick_minibar();
        self.tick_auto_fade(now);
        self.tick_anim();
        self.tick_smtc();
        self.tick_thumbbar();
        self.ui.last_frame = now;
    }

    /// Shell 创建任务栏按钮后再注册；失败时延时重试，隐藏窗口不影响播放控制。
    pub(super) fn tick_thumbbar(&mut self) {
        if self.quitting || !self.thumbbar_ready || self.thumbbar_retry_at.is_some_and(|t| Instant::now() < t) {
            return;
        }
        let snap = &self.ui.snap;
        let result = match self.thumbbar.as_mut() {
            Some(bar) => bar.update(snap.playing, snap.can_play),
            None => super::thumbbar::Thumbbar::new(self.bar_hwnd(), snap.playing, snap.can_play).map(|bar| {
                self.thumbbar = Some(bar);
                log::debug!("任务栏媒体按钮已注册");
            }),
        };
        self.thumbbar_retry_at = if let Err(e) = result {
            log::warn!("任务栏媒体按钮更新失败，稍后重试: {e}");
            Some(Instant::now() + Duration::from_secs(5))
        } else { None };
    }

    /// 系统媒体控制：尊重用户开关，暂时失败只重试，不改写用户设置。
    fn tick_smtc(&mut self) {
        let (on, m) = {
            let hk = &self.player.core.lock().settings.hotkeys;
            (hk.media_keys && !self.quitting, hk.media)
        };
        use crate::platform::mediakeys::{MUTE, VOL_DOWN, VOL_UP};
        let mask = if on { [(m.mute, MUTE), (m.vol_down, VOL_DOWN), (m.vol_up, VOL_UP)].iter().filter(|b| b.0).map(|b| b.1).sum() } else { 0 };
        crate::platform::mediakeys::sync(mask, self.bar_hwnd());
        if !on {
            self.smtc = None;
            self.smtc_retry_at = None;
            return;
        }
        if self.smtc_retry_at.is_some_and(|t| Instant::now() < t) {
            return;
        }
        let result = (|| -> windows::core::Result<()> {
            if self.smtc.is_none() {
                let cmds = self.cmds.clone();
                let on = move |button| {
                    use crate::controller::Command;
                    use crate::platform::smtc::Button;
                    let command = match button {
                        Button::Play => Command::Play,
                        Button::Pause => Command::Pause,
                        Button::Next => Command::Next,
                        Button::Prev => Command::Prev,
                        Button::Stop => Command::Stop,
                        Button::Seek(position) => Command::Seek(position),
                    };
                    let _ = cmds.send(command);
                };
                self.smtc = Some(crate::platform::smtc::Smtc::new(self.bar_hwnd(), on)?);
            }
            let smtc = self.smtc.as_mut().expect("created SMTC");
            let snap = &self.ui.snap;
            smtc.set_buttons(m.play && snap.can_play, m.prev && snap.can_play, m.next && snap.can_play)?;
            let now = self.now.lock().clone();
            use crate::audio::PlayState;
            let state = if snap.stopped { PlayState::Stopped } else if snap.playing { PlayState::Playing } else { PlayState::Paused };
            smtc.update(state, &now, snap.pos, snap.dur, snap.radio.is_some())
        })();
        self.smtc_retry_at = if let Err(e) = result {
            log::warn!("系统媒体控制更新失败，稍后重试: {e}");
            Some(Instant::now() + Duration::from_secs(5))
        } else { None };
    }

    /// 封面/歌词：按设置展示封面和信息后切换歌词；0 秒或关闭「显示图片」时直接显示已加载的歌词。
    pub(super) fn tick_cover(&mut self, now: Instant) -> bool {
        let (intro_secs, show_lyric, show_cover) = {
            let ls = &self.player.core.lock().settings.lyrics;
            (ls.cover_intro_secs.min(60) as u64, ls.show_lyric, ls.show_cover)
        };
        let intro = if show_cover { Duration::from_secs(intro_secs) } else { Duration::ZERO };
        let (rev, has_lyrics, idx, prog) = {
            let n = self.now.lock();
            let has = n.lyrics.as_ref().is_some_and(|l| l.synced && !l.lines.is_empty());
            let idx = if has { n.lyric_index(self.ui.snap.pos) } else { None };
            let prog = match (n.lyrics.as_ref(), idx) {
                (Some(l), Some(i)) => {
                    let f = super::text::Font::px(12.0, false);
                    l.scroll_progress(i, self.ui.snap.pos + n.lyric_offset_ms as f64 / 1000.0, |s| super::text::measure(s, f).0)
                }
                _ => 0.0,
            };
            (n.rev, has, idx, prog)
        };
        let ui = &mut self.ui;
        let mut dirty = false;
        if ui.cover_track != ui.snap.current || ui.cover_radio != ui.snap.radio {
            ui.cover_track = ui.snap.current;
            ui.cover_radio = ui.snap.radio.clone();
            ui.track_started = now;
            ui.info = if show_cover { 1.0 } else { 0.0 };
            ui.lyric_mode = 0.0;
            dirty = true;
        }
        if ui.now_rev != rev {
            ui.now_rev = rev;
            dirty = true;
        }
        let age = now - ui.track_started;
        // 电台字幕出来时马上换成小封面 + 字幕，收起时回到大封面；关掉「显示歌词」时保持大封面模式
        let captions = !ui.caption.paras.is_empty() && !ui.caption.notice;
        let lyric_target = if show_lyric && ((has_lyrics && age >= intro) || captions) { 1.0 } else { 0.0 };
        // 电台没有歌词：电台名 / 当前节目一直显示；关掉「显示图片」且有歌词时不显示封面信息浮层
        let info_target = if !show_cover && lyric_target > 0.0 {
            0.0
        } else if age >= intro && ui.snap.radio.is_none() && (!show_cover || show_lyric) {
            0.0
        } else {
            1.0
        };
        if intro.is_zero() && ui.snap.radio.is_none() {
            dirty |= ui.lyric_mode != lyric_target || ui.info != info_target;
            (ui.lyric_mode, ui.info) = (lyric_target, info_target);
        } else {
            dirty |= approach(&mut ui.lyric_mode, lyric_target, 0.06);
            dirty |= approach(&mut ui.info, info_target, 0.08);
        }
        if ui.lyric_idx != idx {
            ui.lyric_idx = idx;
            ui.lyric_prog = prog;
            dirty = true;
        } else if ui.lyric_mode > 0.01 && idx.is_some() && (ui.lyric_prog - prog).abs() > 0.003 {
            ui.lyric_prog = prog;
            dirty = true;
        }
        dirty
    }

    /// 当前列表（含搜索过滤）的歌曲
    pub fn refresh_list(&mut self) {
        let g = self.player.core.lock();
        let list = self.ui.list.list.filter(|id| g.lib.list(*id).is_some()).unwrap_or_else(|| g.lib.special_id(ListKind::Audition));
        let key = (g.lib.rev, list, self.ui.list.search.clone());
        if self.ui.list.ids_key.as_ref() == Some(&key) {
            return;
        }
        let q = crate::search::Query::new(&self.ui.list.search);
        let ids: Vec<TrackId> = g.lib.list(list).map_or(Vec::new(), |l| {
            l.tracks
                .iter()
                .copied()
                .filter(|id| {
                    q.is_empty()
                        || g.lib.track(*id).is_some_and(|t| q.matches(&crate::search::SearchKey::new(&[&t.display_title(), t.display_artist(), t.display_album()])))
                })
                .collect()
        });
        // 总时长和筛选后的行一起缓存，滚动动画每帧只需读取可见歌曲。
        self.ui.list.total_duration = ids.iter().filter_map(|&id| g.lib.track(id)).map(|t| t.duration).sum();
        drop(g);
        if self.ui.list.locate.is_some() && self.ui.list.ids != ids {
            self.ui.list.locate = None;
        }
        self.ui.list.ids = ids;
        self.ui.list.ids_key = Some(key);
        self.ui.list.list = Some(list);
        if std::mem::take(&mut self.ui.list.restore_row) {
            let selected = {
                let saved = &self.player.core.lock().settings.list;
                saved.selected_track.filter(|_| saved.selected == Some(list))
            };
            self.ui.list.selected.extend(selected.filter(|id| self.ui.list.ids.contains(id)));
            self.center_list_selection();
        }
        self.dirty(Pane::List);
    }

    /// 只在打开列表时定位。保持当前歌单和搜索条件，不发出播放命令。
    pub(super) fn center_list_selection(&mut self) {
        let l = &mut self.ui.list;
        if l.radio || l.restore_row || l.ids.is_empty() {
            return;
        }
        let g = self.player.core.lock();
        let selected = l.selected_track(&l.ids);
        let current = self.player.current(&g);
        let last = g.settings.playback.last.as_ref().filter(|p| Some(p.list_id) == l.list).map(|p| p.track_id);
        drop(g);
        let Some(row) = [selected, current, last].into_iter().flatten()
            .find_map(|id| l.ids.iter().position(|&t| t == id)) else { return };
        if selected.is_none() && l.search.is_empty() {
            l.selected = [l.ids[row]].into_iter().collect();
            l.follow_playback = true;
        }
        if selected.is_some() || l.search.is_empty() {
            l.anchor_track = Some(l.ids[row]);
        }
        l.locate = None;
        l.hover = None;
        l.scroll = super::panels::playlist::Layout::of(self.sizes.list).center_row(row, l.ids.len());
    }
}
