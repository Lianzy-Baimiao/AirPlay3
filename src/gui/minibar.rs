//! 迷你条（原版 minibar，2026-10-14 照原版逐项实测）：两条 304×24 的窄条。
//! 上面的控制条显示已播放时间和「歌名 · 歌手」，没有歌曲时轮换标语。鼠标移上去淡入音量、上一首·暂停·下一首、还原·关闭。
//! 下面的歌词条：所有歌词排成一行向左滚动（当前句亮），两头淡出；鼠标移上去出现 □（换成歌词图片面板）和 ✕（关掉歌词条）。
//! 听电台时没有歌词，歌词条显示电台名和正在播的节目（放不下时循环滚动）。

use windows::Win32::Foundation::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::*;

use super::anim::{self, After, Anim, Dir};
use super::app::App;
use super::canvas::{Canvas, R, Rgba};
use super::desklyric::LineState;
use super::popup::Popup;
use super::text::{self, Font};
use crate::skin::icons;

pub const W: i32 = 304;
pub const H: i32 = 24;
/// 歌词条默认在控制条下方 65 像素（原版位置）
pub const GAP: i32 = 65;
const FONT: Font = Font::px(12.0, false);
const BTN_PREV: R = R::new(123, 6, 16, 12);
const BTN_PLAY: R = R::new(144, 6, 16, 12);
const BTN_NEXT: R = R::new(165, 6, 16, 12);
const BTN_RESTORE: R = R::new(272, 5, 10, 10);
const BTN_CLOSE: R = R::new(284, 5, 10, 10);

pub struct Minibar {
    pub top: Popup,
    pub bottom: Popup,
    pub hover: [bool; 2],
    pub drag: Option<MiniDrag>,
    pub last: LineState,
    ticks: u32,
    /// 正在淡入 / 淡出（打开迷你条、缩到托盘、退出）
    pub fade: Option<Anim>,
    /// 悬停的淡入淡出（0 ~ 1）
    pub hover_t: [f32; 2],
    /// 歌词条显示着（点它的 □ / ✕ 关掉，右键菜单「迷你歌词」再打开）
    pub strip: bool,
    /// 迷你条模式下单独打开的面板（下标与 app.wins 相同，播放条那一格不用）
    pub panes: [bool; 4],
    /// 控制条的曲目信息和无曲目时的标语动画。
    track: Option<TrackStrip>,
    slogan: Option<f32>,
    /// 各行歌词的宽度：(歌词的标识, 宽度)
    widths: (u64, Vec<i32>),
    /// 听电台时歌词条上的文字：(文字, 宽度, 换成这段文字的时刻)
    radio: Option<(String, i32, std::time::Instant)>,
    /// 显示电台字幕时的滚动状态
    cap: Option<CapTicker>,
    /// 进入迷你条模式之前播放条的位置（实际像素；退出时主界面回到这里）
    pub normal: (i32, i32),
}

impl Minibar {
    pub fn new(top: Popup, bottom: Popup, fade: Option<Anim>, normal: (i32, i32)) -> Minibar {
        Minibar {
            top,
            bottom,
            hover: [false; 2],
            drag: None,
            last: LineState::default(),
            ticks: 0,
            fade,
            hover_t: [0.0; 2],
            strip: true,
            panes: [false; 4],
            track: None,
            slogan: None,
            widths: (0, Vec::new()),
            radio: None,
            cap: None,
            normal,
        }
    }
}

/// 悬停淡入的速度（每 30 毫秒；原版约 0.45 秒）
const HOVER_STEP: f32 = 0.07;
/// 歌词条：两句之间的空隙、当前句的左边在第几个像素、两头淡出的范围（都是照原版量的）
const TICK_GAP: i32 = 24;
const TICK_AT: i32 = 150;
const FADE_FROM: i32 = 8;
const FADE_TO: i32 = 42;
/// 曲目信息和电台名放不下时的滚动：每圈开头停几秒、每秒移几个像素、首尾之间空多少
const MARQUEE_PAUSE: f64 = 2.0;
const MARQUEE_SPEED: f64 = 30.0;
const MARQUEE_GAP: i32 = 48;

/// 所有任务栏（主屏 Shell_TrayWnd，其它显示器 Shell_SecondaryTrayWnd）的位置
fn taskbars() -> Vec<R> {
    use windows::core::w;
    let mut v = Vec::new();
    unsafe {
        let mut push = |h: HWND| {
            let mut r = RECT::default();
            if GetWindowRect(h, &mut r).is_ok() {
                v.push(super::scale::rect_logical(R::new(r.left, r.top, r.right - r.left, r.bottom - r.top)));
            }
        };
        if let Ok(h) = FindWindowW(w!("Shell_TrayWnd"), None) {
            push(h);
        }
        let mut after = None;
        while let Ok(h) = FindWindowExW(None, after, w!("Shell_SecondaryTrayWnd"), None) {
            push(h);
            after = Some(h);
        }
    }
    v
}

