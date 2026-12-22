//! 播放条（原版 304×68 分层窗口，可见区域 300×64，四周 2 像素透明边）。
//! 平时显示封面、歌名、艺人和进度；没有曲目时显示 AIRPLAY 和标语。鼠标悬停时淡入控制按钮。

use super::frame;
use crate::gui::canvas::{Canvas, R, Rgba};
use crate::gui::text::{self, Font, Hint};
use crate::gui::theme;
use crate::skin::icons;
use crate::util::fmt_time;

/// 默认宽度；原版可左右拖动调整宽度（WM_GETMINMAXINFO：284 ~ 804），高度固定
pub const W: i32 = 304;
pub const H: i32 = 68;
pub const MIN_W: i32 = 284;
pub const MAX_W: i32 = 804;
pub const COVER: R = R::new(15, 6, 56, 56);
pub const VOLUME: R = R::new(9, 9, 7, 50);

/// 随宽度变化的位置（与原版相同：音量、封面、标题靠左；大按钮居中；窗口按钮、开关、模式、总时长靠右；进度条拉伸）
pub struct Layout {
    pub frame: R,
    pub track: R,
    pub big: [R; 3],
    pub win_btns: [R; 4],
    pub toggles: [R; 3],
    pub mode: R,
    /// 右侧时间的 x
    pub time_x: i32,
    /// 左侧已播放时间的右边缘
    pub elapsed_right: i32,
}

impl Layout {
    pub fn of(w: i32, pos: f64, dur: f64) -> Layout {
        let d = w - W;
        let c = d / 2;
        let rx = |x: i32, y: i32, s: i32| R::new(x + d, y, s, s);
        // 给小时位留出空间；按两侧较长的时间布局，悬停切换时进度条不跳动。
        let time_w = time_width(&fmt_time(pos)).max(time_width(&fmt_time(dur)));
        let time_x = (232 + d).min(275 + d - time_w);
        let elapsed_right = 73.max(VOLUME.right() + 6 + time_w);
        let track_x = elapsed_right + 6;
        Layout {
            frame: R::new(2, 2, w - 4, 64),
            track: R::new(track_x, 53, (time_x - 9 - track_x).max(8), 4),
            big: [R::new(101 + c, 13, 32, 32), R::new(136 + c, 13, 32, 32), R::new(171 + c, 13, 32, 32)],
            win_btns: [rx(238, 4, 15), rx(252, 4, 15), rx(267, 4, 15), rx(282, 4, 15)],
            toggles: [rx(234, 25, 16), rx(255, 25, 16), rx(275, 25, 16)],
            mode: rx(281, 46, 16),
            time_x,
            elapsed_right,
        }
    }
}

pub const FONT: Font = Font::px(12.0, false);
pub const FONT_SLOGAN: Font = Font::px(12.0, false);
/// 时间用常规字重的平滑字体，按实际缩放重绘，避免像素块放大后显得粗重。
const FONT_TIME: Font = Font::px(11.0, false);

