//! 歌词图片面板（原版 304×227）：说明文字、大封面 + 歌曲信息浮层，播放一会儿后切换为小封面 + 滚动歌词。

use super::frame;
use crate::gui::theme;
use crate::gui::canvas::{Canvas, R, Rgba};
use crate::gui::text::{Font, Hint};
use crate::skin::sdf::{S, Shape};
use crate::skin::{Art, icons, skin};

pub const W: i32 = 304;
pub const H: i32 = 225;
const FONT: Font = Font::px(12.0, false);
const FONT_OFFSET: Font = Font::px(11.0, false);
/// 外框尺寸范围：原版主体 280×204 ～ 800×800，加上标题条与边（宽 +4、高 +21）
pub const MIN: (i32, i32) = (284, 225);
pub const MAX: (i32, i32) = (804, 821);

/// 鼠标移入歌词面板后顶部浮出的工具条区域（y = 20..=42）
pub const TOOLBAR_Y: i32 = 20;
pub const TOOLBAR_H: i32 = 23;
const SLIDER_L: i32 = 25;
const SLIDER_R: i32 = 65;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Hot {
    #[default]
    None,
    Moon,
    Slider,
    Sun,
    OffsetBack,
    OffsetReset,
    OffsetForward,
    Download,
}

#[derive(Clone, Copy, Debug)]
pub struct Toolbar {
    pub bar: R,
    pub moon: R,
    pub slider: R,
    pub sun: R,
    pub back: R,
    pub reset: R,
    pub forward: R,
    pub download: R,
}

impl Toolbar {
    pub fn of(w: i32) -> Self {
        let download = R::new(w - 74, 23, 68, 16);
        let mid_x = (100 + (w - W) / 2).clamp(92, (download.x - 108 - 4).max(92));
        Self {
            bar: R::new(3, TOOLBAR_Y, w - 6, TOOLBAR_H),
            moon: R::new(7, 23, 14, 16),
            slider: R::new(21, 21, 50, 20),
            sun: R::new(72, 23, 16, 16),
            back: R::new(mid_x, 23, 18, 16),
            reset: R::new(mid_x + 20, 23, 68, 16),
            forward: R::new(mid_x + 90, 23, 18, 16),
            download,
        }
    }
}

pub fn in_toolbar(w: i32, x: i32, y: i32) -> bool {
    Toolbar::of(w).bar.contains(x, y)
}

pub fn hit(w: i32, x: i32, y: i32) -> Hot {
    let t = Toolbar::of(w);
    if !t.bar.contains(x, y) {
        return Hot::None;
    }
    if t.slider.contains(x, y) {
        Hot::Slider
    } else if t.moon.contains(x, y) {
        Hot::Moon
    } else if t.sun.contains(x, y) {
        Hot::Sun
    } else if t.back.contains(x, y) {
        Hot::OffsetBack
    } else if t.reset.contains(x, y) {
        Hot::OffsetReset
    } else if t.forward.contains(x, y) {
        Hot::OffsetForward
    } else if t.download.contains(x, y) {
        Hot::Download
    } else {
        Hot::None
    }
}

/// 滑块轨道上 x 对应的背景明暗值（0..=255）
pub fn slider_value(x: i32) -> u8 {
    (((x - SLIDER_L) as f32 / (SLIDER_R - SLIDER_L) as f32).clamp(0.0, 1.0) * 255.0).round() as u8
}

/// 按背景明暗调节后的歌词面板底色（0 = 全黑，128 = 主题原色，255 = 明亮底色）
pub fn body_bg(base: Rgba, brightness: u8) -> [u8; 3] {
    let c = if brightness <= 128 {
        Rgba(0, 0, 0, 255).mix(base, brightness as f32 / 128.0)
    } else {
        base.mix(Rgba(0xD8, 0xD8, 0xD8, 255), (brightness - 128) as f32 / 127.0)
    };
    [c.0, c.1, c.2]
}