/// 拖动迷你条（原版：拖控制条时歌词条一起移动；拖歌词条只移动歌词条；都会吸附到屏幕边、任务栏和另一条）
#[derive(Clone, Copy)]
pub struct MiniDrag {
    /// 0 = 控制条，1 = 歌词条
    lead: usize,
    cursor: (i32, i32),
    rects: [R; 2],
    taskbar: Option<R>,
}

/// 一条迷你条的玻璃（原版实测）：平时几乎完全透明（往下渐渐到约 4%），悬停时中间最不透明、往两边变淡，
/// 越往下越不透明；与播放条的玻璃同一种样子，但系数不同
fn strip(c: &mut Canvas, hover: f32) {
    use super::panels::frame;
    c.clear();
    let o = R::new(2, 2, W - 4, H - 4);
    let ba = super::theme::border_alpha() as f32;
    let hl = frame::glass_highlight();
    let veil = frame::glass_veil();
    let h = hover.clamp(0.0, 1.0);
    let fill = |x: i32, y: i32| {
        if y < o.y + 1 || y >= o.bottom() - 1 {
            return hl;
        }
        let t = (y - (o.y + 1)) as f32;
        let idle = t * 10.0 / 17.0;
        let hov = (130.4 + 4.0 * t - 0.882 * (x as f32 + 0.5 - 152.5).abs()).max(idle);
        let a = (ba + (idle + (hov - idle) * h) * veil).clamp(0.0, 255.0);
        let (r, g, b) = super::theme::tint((141.0 + 32.0 * t / 17.0 + (159.0 - 141.0 + 0.81 * t - 32.0 * t / 17.0) * h).round() as u8);
        Rgba(r, g, b, a.round() as u8)
    };
    frame::shape(c, o, 3.0, None, |_| hl, fill);
}

fn marquee_offset(width: i32, seconds: f64) -> f64 {
    let cycle = MARQUEE_PAUSE + (width + MARQUEE_GAP) as f64 / MARQUEE_SPEED;
    (seconds % cycle - MARQUEE_PAUSE).max(0.0) * MARQUEE_SPEED
}

/// 只在换歌、标签或缩放变化时绘制整行。滚动时只合成时间右侧可见的部分。
struct TrackStrip {
    id: crate::library::TrackId,
    title: String,
    artist: String,
    started: std::time::Instant,
    width: i32,
    scrolling: bool,
    image: Canvas,
}

impl TrackStrip {
    fn new(c: &Canvas, id: crate::library::TrackId, title: String, artist: String) -> Self {
        let suffix = if artist.is_empty() { String::new() } else { format!("  ·  {artist}") };
        let measure = |s: &str| (text::measure(s, FONT.scaled(c.scale)).0 / c.scale).ceil() as i32;
        let title_w = measure(&title);
        let width = title_w + measure(&suffix);
        let mut image = c.like(width + MARQUEE_GAP, H);
        image.glow_text(&title, FONT, 3, 5, Rgba::gray(245), HALO, 3);
        image.glow_text(&suffix, FONT, 3 + title_w, 5, Rgba::gray(211), HALO, 3);
        Self { id, title, artist, started: std::time::Instant::now(), width, scrolling: false, image }
    }

    fn paint(&mut self, c: &mut Canvas, left: i32, alpha: u8) {
        let right = W - 10;
        self.scrolling = self.width > right - left;
        let offset = if self.scrolling { marquee_offset(self.width, self.started.elapsed().as_secs_f64()) } else { 0.0 };
        let shift = (offset * c.scale as f64).round() as i32;
        let start = c.tx(left - 3);
        let end = c.tx(right + 3).min(start + self.image.pw);
        let fade = c.tx(10);
        // 每圈开头第一个字完整显示，开始滚动后再逐渐淡出。
        let left_fade = shift.min(self.image.pw - shift).min(fade);
        for x in start..end {
            let sx = (x - start + shift) % self.image.pw;
            let edge = if self.scrolling { (x - start + fade - left_fade).min(end - x).min(fade) } else { fade };
            let opacity = alpha as u32 * edge as u32 / fade as u32;
            for y in c.tx(3)..c.tx(H - 3) {
                let src = self.image.px[(y * self.image.pw + sx) as usize];
                let dst = &mut c.px[(y * c.pw + x) as usize];
                let inv = 255 - src[3] as u32 * opacity / 255;
                for i in 0..4 {
                    dst[i] = ((src[i] as u32 * opacity + dst[i] as u32 * inv + 127) / 255).min(255) as u8;
                }
            }
        }
    }
}