fn time_width(s: &str) -> i32 {
    text::measure(s, FONT_TIME).0.ceil() as i32
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hot {
    None,
    Cover,
    Volume,
    Prev,
    PlayPause,
    Next,
    Min,
    Minibar,
    Pin,
    Close,
    Lyric,
    List,
    Eq,
    Mode,
    Track,
}

pub struct BarModel<'a> {
    pub cover: Option<(&'a [u8], u32, u32)>,
    pub title: &'a str,
    pub artist: &'a str,
    pub playing: bool,
    pub pos: f64,
    pub dur: f64,
    pub volume: f32,
    pub muted: bool,
    pub mode: crate::config::PlayMode,
    pub topmost: bool,
    pub show_lyric: bool,
    pub show_list: bool,
    pub show_eq: bool,
    /// 悬停淡入程度 0..1
    pub hover: f32,
    pub hot: Hot,
    /// 标语切换：0 = 第一句，1 = 第二句，中间值为上下滑动过渡
    pub slogan: f32,
}

pub const SLOGANS: [&str; 2] = ["乐声飞扬 聆听彼此", "link between souls"];

pub fn hit(w: i32, pos: f64, dur: f64, x: i32, y: i32, hovering: bool) -> Hot {
    if !hovering {
        return if COVER.contains(x, y) { Hot::Cover } else { Hot::None };
    }
    let l = Layout::of(w, pos, dur);
    let t = l.track;
    let checks = [
        (VOLUME.shrink(-3), Hot::Volume),
        (l.big[0], Hot::Prev),
        (l.big[1], Hot::PlayPause),
        (l.big[2], Hot::Next),
        (l.win_btns[0], Hot::Min),
        (l.win_btns[1], Hot::Minibar),
        (l.win_btns[2], Hot::Pin),
        (l.win_btns[3], Hot::Close),
        (l.toggles[0], Hot::Lyric),
        (l.toggles[1], Hot::List),
        (l.toggles[2], Hot::Eq),
        (l.mode, Hot::Mode),
        (R::new(t.x - 4, t.y - 5, t.w + 8, t.h + 10), Hot::Track),
    ];
    checks.iter().find(|(r, _)| r.contains(x, y)).map_or(Hot::None, |c| c.1)
}

/// 背景：整条都是半透明的玻璃（与原版实测的效果相同）。空闲时几乎完全透明（不透明度自上而下 0 → 32），
/// 悬停时变成中间更不透明的浅灰玻璃；「边框透明」在此基础上加一层不透明度。四周是亮线
fn background(c: &mut Canvas, frame: R, hover: f32) {
    glass(c, frame, 4.0, hover);
}

/// 播放条式的玻璃（播放条、迷你条共用）
pub fn glass(c: &mut Canvas, frame: R, radius: f32, hover: f32) {
    let ba = theme::border_alpha() as f32;
    let hl = frame::glass_highlight();
    let veil = frame::glass_veil();
    let hover = hover.clamp(0.0, 1.0);
    let (top, bottom) = (frame.y + 1, frame.bottom() - 1);
    let cx = frame.x as f32 + frame.w as f32 / 2.0;
    let fill = |x: i32, y: i32| {
        if y < top || y >= bottom {
            return hl;
        }
        let t = (y - top) as f32;
        let idle = t * 32.0 / 61.0;
        let hov = (24.0 + 1.53 * t - 0.867 * (x as f32 + 0.5 - cx).abs()).max(idle);
        let a = (ba + (idle + (hov - idle) * hover) * veil).clamp(0.0, 255.0);
        let (r, g, b) = theme::tint((141.0 + 32.0 * t / 61.0).round() as u8);
        Rgba(r, g, b, a.round() as u8)
    };
    frame::shape(c, frame, radius, None, |_| hl, fill);
}

fn knob(c: &mut Canvas, cx: i32, cy: i32, bright: f32) {
    // 原版：直径约 6 像素的亮点（≈200）+ 约 6 像素的柔和光晕，按实际像素抗锯齿
    let (fx, fy) = (cx as f32, cy as f32);
    let sc = c.scale;
    c.shade(R::new(cx - 7, cy - 7, 15, 15), false, |x, y| {
        let d = ((x - fx).powi(2) + (y - fy).powi(2)).sqrt();
        let core = ((3.4 - d) * sc).clamp(0.0, 1.0);
        let halo = (1.0 - d / 7.5).clamp(0.0, 1.0) * 0.33;
        (Rgba::gray(205), (core.max(halo)) * bright)
    });
}

pub fn paint(c: &mut Canvas, m: &BarModel) {
    c.clear();
    let lay = Layout::of(c.w, m.pos, m.dur);
    background(c, lay.frame, m.hover);
    let idle = 1.0 - m.hover;
    // 封面（半透明：空闲时约 56%，悬停时更淡，被控制按钮盖住）
    let cover_alpha = 0.56 * idle + 0.18 * m.hover;
    match m.cover {
        Some((px, w, h)) => c.image(px, w, h, COVER, cover_alpha),
        None => {
            // 没有封面：很淡的灰色方块和一个圆环（与原版相同的位置和不透明度）
            let a = (32.0 * (idle + 0.5 * m.hover)) as u8;
            c.fill(COVER, Rgba(0x50, 0x50, 0x50, a));
            let (cx, cy) = (COVER.x as f32 + COVER.w as f32 / 2.0, COVER.y as f32 + COVER.h as f32 / 2.0);
            c.shade(COVER, false, |x, y| {
                let d = ((x - cx).powi(2) + (y - cy).powi(2)).sqrt();
                let ring = (2.8 - (d - 13.0).abs()).clamp(0.0, 1.0);
                (Rgba(0x9A, 0x9A, 0x9A, a), ring * 0.45)
            });
        }
    }
    // 控制按钮与曲目信息共用这块区域，悬停时让文字完全淡出。
    let halo = |a: u8| Rgba(16, 16, 16, (a as f32 * 0.8) as u8);
    let text_a = (255.0 * idle * idle) as u8;
    if text_a > 0 {
        let x = COVER.right() + 11;
        let room = lay.frame.right() - 15 - x;
        let title = m.title.trim();
        let label = text::ellipsize(if title.is_empty() { "AIRPLAY" } else { title }, FONT, room);
        c.push_clip(R::new(x - 3, 6, room + 6, 20));
        c.glow_text(&label, FONT, x, 11, Rgba::gray(245).alpha(text_a), halo(text_a), 3);
        c.pop_clip();
        c.push_clip(R::new(x - 3, 25, room + 6, 19));
        if title.is_empty() {
            let k = m.slogan.clamp(0.0, 1.0);
            let off = (k * 16.0).round() as i32;
            let (a0, a1) = (((1.0 - k) * text_a as f32) as u8, (k * text_a as f32) as u8);
            c.glow_text(SLOGANS[0], FONT_SLOGAN, x, 27 - off, Rgba::gray(235).alpha(a0), halo(a0), 3);
            c.glow_text(SLOGANS[1], FONT_SLOGAN, x, 43 - off, Rgba::gray(235).alpha(a1), halo(a1), 3);
        } else {
            let artist = text::ellipsize(m.artist.trim(), FONT, room);
            c.glow_text(&artist, FONT, x, 27, Rgba::gray(211).alpha(text_a), halo(text_a), 3);
        }
        c.pop_clip();
    }
    // 进度（空闲时是一条淡淡的浅色线）
    let frac = if m.dur > 0.0 { (m.pos / m.dur).clamp(0.0, 1.0) } else { 0.0 };
    let track = lay.track;
    c.fill(track, Rgba::gray(0xAE).alpha(60).mix(Rgba::gray(192), m.hover));
    let kx = track.x + 4 + ((track.w - 8) as f64 * frac) as i32;
    // 没有在播放的歌曲时（与原版相同）空闲状态不显示进度点和时间
    let loaded = m.dur > 0.0;
    if loaded || m.hover > 0.0 {
        knob(c, kx, track.y + 2, if loaded { 1.0 } else { m.hover });
    }
    // 时间：空闲时在进度条右侧显示已播放时间；悬停时左侧已播放、右侧总时长（加轻暗晕，白底壁纸上也清楚）
    let idle_time = Rgba::gray(215);
    let tc = idle_time.mix(Rgba::gray(242), m.hover);
    if m.hover < 1.0 && loaded {
        let a = (idle * 255.0) as u8;
        c.glow_text(&fmt_time(m.pos), FONT_TIME, lay.time_x, 48, idle_time.alpha(a), halo(a), 2);
    }
    if m.hover > 0.0 {
        let a = (m.hover * 255.0) as u8;
        let el = fmt_time(m.pos);
        let w = time_width(&el);
        c.glow_text(&el, FONT_TIME, lay.elapsed_right - w, 48, tc.alpha(a), halo(a), 2);
        c.glow_text(&fmt_time(m.dur), FONT_TIME, lay.time_x, 48, tc.alpha(a), halo(a), 2);
        controls(c, m, &lay, a);
    }
}

fn controls(c: &mut Canvas, m: &BarModel, l: &Layout, a: u8) {
    let (big, win_btns, toggles) = (&l.big, &l.win_btns, &l.toggles);
    let hot = |h: Hot| if m.hot == h { Rgba::gray(255).alpha(a) } else { Rgba::gray(222).alpha(a) };
    // 音量条（浅色玻璃：空的部分约 42% 不透明，音量部分约 82%）
    c.round_rect(VOLUME, 3.0, Some(Rgba(0x9F, 0x9F, 0x9F, 107).alpha(a)), None);
    let v = if m.muted { 0.0 } else { m.volume.clamp(0.0, 1.0) };
    let fh = (VOLUME.h as f32 * v) as i32;
    c.push_clip(R::new(VOLUME.x, VOLUME.bottom() - fh, VOLUME.w, fh));
    c.round_rect(VOLUME, 3.0, Some(Rgba(0xE3, 0xE3, 0xE3, 208).alpha(a)), None);
    c.pop_clip();
    c.text(&format!("{}", (v * 100.0).round() as i32), FONT_TIME, 20, 27, Rgba::gray(232).alpha(a), Hint::Gray);
    // 大号控制按钮
    c.icon(icons::BIG_PREV, big[0].x, big[0].y, hot(Hot::Prev));
    c.icon(if m.playing { icons::BIG_PAUSE } else { icons::BIG_PLAY }, big[1].x, big[1].y, hot(Hot::PlayPause));
    c.icon(icons::BIG_NEXT, big[2].x, big[2].y, hot(Hot::Next));
    // 窗口按钮
    let pin = if m.topmost { icons::W_PINNED } else { icons::W_PIN };
    for (i, (cell, h)) in [(icons::W_MIN, Hot::Min), (icons::W_MINIBAR, Hot::Minibar), (pin, Hot::Pin), (icons::W_CLOSE, Hot::Close)].iter().enumerate() {
        c.icon(*cell, win_btns[i].x, win_btns[i].y, hot(*h));
    }
    // 歌词图片 / 音乐列表 / 均衡器 开关
    let on = |b: bool, h: Hot| if b { hot(h) } else { Rgba::gray(110).alpha(a) };
    c.icon(icons::LYRIC_PIC, toggles[0].x, toggles[0].y, on(m.show_lyric, Hot::Lyric));
    c.icon(icons::LIST, toggles[1].x, toggles[1].y, on(m.show_list, Hot::List));
    c.icon(icons::EQ, toggles[2].x, toggles[2].y, on(m.show_eq, Hot::Eq));
    use crate::config::PlayMode::*;
    let mode = match m.mode {
        Sequential => icons::MODE_SEQ,
        Shuffle => icons::MODE_SHUFFLE,
        RepeatAll => icons::MODE_REPEAT,
        RepeatOne => icons::MODE_ONE,
    };
    c.icon(mode, l.mode.x, l.mode.y, hot(Hot::Mode));
    let tip = match m.hot {
        Hot::Prev => Some("上一首"),
        Hot::PlayPause => Some(if m.playing { "暂停" } else { "播放" }),
        Hot::Next => Some("下一首"),
        Hot::Min => Some("最小化"),
        Hot::Minibar => Some("迷你模式"),
        Hot::Pin => Some(if m.topmost { "取消置顶" } else { "始终置顶" }),
        Hot::Close => Some("关闭"),
        Hot::Lyric => Some("歌词图片"),
        Hot::List => Some("音乐列表"),
        Hot::Eq => Some("均衡器"),
        Hot::Mode => Some(m.mode.label()),
        _ => None,
    };
    if let Some(tip) = tip {
        let tip_halo = Rgba(16, 16, 16, (a as u16 * 190 / 255) as u8);
        c.glow_text(tip, FONT, COVER.right() + 8, 4, Rgba::gray(225).alpha(a), tip_halo, 2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hour_times_fit_and_track_hit_follows_layout() {
        for width in [MIN_W, W, MAX_W] {
            for (pos, dur) in [(83.0, 269.0), (3599.0, 3600.0), (3909.0, 7200.0), (36000.0, 86399.0), (360000.0, 720000.0)] {
                let l = Layout::of(width, pos, dur);
                let elapsed_w = time_width(&fmt_time(pos));
                let total_w = time_width(&fmt_time(dur));
                assert!(l.elapsed_right - elapsed_w >= VOLUME.right() + 6);
                assert!(l.elapsed_right + 6 <= l.track.x);
                assert!(l.track.w > 8);
                assert!(l.track.right() + 9 <= l.time_x);
                assert!(l.time_x + elapsed_w.max(total_w) + 6 <= l.mode.x);
                assert_eq!(hit(width, pos, dur, l.track.x, l.track.y, true), Hot::Track);
                assert_eq!(hit(width, pos, dur, l.track.right(), l.track.y, true), Hot::Track);
                assert_eq!(hit(width, pos, dur, l.time_x, l.track.y, true), Hot::None);
                assert_eq!(hit(width, pos, dur, l.mode.x + 2, l.mode.y + 2, true), Hot::Mode);
            }
        }
    }
}