/// 大封面：默认尺寸时与原版位置一致，面板变大时保持居中
fn big_cover(w: i32, h: i32) -> R {
    R::new(88 + (w - W) / 2, (57 + (h - H) / 2).max(30), 127, 127)
}

fn small_cover(h: i32) -> R {
    R::new(20, (85 + (h - H) / 2).max(30), 62, 62)
}
pub const LINE_H: i32 = 17;

pub fn lyric_area((w, h): (i32, i32)) -> R {
    lyric_area_ex((w, h), true)
}

pub fn lyric_area_ex((w, h): (i32, i32), show_cover: bool) -> R {
    let body = frame::body_rect(w, h);
    let x = if show_cover { small_cover(h).right() + 20 } else { body.x + 15 };
    R::new(x, body.y + 21, body.right() - x - 5, body.h - 24)
}

pub struct CoverModel<'a> {
    pub cover: Option<(&'a [u8], u32, u32)>,
    pub title: &'a str,
    pub artist: &'a str,
    pub album: &'a str,
    /// 有歌曲在播放（否则显示 airplay 标志）
    pub active: bool,
    /// 歌词行与当前行、当前行演唱进度（0..=1，超长单行跟随进度平滑横滚）
    pub lines: &'a [String],
    pub current: Option<usize>,
    pub current_progress: f32,
    /// 电台字幕（几段，越后越新；有字幕时代替歌词显示：按宽度换行，最新的一行在当前行的位置）
    pub captions: &'a [String],
    /// 0 = 大封面 + 信息，1 = 小封面 + 歌词（中间为过渡）
    pub lyric_mode: f32,
    /// 信息浮层透明度 0..1
    pub info: f32,
    pub strip_hover: f32,
    /// 临时提示（下载专辑图片的结果、拖动歌词跳转预览），替换顶部的说明文字
    pub status: Option<&'a str>,
    /// 歌词面板背景明暗（0..=255，128 = 默认）
    pub brightness: u8,
    /// 当前歌曲的歌词时间偏移（毫秒，正值 = 提前）
    pub lyric_offset_ms: i64,
    pub can_offset: bool,
    pub can_download: bool,
    pub hot: Hot,
    /// 拖动歌词跳转期间隐藏顶部工具条，且跳转预览行整句高亮不做卡拉 OK 半句填色
    pub hide_toolbar: bool,
    pub karaoke: bool,
    /// 「配置 → 歌词图片」里的「显示图片」「显示歌词」开关
    pub show_cover: bool,
    pub show_lyric: bool,
}