/// 把 src（预乘颜色）盖到 dst 上
fn over(dst: &mut Canvas, src: &Canvas) {
    for (d, s) in dst.px.iter_mut().zip(src.px.iter()) {
        let k = 255 - s[3] as u32;
        for i in 0..4 {
            d[i] = (s[i] as u32 + (d[i] as u32 * k + 127) / 255).min(255) as u8;
        }
    }
}

/// 歌词条的滚动位置：当前句（第 i 句）的左边在 TICK_AT，在第 i 句和第 i+1 句的时间之间匀速移到第 i+1 句的位置；
/// 返回 (当前句, 第 0 句左边离 TICK_AT 多远)。starts[i] = 第 i 句左边离第 0 句左边多远
fn ticker_scroll(times: &[f64], starts: &[i32], t: f64) -> (Option<usize>, f64) {
    let n = times.partition_point(|&s| s <= t);
    let Some(i) = n.checked_sub(1) else { return (None, 0.0) };
    let a = starts[i] as f64;
    let Some((&t1, &b)) = times.get(i + 1).zip(starts.get(i + 1)) else { return (Some(i), a) };
    let k = if t1 > times[i] { ((t - times[i]) / (t1 - times[i])).clamp(0.0, 1.0) } else { 1.0 };
    (Some(i), a + (b as f64 - a) * k)
}

/// 听电台时歌词条上的文字（亮色，与当前句相同）：放得下时居中；放不下时从淡出区的里边开始，
/// 停 MARQUEE_PAUSE 秒后向左匀速滚动，首尾相接循环
fn radio_line(m: &mut Minibar, s: String) -> Vec<(i32, String, bool)> {
    if s.trim().is_empty() {
        m.radio = None;
        return Vec::new();
    }
    if m.radio.as_ref().is_none_or(|r| r.0 != s) {
        let w = text::measure(&s, FONT).0.round() as i32;
        m.radio = Some((s, w, std::time::Instant::now()));
    }
    let Some((s, w, t0)) = m.radio.as_ref() else { return Vec::new() };
    let room = W - 2 * FADE_TO;
    if *w <= room {
        return vec![((W - w) / 2, s.clone(), true)];
    }
    let x0 = FADE_TO - marquee_offset(*w, t0.elapsed().as_secs_f64()).round() as i32;
    [x0, x0 + w + MARQUEE_GAP].into_iter().filter(|&x| x < W && x + w > 0).map(|x| (x, s.clone(), true)).collect()
}

/// 电台字幕在歌词条上：最新一段的末尾贴在右边淡出区的里边，前一段的结尾在它左边（暗一些），
/// 新来的字把整行往左推。推的时候不是一下跳过去，而是先停在原处、再匀速滑过去（lag = 还没滑完的距离）
pub struct CapTicker {
    latest: String,
    prev: String,
    /// 最新一段、前一段末尾的宽度
    lw: f32,
    pw: f32,
    lag: f32,
    /// 为了少画看不见的字，最新一段从第几个字节开始画、前面截掉的宽度
    cut: (usize, f32),
}

/// 每帧滑多少像素（约 120 像素 / 秒，跟得上说话的速度），最多落后多少（再多就直接跳过去）
const CAP_SLIDE: f32 = 4.0;
const CAP_MAX_LAG: f32 = 80.0;
/// 前一段只留最后几个字
const CAP_PREV_CHARS: usize = 40;