pub fn paint(c: &mut Canvas, m: &CoverModel) {
    let body = frame::panel(c, m.strip_hover);
    // 标题条悬停提示：仅在指向顶部工具条具体图标/滑块时显示功能名称，平时不显示「歌词图片」文字
    let strip_a = (m.strip_hover.clamp(0.0, 1.0) * 255.0).round() as u8;
    if strip_a > 0 {
        let tip = match m.hot {
            Hot::Moon => Some("调暗背景"),
            Hot::Slider => Some("背景明暗"),
            Hot::Sun => Some("调亮背景"),
            Hot::OffsetBack => Some("歌词延后 0.5 秒"),
            Hot::OffsetReset => Some("恢复歌词时间"),
            Hot::OffsetForward => Some("歌词提前 0.5 秒"),
            Hot::Download => Some("下载歌词"),
            Hot::None => None,
        };
        if let Some(tip) = tip {
            let halo = Rgba(16, 16, 16, (strip_a as u16 * 190 / 255) as u8);
            c.glow_text(tip, FONT, 10, 3, Rgba::gray(228).alpha(strip_a), halo, 2);
        }
    }
    c.push_clip(body);
    let orig_theme = theme::get();
    if m.brightness != 128 {
        if orig_theme.transparent_body {
            // 透明面板模式下保留玻璃透景，按明暗滑块叠加轻柔半透明明暗调光层
            let overlay = if m.brightness < 128 {
                Rgba(0, 0, 0, ((128 - m.brightness) as u16 * 185 / 128) as u8)
            } else {
                Rgba(255, 255, 255, ((m.brightness - 128) as u16 * 130 / 127) as u8)
            };
            c.fill(body, overlay);
        } else {
            let bg = body_bg(theme::body(), m.brightness);
            c.fill(body, Rgba(bg[0], bg[1], bg[2], 255));
            theme::set(theme::Theme { body: bg, ..orig_theme });
        }
    }
    let toolbar_alpha = if m.hide_toolbar { 0.0 } else { m.strip_hover.clamp(0.0, 1.0) };
    // 顶部文字：临时状态（如拖动跳转预览、下载封面结果）正常显示；静态说明文字在进入滚动歌词模式或浮出工具条后自动淡出不占位
    if m.active || m.status.is_some() {
        let hint = m.status.unwrap_or("歌曲及歌词相关信息均来自互联网");
        let vis = if m.status.is_some() {
            1.0 - toolbar_alpha
        } else {
            (1.0 - m.lyric_mode).clamp(0.0, 1.0) * (1.0 - toolbar_alpha)
        };
        let text_a = (vis.clamp(0.0, 1.0) * 255.0).round() as u8;
        if text_a > 0 {
            let tw = crate::gui::text::measure(hint, FONT).0 as i32;
            // 透明面板模式下用浅银白字色 + 轻透明度（避免深灰字叠暗影显得发黑发厚），与播放条 0:01 质感一致
            let hcol = if orig_theme.transparent_body {
                Rgba::gray(225).alpha(((text_a as u16 * 185) / 255) as u8)
            } else {
                theme::g(128).alpha(text_a)
            };
            c.text(hint, FONT, (c.w - tw) / 2, body.y + 4, hcol, Hint::ClearType);
        }
    }
    let has_text = m.show_lyric && (!m.lines.is_empty() || !m.captions.is_empty());
    if !m.active || (!m.show_cover && !has_text) {
        // 空闲（或既关了图片也没有可显示的歌词）时显示居中的 airplay 标志
        let s = skin();
        let (x, y) = ((c.w - s.logo.w as i32) / 2, body.y + 54 + (c.h - H) / 2);
        let ink = theme::g(255);
        c.art(Art::LogoArc, x, y, theme::focus());
        c.art(Art::Logo, x, y, ink);
        c.art_reflect(Art::Logo, x, y, 54, 16, 0.28, ink);
        theme::set(orig_theme);
        if toolbar_alpha > 0.0 {
            paint_toolbar(c, m, body, toolbar_alpha);
        }
        c.pop_clip();
        return;
    }
    let (big, small) = (big_cover(c.w, c.h), small_cover(c.h));
    let k = if m.show_lyric { m.lyric_mode.clamp(0.0, 1.0) } else { 0.0 };
    if m.show_cover {
        let lerp = |a: i32, b: i32| a + ((b - a) as f32 * k).round() as i32;
        let cr = R::new(lerp(big.x, small.x), lerp(big.y, small.y), lerp(big.w, small.w), lerp(big.h, small.h));
        draw_cover(c, m.cover, cr);
    }
    if k > 0.0 && m.show_lyric {
        let a = (k * 255.0) as u8;
        let area = lyric_area_ex((c.w, c.h), m.show_cover);
        if m.captions.is_empty() {
            lyric_lines(c, m.lines, m.current, m.current_progress, m.karaoke, small, body, area, a);
        } else {
            let room = (area.w - 2).max(40) as f32;
            let lines: Vec<String> = m.captions.iter().flat_map(|p| crate::gui::captions::wrap(p, FONT, room)).collect();
            lyric_lines(c, &lines, lines.len().checked_sub(1), 1.0, false, small, body, area, a);
        }
    }
    theme::set(orig_theme);
    if m.info > 0.0 && (m.show_cover || !has_text) {
        info_overlay(c, m, body, (m.info * 255.0) as u8);
    }
    if toolbar_alpha > 0.0 {
        paint_toolbar(c, m, body, toolbar_alpha);
    }
    c.pop_clip();
}

/// 顶部悬停小面板（全控件 SDF / 矢量绘制，透明面板模式下同步切换为清透毛玻璃条）
fn paint_toolbar(c: &mut Canvas, m: &CoverModel, body: R, alpha: f32) {
    let a = (alpha * 255.0).round() as u8;
    if a == 0 {
        return;
    }
    let trans = theme::transparent_body();
    let tb = Toolbar::of(c.w);
    if trans {
        let line_c = Rgba(255, 255, 255, (alpha * 68.0).round() as u8);
        c.fill(R::new(body.x, body.y, body.w, 1), line_c);
        c.fill(R::new(body.x, body.y + 1, body.w, TOOLBAR_H - 3), Rgba(0, 0, 0, (alpha * 24.0).round() as u8));
        c.fill(R::new(body.x, body.y + TOOLBAR_H - 2, body.w, 1), line_c);
        c.fill(R::new(body.x, body.y + TOOLBAR_H - 1, body.w, 1), Rgba(0, 0, 0, (alpha * 48.0).round() as u8));
    } else {
        c.fill(R::new(body.x, body.y, body.w, 1), Rgba::gray(59).alpha(a));
        c.fill(R::new(body.x, body.y + 1, body.w, TOOLBAR_H - 3), Rgba(10, 10, 10, (alpha * 242.0).round() as u8));
        c.fill(R::new(body.x, body.y + TOOLBAR_H - 2, body.w, 1), Rgba::gray(59).alpha(a));
        c.fill(R::new(body.x, body.y + TOOLBAR_H - 1, body.w, 1), Rgba(0, 0, 0, (alpha * 198.0).round() as u8));
    }

    // 月亮图标（暗端）
    let moon_g = if trans {
        if m.hot == Hot::Moon { 255 } else { 222 }
    } else if m.hot == Hot::Moon {
        200
    } else {
        118
    };
    let moon_col = Rgba::gray(moon_g).alpha(a);
    let moon = Shape::of(vec![S::Circle(0.0, 0.0, 4.4)]).minus(vec![S::Circle(2.3, -1.1, 3.7)]);
    draw_sdf_glass(c, R::new(6, 23, 16, 16), 13.8, 30.5, &moon, moon_col, trans);

    // 明暗滑块：抗锯齿圆角凹槽 + 矢量圆点滑块
    if trans {
        c.round_rect(
            R::new(SLIDER_L, 28, SLIDER_R - SLIDER_L, 5),
            2.0,
            Some(Rgba(0, 0, 0, (alpha * 54.0).round() as u8)),
            Some(Rgba(255, 255, 255, (alpha * 86.0).round() as u8)),
        );
    } else {
        c.round_rect(
            R::new(SLIDER_L, 28, SLIDER_R - SLIDER_L, 5),
            2.0,
            Some(Rgba::gray(54).alpha(a)),
            Some(Rgba::gray(38).alpha(a)),
        );
    }
    let kx = SLIDER_L as f32 + (SLIDER_R - SLIDER_L) as f32 * (m.brightness as f32 / 255.0);
    let ky = 30.5f32;
    let boost = if m.hot == Hot::Slider { 22.0 } else { 0.0 };
    let sc = c.scale;
    c.shade(R::new(kx.floor() as i32 - 8, 22, 17, 17), true, |lx, ly| {
        let d = (lx - kx).hypot(ly - ky);
        let cov = ((7.0 - d) * sc).clamp(0.0, 1.0);
        let g = if d < 3.4 {
            215.0
        } else if d < 4.8 {
            215.0 - (d - 3.4) * 72.0
        } else {
            (92.0 - (d - 4.8) * 26.0).max(28.0)
        };
        (Rgba::gray((g + boost).min(255.0) as u8).alpha(a), cov)
    });

    // 太阳图标（亮端：圆环 + 八向短光芒）
    let sun_g = if trans {
        if m.hot == Hot::Sun { 255 } else { 222 }
    } else if m.hot == Hot::Sun {
        200
    } else {
        118
    };
    let sun_col = Rgba::gray(sun_g).alpha(a);
    let mut sun_parts = vec![S::Ring(0.0, 0.0, 3.4, 1.5)];
    for i in 0..8 {
        let ang = (i as f32) * std::f32::consts::FRAC_PI_4;
        let (cs, sn) = (ang.cos(), ang.sin());
        sun_parts.push(S::Line(cs * 5.2, sn * 5.2, cs * 6.9, sn * 6.9, 1.35));
    }
    let sun = Shape::of(sun_parts);
    draw_sdf_glass(c, R::new(71, 22, 18, 18), 80.0, 30.5, &sun, sun_col, trans);

    // 中间歌词时间微调：[-] [+0.000] [+]
    let back_fg = tool_box(c, tb.back, m.can_offset, m.hot == Hot::OffsetBack, a, trans);
    let minus_shape = Shape::of(vec![S::Rect(-3.1, -0.95, 3.1, 0.95, 0.45)]);
    draw_sdf_glass(c, tb.back, tb.back.x as f32 + tb.back.w as f32 * 0.5, tb.back.y as f32 + tb.back.h as f32 * 0.5, &minus_shape, back_fg, trans);

    let reset_fg = tool_box(c, tb.reset, m.can_offset, m.hot == Hot::OffsetReset, a, trans);
    draw_offset_readout(c, tb.reset, m.lyric_offset_ms, reset_fg);

    let fwd_fg = tool_box(c, tb.forward, m.can_offset, m.hot == Hot::OffsetForward, a, trans);
    let plus_shape = Shape::of(vec![S::Rect(-3.1, -0.95, 3.1, 0.95, 0.45), S::Rect(-0.95, -3.1, 0.95, 3.1, 0.45)]);
    draw_sdf_glass(c, tb.forward, tb.forward.x as f32 + tb.forward.w as f32 * 0.5, tb.forward.y as f32 + tb.forward.h as f32 * 0.5, &plus_shape, fwd_fg, trans);

    // 右侧下载歌词按钮：[↓]
    let dl_fg = tool_box(c, tb.download, m.can_download, m.hot == Hot::Download, a, trans);
    let arrow = Shape::of(vec![
        S::Rect(-0.95, -4.0, 0.95, 0.6, 0.35),
        S::Poly(vec![(-3.8, -0.1), (3.8, -0.1), (0.0, 4.1)], 0.25),
    ]);
    draw_sdf_glass(c, tb.download, tb.download.x as f32 + tb.download.w as f32 * 0.5, tb.download.y as f32 + tb.download.h as f32 * 0.5, &arrow, dl_fg, trans);
}