fn cap_line(m: &mut Minibar, paras: &[String]) -> Vec<(i32, String, bool)> {
    let room = (W - 2 * FADE_TO) as f32;
    let latest = paras.last().cloned().unwrap_or_default();
    let prev_full = paras.len().checked_sub(2).map(|i| paras[i].as_str());
    let prev: String = prev_full.map_or(String::new(), |p| {
        let n = p.chars().count();
        p.chars().skip(n.saturating_sub(CAP_PREV_CHARS)).collect()
    });
    let width = |s: &str| text::measure(s, FONT).0;
    let gap = TICK_GAP as f32;
    let total = |pw: f32, lw: f32| if pw > 0.0 { pw + gap + lw } else { lw };
    if m.cap.as_ref().is_none_or(|c| c.latest != latest || c.prev != prev) {
        let (lw, pw) = (width(&latest), width(&prev));
        let tot = total(pw, lw);
        let lag = m.cap.as_ref().map_or(0.0, |o| {
            // 旧内容的末尾在新内容里的位置：换了一段（旧的最新一段成了前一段）时是前一段的末尾，否则是这一段原来的末尾
            let old_end = if prev_full == Some(o.latest.as_str()) { pw } else { total(pw, o.lw) };
            // 让旧内容的末尾在屏幕上先不动（末尾的位置 = 左边淡出区 + min(总宽, room) + lag），再慢慢滑过去
            let lag = o.lag + (tot - old_end) - (tot.min(room) - total(o.pw, o.lw).min(room));
            if lag > CAP_MAX_LAG { 0.0 } else { lag.max(0.0) }
        });
        m.cap = Some(CapTicker { latest, prev, lw, pw, lag, cut: (0, 0.0) });
    }
    let Some(c) = m.cap.as_mut() else { return Vec::new() };
    c.lag = (c.lag - CAP_SLIDE).max(0.0);
    let tot = total(c.pw, c.lw);
    // 内容左边的位置：放得下时贴着左边淡出区，放不下时让末尾贴着右边淡出区
    let x0 = FADE_TO as f32 + (room - tot).min(0.0) + c.lag;
    let lx = x0 + if c.pw > 0.0 { c.pw + gap } else { 0.0 };
    let mut out = Vec::new();
    if c.pw > 0.0 {
        let px = x0.round() as i32;
        if px < W && px + c.pw.ceil() as i32 > 0 {
            out.push((px, c.prev.clone(), false));
        }
    }
    // 最新一段左边远远超出歌词条时，前面看不见的字不画（截的位置每次多截一些，免得每帧都换一次文字）
    let hidden = -lx;
    if hidden > c.cut.1 + 2.0 * W as f32 || hidden < c.cut.1 {
        c.cut = (0, 0.0);
        if hidden > W as f32 {
            let mut acc = 0.0;
            for (i, ch) in c.latest.char_indices() {
                let mut b = [0u8; 4];
                let w = text::measure(ch.encode_utf8(&mut b), FONT).0;
                if acc + w > hidden - W as f32 / 2.0 {
                    c.cut = (i, width(&c.latest[..i]));
                    break;
                }
                acc += w;
            }
        }
    }
    let (i, cw) = c.cut;
    out.push(((lx + cw).round() as i32, c.latest[i..].to_string(), true));
    out
}

/// 文字后面的暗色光晕：玻璃几乎透明，放在什么背景上都看得清
const HALO: Rgba = Rgba(16, 16, 16, 190);

impl App {
    /// 主界面 ⇄ 迷你条：主界面先播关闭动画再换成迷你条（淡入）；回来时迷你条直接消失，面板从中心长出来（原版）
    pub fn toggle_minibar(&mut self) {
        if self.quitting || self.after == Some(After::Minibar) {
            return;
        }
        if let Some(mut m) = self.minibar.take() {
            // 记住两条的位置；主界面回到进入迷你条之前的位置（隐藏的主界面跟着控制条走过）
            let px = |p: (i32, i32)| [super::scale::to_px(p.0), super::scale::to_px(p.1)];
            let strips = [px(m.top.pos), px(m.bottom.pos)];
            m.top.close();
            m.bottom.close();
            {
                let mut g = self.player.core.lock();
                g.settings.window.mini_strips = Some(strips);
                g.touch_settings();
            }
            self.move_to(super::scale::to_logical(m.normal.0), super::scale::to_logical(m.normal.1));
            self.keep_layout_on_screen();
            self.save_layout();
            self.show_main(false);
            return;
        }
        if self.away.is_some() || self.after.is_some() {
            return;
        }
        self.close_all(After::Minibar);
    }

    pub fn tick_minibar(&mut self) {
        // 缩到托盘时不画
        if self.minibar.is_none() || self.away.is_some() {
            return;
        }
        let st = self.line_state();
        let playing = self.ui.snap.playing;
        let slogan = self.ui.snap.current.is_none().then_some(self.ui.slogan);
        let m = self.minibar.as_mut().unwrap();
        m.ticks = m.ticks.wrapping_add(1);
        let check_z = m.ticks % 15 == 0;
        // 淡入淡出期间每一帧都画；淡入完了去掉（淡出的留着，等 tick_anim 隐藏）
        let fading = m.fade.is_some_and(|a| a.dir == Dir::In || !a.out_done(true));
        if m.fade.is_some_and(|a| a.dir == Dir::In && a.t() >= anim::BAR_IN) {
            m.fade = None;
        }
        // 悬停淡入淡出、标语切换；播放时时间和歌词条一直在动
        let mut hov = false;
        for i in 0..2 {
            hov |= super::state::approach(&mut m.hover_t[i], if m.hover[i] { 1.0 } else { 0.0 }, HOVER_STEP);
        }
        let slogan_changed = m.slogan != slogan;
        m.slogan = slogan;
        // 暂停时也能看完长歌名，和下方歌词条是否打开无关。
        let top_scroll = m.hover_t[0] < 1.0 && m.track.as_ref().is_some_and(|t| t.scrolling);
        let bottom_scroll = m.strip && (m.radio.as_ref().is_some_and(|r| r.1 > W - 2 * FADE_TO) || m.cap.as_ref().is_some_and(|c| c.lag > 0.0));
        if st != m.last || fading || hov || slogan_changed || playing || top_scroll || bottom_scroll {
            m.last = st;
            self.paint_minibar();
        }
        if check_z {
            self.keep_minibar_on_top();
        }
    }