fn draw_sdf_glass(c: &mut Canvas, bounds: R, cx: f32, cy: f32, shape: &Shape, col: Rgba, halo: bool) {
    let k = c.scale;
    let a = col.3 as f32 / 255.0;
    if halo && a > 0.02 {
        c.shade(bounds, true, |lx, ly| {
            let sd = shape.d(lx - cx, ly - cy);
            let inner = (0.5 - sd * k).clamp(0.0, 1.0);
            let glow = (1.0 - sd.max(0.0) / 2.2).clamp(0.0, 1.0);
            (Rgba(12, 12, 12, 255), glow * glow * (1.0 - inner * 0.85) * a * 0.62)
        });
    }
    let rgb = Rgba(col.0, col.1, col.2, 255);
    c.shade(bounds, true, |lx, ly| (rgb, ((0.5 - shape.d(lx - cx, ly - cy) * k).clamp(0.0, 1.0)) * a));
}

/// 顶部小面板里的抗锯齿圆角细边按钮：实色模式下为深灰实底，透明面板模式下为半透明玻璃胶囊
fn tool_box(c: &mut Canvas, r: R, enabled: bool, hot: bool, a: u8, trans: bool) -> Rgba {
    if trans {
        let (ea, fa, fg, fg_a) = match (enabled, hot) {
            (true, true) => (155u16, 48u16, 255u8, a),
            (true, false) => (108, 28, 240, a),
            (false, _) => (52, 14, 185, ((a as u16 * 125) / 255) as u8),
        };
        let fill_c = if hot && enabled {
            Rgba(255, 255, 255, ((a as u16 * fa) / 255) as u8)
        } else {
            Rgba(0, 0, 0, ((a as u16 * fa) / 255) as u8)
        };
        let edge_c = Rgba(255, 255, 255, ((a as u16 * ea) / 255) as u8);
        c.round_rect(r, 2.0, Some(fill_c), Some(edge_c));
        return Rgba::gray(fg).alpha(fg_a);
    }
    let (edge, fill, fg) = match (enabled, hot) {
        (true, true) => (145u8, 72u8, 255u8),
        (true, false) => (103, 51, 215),
        (false, _) => (44, 18, 72),
    };
    c.round_rect(r, 2.0, Some(Rgba::gray(fill).alpha(a)), Some(Rgba::gray(edge).alpha(a)));
    Rgba::gray(fg).alpha(a)
}

/// 在中间 68×16 框内用与播放条时间一致的平滑矢量字体居中绘制 `+0.000` / `-0.500`
fn draw_offset_readout(c: &mut Canvas, r: R, offset_ms: i64, col: Rgba) {
    let sign = if offset_ms < 0 { '-' } else { '+' };
    let abs = offset_ms.unsigned_abs().min(99_999);
    let s = format!("{sign}{}.{:03}", abs / 1000, abs % 1000);
    let (tw, th) = crate::gui::text::measure(&s, FONT_OFFSET);
    let x = r.x + ((r.w as f32 - tw) * 0.5).round() as i32;
    let y = r.y + ((r.h as f32 - th) * 0.5).round() as i32;
    c.push_clip(r.shrink(1));
    c.text(&s, FONT_OFFSET, x, y, col, Hint::ClearType);
    c.pop_clip();
}

/// 封面 + 下方倒影
fn draw_cover(c: &mut Canvas, cover: Option<(&[u8], u32, u32)>, r: R) {
    match cover {
        Some((px, w, h)) => {
            c.image(px, w, h, r, 1.0);
            // 倒影：翻转后渐隐
            let rh = (r.h / 3).max(1);
            for dy in 0..rh {
                let a = 0.25 * (1.0 - dy as f32 / rh as f32);
                let sy = ((r.h - 1 - dy) as u32 * h / r.h as u32).min(h - 1);
                let row = &px[(sy * w * 4) as usize..((sy + 1) * w * 4) as usize];
                c.image(row, w, 1, R::new(r.x, r.bottom() + 1 + dy, r.w, 1), a);
            }
        }
        None => c.art_scaled(Art::Cover, r, theme::g(70)),
    }
}