    /// 迷你条放在任务栏上时，点任务栏（开始菜单、切换窗口）会让任务栏压到迷你条上面，迷你条就点不到了：
    /// 盖着任务栏时每半秒把迷你条重新放到最上层（关了「始终置顶」也一样，离开任务栏后再取消置顶）
    fn keep_minibar_on_top(&mut self) {
        let on_top = self.player.core.lock().settings.general.always_on_top;
        let Some(m) = self.minibar.as_ref() else { return };
        if m.drag.is_some() {
            return;
        }
        let strips = [(m.top.hwnd, m.top.pos), (m.bottom.hwnd, m.bottom.pos)];
        let bars = taskbars();
        for (h, (x, y)) in strips {
            let r = R::new(x, y, W, H);
            let over_bar = bars.iter().any(|b| b.inter(&r).w > 0 && b.inter(&r).h > 0);
            let now_top = unsafe { GetWindowLongW(h, GWL_EXSTYLE) } & WS_EX_TOPMOST.0 as i32 != 0;
            let want = on_top || over_bar;
            if over_bar || want != now_top {
                unsafe {
                    let _ = SetWindowPos(h, Some(if want { HWND_TOPMOST } else { HWND_NOTOPMOST }), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER);
                }
            }
        }
    }

    /// 「恢复默认位置」：迷你条回到播放条的位置（控制条在上，歌词条在下方 65 像素）
    pub fn reset_minibar(&mut self) {
        let (x, y) = self.bar_pos();
        if let Some(m) = self.minibar.as_mut() {
            m.top.move_to(x, y);
            m.bottom.move_to(x, y + GAP);
        }
        self.keep_minibar_on_top();
    }