/// 歌词：当前行支持逐字/平滑卡拉 OK 焦点色推进，超长单句保持一行跟随演唱进度平滑左移并在裁切边缘柔和渐隐。
#[allow(clippy::too_many_arguments)]
fn lyric_lines(c: &mut Canvas, lines: &[String], current: Option<usize>, progress: f32, karaoke: bool, small: R, body: R, area: R, a: u8) {
    let x = area.x;
    let anchor = small.y + small.h / 2 - 6;
    let cur = current.unwrap_or(0) as i32;
    let trans = theme::transparent_body();
    c.push_clip(area);
    for (i, line) in lines.iter().enumerate() {
        let d = i as i32 - cur;
        let y = anchor + d * LINE_H;
        if y < body.y || y > body.bottom() || line.is_empty() {
            continue;
        }
        let is_cur = current == Some(i);
        let unplayed = if trans {
            let dist_a = if is_cur { 246 } else { (238 - d.abs().min(5) * 24) as u8 };
            Rgba::gray(244).alpha(((dist_a as u16 * a as u16) / 255) as u8)
        } else if is_cur {
            theme::g(232).alpha(a)
        } else {
            theme::g((230 - d.abs().min(6) * 22) as u8).alpha(a)
        };
        let focus = theme::focus().alpha(a);
        let lw = crate::gui::text::measure(line, FONT).0;
        let overflow = (lw - area.w as f32).max(0.0);
        if !is_cur && overflow <= 0.0 {
            c.text(line, FONT, x, y, unplayed, Hint::ClearType);
        } else {
            let p = progress.clamp(0.0, 1.0);
            let shift = if is_cur && overflow > 0.0 {
                (p * lw - area.w as f32 * 0.42).clamp(0.0, overflow)
            } else {
                0.0
            };
            let (base_col, fill_split) = if is_cur {
                if karaoke { (unplayed, Some((focus, p * lw))) } else { (focus, None) }
            } else {
                (unplayed, None)
            };
            draw_lyric_line(c, line, area, y, shift, overflow, base_col, fill_split);
        }
    }
    c.pop_clip();
}

/// 单遍绘制支持卡拉 OK 渐进填色与物理像素级超长句横滚的歌词行（避免重复叠字发粗，裁切边缘平滑渐隐）
#[allow(clippy::too_many_arguments)]
fn draw_lyric_line(
    c: &mut Canvas,
    line: &str,
    area: R,
    y: i32,
    shift_logical: f32,
    overflow_logical: f32,
    col: Rgba,
    karaoke_split: Option<(Rgba, f32)>,
) {
    let pf = FONT.scaled(c.scale);
    let trans = theme::transparent_body();
    let m = crate::gui::text::cached(line, pf, if trans { Hint::Gray } else { Hint::ClearType });
    let area_px = c.tr(area);
    let px_shift = (shift_logical * c.scale).round() as i32;
    let max_px_shift = (overflow_logical * c.scale).round() as i32;
    let ox = area_px.x - px_shift;
    let oy = c.tx(y);
    let fade_w = (12.0 * c.scale).max(4.0);
    let fade_left = overflow_logical > 0.5 && px_shift > 1;
    let fade_right = overflow_logical > 0.5 && px_shift < max_px_shift - 1;
    let edge_factor = |px: i32| -> f32 {
        let mut k = 1.0f32;
        if fade_left {
            k = k.min(((px - area_px.x) as f32 + 0.5) / fade_w);
        }
        if fade_right {
            k = k.min(((area_px.right() - 1 - px) as f32 + 0.5) / fade_w);
        }
        k.clamp(0.0, 1.0)
    };

    // 透明面板模式下垫上轻薄无过饱和的羽化衬影
    if trans && col.3 > 8 {
        let r = (1.6 * c.scale).round().max(1.0) as i32;
        let hm = crate::gui::draw::cached_soft_blur(line, pf, r);
        let bx = ox - r;
        let by = oy - r;
        let bclip = c.clip_px().inter(&area_px).inter(&R::new(bx - 1, by, hm.w as i32, hm.h as i32));
        let layer_a = ((col.3 as u16 * 96) / 255) as f32 / 255.0;
        for py in bclip.y..bclip.bottom() {
            for px in bclip.x..bclip.right() {
                let g = hm.cov[((py - by) * hm.w as i32 + (px - bx + 1)) as usize][1];
                if g == 0 {
                    continue;
                }
                let a = (g as f32 / 255.0) * layer_a * edge_factor(px);
                if a > 0.002 {
                    c.blend_px(px, py, Rgba(16, 16, 16, 255), a);
                }
            }
        }
    }

    let clip = c.clip_px().inter(&area_px).inter(&R::new(ox - 1, oy, m.w as i32, m.h as i32));
    if clip.w <= 0 || clip.h <= 0 {
        return;
    }
    let feather_px = (2.2 * c.scale).max(1.5);
    let split_info = karaoke_split.map(|(pcol, split_l)| (pcol, split_l * c.scale));
    for py in clip.y..clip.bottom() {
        for px in clip.x..clip.right() {
            let cov = m.cov[((py - oy) * m.w as i32 + (px - ox + 1)) as usize];
            if cov == [0; 3] {
                continue;
            }
            let cur_col = match split_info {
                Some((pcol, split_px)) => {
                    let t = (((px - ox) as f32 - split_px) / feather_px + 0.5).clamp(0.0, 1.0);
                    pcol.mix(col, t)
                }
                None => col,
            };
            let ek = edge_factor(px);
            let a = (cur_col.3 as f32 / 255.0) * ek;
            if a <= 0.002 {
                continue;
            }
            let idx = (py * c.pw + px) as usize;
            if c.px[idx][3] < 255 {
                let g = ((cov[0] as u16 + cov[1] as u16 * 2 + cov[2] as u16 + 2) / 4) as f32 / 255.0;
                c.blend_px(px, py, Rgba(cur_col.0, cur_col.1, cur_col.2, 255), g * a);
                continue;
            }
            let dst = &mut c.px[idx];
            let ch = [cur_col.2, cur_col.1, cur_col.0];
            let cv = [cov[2], cov[1], cov[0]];
            for k in 0..3 {
                let t = cv[k] as f32 / 255.0 * a;
                dst[k] = (ch[k] as f32 * t + dst[k] as f32 * (1.0 - t) + 0.5) as u8;
            }
            let t = cov.iter().copied().max().unwrap_or(0) as f32 / 255.0 * a;
            dst[3] = (255.0 * t + dst[3] as f32 * (1.0 - t) + 0.5) as u8;
        }
    }
}

fn info_overlay(c: &mut Canvas, m: &CoverModel, body: R, a: u8) {
    let r = R::new(body.x, c.h - 70, body.w, 62);
    let trans = theme::transparent_body();
    if trans {
        let line_c = Rgba(255, 255, 255, ((a as u16 * 68) / 255) as u8);
        c.fill(R::new(r.x, r.y, r.w, 1), line_c);
        c.fill(R::new(r.x, r.y + 1, r.w, r.h - 2), Rgba(0, 0, 0, (a as f32 * 0.24) as u8));
        c.fill(R::new(r.x, r.bottom() - 1, r.w, 1), line_c);
    } else {
        c.fill(R::new(r.x, r.y, r.w, 1), Rgba::gray(59).alpha(a));
        c.fill(R::new(r.x, r.y + 1, r.w, r.h - 2), Rgba(10, 10, 10, (a as f32 * 0.85) as u8));
        c.fill(R::new(r.x, r.bottom() - 1, r.w, 1), Rgba::gray(59).alpha(a));
    }
    let col = Rgba::gray(240).alpha(a);
    let ic = Rgba::gray(if trans { 215 } else { 120 }).alpha(a);
    c.text(m.title, FONT, 14, r.y + 6, col, Hint::ClearType);
    c.icon(icons::MIC, 10, r.y + 24, ic);
    c.text(m.artist, FONT, 32, r.y + 24, col, Hint::ClearType);
    c.icon(icons::DISC, 10, r.y + 42, ic);
    c.text(m.album, FONT, 32, r.y + 42, col, Hint::ClearType);
}