    pub fn paint_minibar(&mut self) {
        use super::panels::bar::{FONT_SLOGAN, SLOGANS};
        use crate::util::fmt_time;
        let (playing, vol, muted, pos, dur, slogan) = (self.ui.snap.playing, self.ui.snap.volume, self.ui.snap.muted, self.ui.snap.pos, self.ui.snap.dur, self.ui.slogan);
        // 歌词条要画的几句：(左边的 x, 文字, 是不是当前句)
        let lines = self.ticker_lines(pos);
        let Some(m) = self.minibar.as_mut() else { return };
        let alpha = m.fade.map_or(1.0, |a| anim::fade_alpha(&a, a.t().max(0.0)));
        let [h0, h1] = m.hover_t;
        // 歌词和封面更新也会触发重画，但不重置曲目信息的滚动位置。
        if let Some(id) = self.ui.snap.current {
            let n = self.now.lock();
            let (title, artist) = (n.title.trim(), n.artist.trim());
            if n.track != Some(id) || title.is_empty() {
                m.track = None;
            } else if m.track.as_ref().is_none_or(|t| t.id != id || t.title != title || t.artist != artist || t.image.scale != m.top.canvas.scale) {
                let (title, artist) = (title.to_owned(), artist.to_owned());
                drop(n);
                m.track = Some(TrackStrip::new(&m.top.canvas, id, title, artist));
            }
        } else {
            m.track = None;
        }
        // 上面的控制条
        let c = &mut m.top.canvas;
        strip(c, h0);
        // 左侧给小时位留空。悬停时曲目信息淡出，音量和按钮淡入。
        let elapsed = fmt_time(pos);
        let text_x = 56.max(10 + elapsed.len() as i32 * 7 + 11);
        if dur > 0.0 && h0 < 1.0 {
            c.num6x8(&elapsed, 10, 8, Rgba(207, 207, 207, 128).alpha(((1.0 - h0) * 255.0) as u8));
        }
        let text_a = (255.0 * (1.0 - h0).powi(2)) as u8;
        if text_a > 0 {
            if let Some(track) = &mut m.track {
                track.paint(c, text_x, text_a);
            } else if self.ui.snap.current.is_none() {
                let halo = |a: u8| Rgba(16, 16, 16, (a as f32 * 0.8) as u8);
                c.push_clip(R::new(text_x - 3, 3, W - 10 - text_x + 6, H - 6));
                let k = slogan.clamp(0.0, 1.0);
                let off = (k * 18.0).round() as i32;
                let (a0, a1) = (((1.0 - k) * text_a as f32) as u8, (k * text_a as f32) as u8);
                c.glow_text(SLOGANS[0], FONT_SLOGAN, text_x, 5 - off, Rgba::gray(235).alpha(a0), halo(a0), 3);
                c.glow_text(SLOGANS[1], FONT_SLOGAN, text_x, 23 - off, Rgba::gray(235).alpha(a1), halo(a1), 3);
                c.pop_clip();
            }
        }
        if h0 > 0.0 {
            let a = (h0 * 255.0) as u8;
            let pill = R::new(9, 7, 7, 11);
            let v = if muted { 0.0 } else { vol };
            c.round_rect(pill, 3.0, Some(Rgba(0x9F, 0x9F, 0x9F, 107).alpha(a)), None);
            let fh = (pill.h as f32 * v) as i32;
            c.push_clip(R::new(pill.x, pill.bottom() - fh, pill.w, fh));
            c.round_rect(pill, 3.0, Some(Rgba(0xE3, 0xE3, 0xE3, 208).alpha(a)), None);
            c.pop_clip();
            c.icon(icons::PREV, BTN_PREV.x, BTN_PREV.y - 2, Rgba::gray(230).alpha(a));
            c.icon(if playing { icons::PAUSE } else { icons::PLAY }, BTN_PLAY.x, BTN_PLAY.y - 2, Rgba::gray(230).alpha(a));
            c.icon(icons::NEXT, BTN_NEXT.x, BTN_NEXT.y - 2, Rgba::gray(230).alpha(a));
            c.icon(icons::S_RESTORE, BTN_RESTORE.x, BTN_RESTORE.y, Rgba::gray(220).alpha(a));
            c.icon(icons::S_CLOSE, BTN_CLOSE.x, BTN_CLOSE.y, Rgba::gray(220).alpha(a));
        }
        anim::fade(c, alpha);
        #[cfg(debug_assertions)]
        {
            c.dump("minitop");
            if m.fade.is_some() {
                c.dump_seq("MiniTop", self.started.elapsed().as_millis());
            }
        }
        m.top.present();
        // 下面的歌词条：所有歌词排成一行向左滚动，当前句亮，两头淡出；歌曲没有带时间轴的歌词时是空的（与原版相同），
        // 听电台时是电台名和节目
        let c = &mut m.bottom.canvas;
        strip(c, h1);
        if !lines.is_empty() {
            let mut t = c.like(W, H);
            t.push_clip(R::new(3, 3, W - 6, H - 6));
            for (x, s, cur) in &lines {
                t.glow_text(s, FONT, *x, 3, Rgba::gray(if *cur { 253 } else { 190 }), HALO, 2);
            }
            t.pop_clip();
            // 两头淡出（按每个实际像素所在的逻辑像素算）
            let fade = |x: i32| ((x.min(W - 1 - x) - FADE_FROM) as f32 / (FADE_TO - FADE_FROM) as f32).clamp(0.0, 1.0);
            let k: Vec<f32> = (0..t.pw).map(|x| fade(t.lp(x))).collect();
            for y in 0..t.ph {
                for x in 0..t.pw {
                    let f = k[x as usize];
                    if f < 1.0 {
                        let p = &mut t.px[(y * t.pw + x) as usize];
                        for v in p.iter_mut() {
                            *v = (*v as f32 * f) as u8;
                        }
                    }
                }
            }
            over(c, &t);
        }
        if h1 > 0.0 {
            let a = (h1 * 255.0) as u8;
            c.icon(icons::S_RESTORE, BTN_RESTORE.x, BTN_RESTORE.y, Rgba::gray(220).alpha(a));
            c.icon(icons::S_CLOSE, BTN_CLOSE.x, BTN_CLOSE.y, Rgba::gray(220).alpha(a));
        }
        anim::fade(c, alpha);
        #[cfg(debug_assertions)]
        c.dump("minibottom");
        m.bottom.present();
    }

    /// 歌词条上看得见的几句：(左边的 x, 文字, 是不是当前句)
    fn ticker_lines(&mut self, pos: f64) -> Vec<(i32, String, bool)> {
        let n = self.now.lock();
        let Some(m) = self.minibar.as_mut() else { return Vec::new() };
        let cv = &self.ui.caption;
        if cv.paras.is_empty() || cv.notice || !m.strip {
            m.cap = None;
        }
        if self.ui.snap.radio.is_none() {
            m.radio = None;
        } else if m.strip {
            // 电台字幕：最新的字贴在右边；出错的提示和电台名一样显示
            if !cv.paras.is_empty() {
                return if cv.notice { radio_line(m, cv.paras[0].clone()) } else { cap_line(m, &cv.paras) };
            }
            // 电台没有歌词：显示「电台名 - 节目」（连接中、出错时是状态），与桌面歌词相同
            return radio_line(m, super::desklyric::title_of(&n.title, &n.artist));
        }
        let Some(l) = n.lyrics.as_ref().filter(|l| l.synced && !l.lines.is_empty() && m.strip) else { return Vec::new() };
        let t = pos + n.lyric_offset_ms as f64 / 1000.0 + l.offset_ms as f64 / 1000.0;
        // 各句的宽度只在换了歌词时量一次
        let key = n.rev;
        if m.widths.0 != key || m.widths.1.len() != l.lines.len() {
            m.widths = (key, l.lines.iter().map(|x| text::measure(&x.text, FONT).0.round() as i32).collect());
        }
        let mut starts = Vec::with_capacity(l.lines.len());
        let mut acc = 0;
        for w in &m.widths.1 {
            starts.push(acc);
            acc += w + TICK_GAP;
        }
        let times: Vec<f64> = l.lines.iter().map(|x| x.time).collect();
        let (cur, scroll) = ticker_scroll(&times, &starts, t);
        let base = TICK_AT as f64 - scroll;
        let mut out = Vec::new();
        for (i, x) in l.lines.iter().enumerate() {
            let left = (base + starts[i] as f64).round() as i32;
            if left > W || left + m.widths.1[i] < 0 || x.text.trim().is_empty() {
                continue;
            }
            out.push((left, x.text.clone(), cur == Some(i)));
        }
        out
    }

    /// 拖完迷你条：记住两条的位置（下次进入迷你条模式时放回这里）；拖动时显示缩放变了的话现在换
    pub(super) fn end_minibar_drag(&mut self) {
        self.save_layout();
        self.apply_pending_zoom();
    }

    /// 上次的迷你条位置（逻辑像素：控制条, 歌词条）。控制条不在任何显示器上时 None（回到默认位置），
    /// 只有歌词条不在时把它放回控制条下方
    pub(super) fn saved_minibar_pos(&self) -> Option<((i32, i32), (i32, i32))> {
        let [t, b] = self.player.core.lock().settings.window.mini_strips?;
        let l = |p: [i32; 2]| (super::scale::to_logical(p[0]), super::scale::to_logical(p[1]));
        let (t, b) = (l(t), l(b));
        if !super::app::on_screen(R::new(t.0, t.1, W, H)) {
            return None;
        }
        let b = if super::app::on_screen(R::new(b.0, b.1, W, H)) { b } else { (t.0, t.1 + GAP) };
        Some((t, b))
    }

    /// 按鼠标位置移动迷你条（吸附算法与主界面面板相同，见 snap.rs）
    fn minibar_drag(&mut self, d: MiniDrag) {
        self.minibar_drag_at(d, super::resize::cursor());
    }

    fn minibar_drag_at(&mut self, d: MiniDrag, (cx, cy): (i32, i32)) {
        let s = d.rects[d.lead];
        let p = R::new(s.x + cx - d.cursor.0, s.y + cy - d.cursor.1, s.w, s.h);
        let moving = if d.lead == 0 { [true, true] } else { [false, true] };
        let env = super::snap::Env { taskbar: d.taskbar, work_area: &super::resize::work_area };
        let q = super::snap::group_move(&d.rects, &[true, true], &moving, d.lead, p, d.lead == 0, &env);
        // 可以盖住任务栏，但不能拖出屏幕（限制在光标所在显示器的整个屏幕范围里）
        let group: Vec<R> = (0..2).filter(|&i| moving[i]).map(|i| d.rects[i]).collect();
        let (dx, dy) = super::snap::keep_inside(&group, (q.x - s.x, q.y - s.y), super::popup::monitor_at((cx, cy)));
        if let Some(m) = self.minibar.as_mut() {
            if moving[0] {
                m.top.move_to(d.rects[0].x + dx, d.rects[0].y + dy);
            }
            m.bottom.move_to(d.rects[1].x + dx, d.rects[1].y + dy);
        }
        // 拖控制条时，隐藏的主界面跟着移动（还原时回到迷你条的位置）
        if moving[0] {
            self.move_to(d.rects[0].x + dx, d.rects[0].y + dy);
        }
    }

    /// 仅调试构建：模拟拖动迷你条（0 = 控制条，1 = 歌词条），返回两条的位置
    #[cfg(debug_assertions)]
    pub fn test_minibar_drag(&mut self, lead: usize, dx: i32, dy: i32) -> Option<[(i32, i32); 2]> {
        if self.minibar.is_none() {
            self.toggle_minibar();
        }
        let m = self.minibar.as_ref()?;
        let rect = |p: &Popup| R::new(p.pos.0, p.pos.1, W, H);
        // 鼠标从被拖的那一条的中间开始（与真的拖动一样在它所在的显示器上）
        let s = if lead == 0 { m.top.pos } else { m.bottom.pos };
        let c0 = (s.0 + W / 2, s.1 + H / 2);
        let d = MiniDrag { lead, cursor: c0, rects: [rect(&m.top), rect(&m.bottom)], taskbar: super::resize::taskbar_rect() };
        self.minibar_drag_at(d, (c0.0 + dx, c0.1 + dy));
        self.end_minibar_drag();
        let m = self.minibar.as_ref()?;
        Some([m.top.pos, m.bottom.pos])
    }

    pub fn minibar_msg(&mut self, hwnd: HWND, msg: u32, _wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        let m = self.minibar.as_mut()?;
        let which = if m.top.hwnd == hwnd { 0 } else if m.bottom.hwnd == hwnd { 1 } else { return None };
        let (x, y) = (super::scale::lx(lp), super::scale::ly(lp));
        match msg {
            WM_MOUSEMOVE => {
                if let Some(d) = m.drag {
                    self.minibar_drag(d);
                } else if !m.hover[which] {
                    m.hover[which] = true;
                    self.track_leave(hwnd);
                    self.paint_minibar();
                }
            }
            0x02A3 => {
                m.hover[which] = false;
                self.paint_minibar();
            }
            // 连着点按钮时第二下是双击消息，照样算点按钮；双击空白处回到主界面
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                if which == 0 && BTN_PREV.contains(x, y) {
                    self.player.prev();
                } else if which == 0 && BTN_PLAY.contains(x, y) {
                    self.player.toggle_pause();
                } else if which == 0 && BTN_NEXT.contains(x, y) {
                    self.player.next();
                } else if which == 0 && BTN_RESTORE.shrink(-2).contains(x, y) {
                    self.toggle_minibar();
                } else if which == 0 && BTN_CLOSE.shrink(-2).contains(x, y) {
                    self.request_close();
                } else if which == 1 && BTN_RESTORE.shrink(-2).contains(x, y) {
                    // 歌词条的 □：换成歌词图片面板（原版）
                    self.mini_strip(Some(false));
                    if self.minibar.as_ref().is_some_and(|m| !m.panes[1]) {
                        self.mini_pane(1);
                    }
                    return Some(LRESULT(0));
                } else if which == 1 && BTN_CLOSE.shrink(-2).contains(x, y) {
                    // 歌词条的 ✕：关掉歌词条（右键菜单「迷你歌词」再打开）
                    self.mini_strip(Some(false));
                    return Some(LRESULT(0));
                } else if msg == WM_LBUTTONDBLCLK {
                    self.toggle_minibar();
                    return Some(LRESULT(0));
                } else {
                    let rect = |p: &Popup| R::new(p.pos.0, p.pos.1, W, H);
                    m.drag = Some(MiniDrag { lead: which, cursor: super::resize::cursor(), rects: [rect(&m.top), rect(&m.bottom)], taskbar: super::resize::taskbar_rect() });
                    unsafe { SetCapture(hwnd) };
                }
                self.paint_minibar();
            }
            WM_LBUTTONUP => {
                let dragged = m.drag.take().is_some();
                unsafe {
                    let _ = ReleaseCapture();
                }
                if dragged {
                    self.end_minibar_drag();
                }
            }
            // Alt+F4 等：与主界面一样（完全退出，或开了「点关闭按钮缩到托盘」时缩到托盘）
            WM_CLOSE => self.request_close(),
            WM_RBUTTONUP => self.act(super::menu::Act::MainMenu),
            WM_MOUSEWHEEL => {
                let d = ((_wp.0 >> 16) & 0xFFFF) as i16 as i32;
                self.player.volume_step(if d > 0 { 0.05 } else { -0.05 });
            }
            _ => return None,
        }
        Some(LRESULT(0))
    }
}
