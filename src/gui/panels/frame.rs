//! 面板通用外框：四周 2 像素留给吸附与调整大小，亮线和磨砂都画在框内（顶部两角是圆角）；
//! 顶部是半透明的玻璃标题条（空闲时几乎完全透明，悬停时更不透明，关闭按钮后面有一团光）；
//! 标题条下一条暗线；主体为「整体颜色」，两侧和底边是主体与白色混合的亮线。

use crate::gui::canvas::{Canvas, Glass, R, Rgba};
use crate::gui::theme;

pub const STRIP_H: i32 = 18;
/// 圆角半径（开启「窗口黑边/晕染」时四角均为圆角）
const RADIUS: f32 = 4.0;
/// 玻璃上的亮线（顶边、标题条两侧、标题条底边）
pub const HIGHLIGHT: Rgba = Rgba(0xE2, 0xE2, 0xE2, 96);
/// 启用窗口黑边时的圆角细轮廓线（柔和炭黑，贴合圆角，吸附时落在缝隙内不遮挡邻窗亮边）
pub const DARK_BORDER: Rgba = Rgba(0, 0, 0, 172);

/// 按「玻璃通透」计算的玻璃薄雾系数（通透度越高，底色越轻盈清亮）
pub fn glass_veil() -> f32 {
    let t = theme::glass_clarity() as f32 / 255.0;
    1.35 - 0.55 * t
}

/// 按「玻璃通透」微调的玻璃高光亮线
pub fn glass_highlight() -> Rgba {
    let t = theme::glass_clarity() as f32 / 255.0;
    Rgba(0xE6, 0xE6, 0xE6, (90.0 + 24.0 * t).round() as u8)
}

/// 主体颜色（整体颜色）
pub fn body_bg() -> Rgba {
    theme::body()
}

/// 玻璃上的文字（标题条上的标题）后面的暗色光晕：玻璃几乎透明，放在什么背景上都看得清
pub const TITLE_HALO: Rgba = Rgba(16, 16, 16, 190);

/// 画外框，返回主体区域（不含标题条与边）
pub fn panel(c: &mut Canvas, strip_hover: f32) -> R {
    panel_ex(c, strip_hover)
}

/// 到圆角外框的有符号距离（内部为负，单位为实际像素）
#[allow(clippy::too_many_arguments)]
fn sdf(l: f32, t: f32, rr: f32, b: f32, px: f32, py: f32, r_top: f32, r_bottom: f32) -> f32 {
    let r = if py < (t + b) / 2.0 { r_top } else { r_bottom };
    if r > 0.0 && (px < l + r || px > rr - r) && (py < t + r || py > b - r) {
        let (dx, dy) = (px - px.clamp(l + r, rr - r), py - py.clamp(t + r, b - r));
        (dx * dx + dy * dy).sqrt() - r
    } else {
        let (ex, ey) = ((l - px).max(px - rr), (t - py).max(py - b));
        ex.max(ey)
    }
}

pub(crate) fn rounded_sdf(p: R, px: f32, py: f32, r_top: f32, r_bottom: f32) -> f32 {
    sdf(p.x as f32, p.y as f32, p.right() as f32, p.bottom() as f32, px, py, r_top, r_bottom)
}

/// 画玻璃外框。开启「窗口黑边」或「边缘晕染」任一项时四角均为抗锯齿圆角；
/// 开启「窗口黑边」时紧贴亮线外侧绘制 1 逻辑像素的圆角描边，开启「边缘晕染」时由独立穿透光晕层叠加向外扩散的柔和晕染。
pub fn shape(c: &mut Canvas, o: R, radius: f32, sep_y: Option<i32>, stroke: impl Fn(i32) -> Rgba, fill: impl Fn(i32, i32) -> Rgba) {
    let p = c.tr(o);
    let (l, t, rr, b) = (p.x as f32, p.y as f32, p.right() as f32, p.bottom() as f32);
    let dark = theme::dark_border();
    let round_all = theme::round_all_corners();
    let rt = (radius * c.scale).min(p.w.min(p.h) as f32 / 2.0);
    let rb = if round_all || sep_y.is_none() { rt } else { 0.0 };
    let bw = c.line_px();
    let height = sep_y.map_or(p.h, |y| c.tx(y) - p.y);
    c.glass = Some(Glass { bounds: p, radius: rt, height, opacity: 1.0 });
    let pad = if dark { bw.ceil() as i32 + 1 } else { 0 };
    let area = R::new(p.x - pad, p.y - pad, p.w + 2 * pad, p.h + 2 * pad).inter(&R::new(0, 0, c.pw, c.ph));
    let max_x = (p.right() - 1).max(p.x);
    let max_y = (p.bottom() - 1).max(p.y);
    let cols: Vec<i32> = (0..c.pw).map(|x| c.lp(x.clamp(p.x, max_x))).collect();
    for y in area.y..area.bottom() {
        let row = c.lp(y.clamp(p.y, max_y));
        for x in area.x..area.right() {
            let d = sdf(l, t, rr, b, x as f32 + 0.5, y as f32 + 0.5, rt, rb);
            let outer = (0.5 - d).clamp(0.0, 1.0);
            let inner = (0.5 - bw - d).clamp(0.0, 1.0);
            if inner > 0.0 {
                c.blend_px(x, y, fill(cols[x as usize], row), inner);
            }
            if outer > inner {
                c.blend_px(x, y, stroke(row), outer - inner);
            }
            if dark {
                let cov_dark = (0.5 + bw - d).clamp(0.0, 1.0);
                if cov_dark > outer {
                    c.blend_px(x, y, DARK_BORDER, cov_dark - outer);
                }
            }
        }
    }
}

/// 面板主体内容绘制完后，若开启了圆角黑边或边缘晕染，把左下、右下两角收口成平滑圆角并补齐内亮线（及可选的圆角黑边）。
pub fn seal_bottom_corners(c: &mut Canvas, clear_inside: bool) {
    if !theme::round_all_corners() || c.w < 8 || c.h < 8 {
        return;
    }
    let dark = theme::dark_border();
    let p = c.tr(R::new(2, 2, c.w - 4, c.h - 4));
    let (l, t, rr, b) = (p.x as f32, p.y as f32, p.right() as f32, p.bottom() as f32);
    let rt = (RADIUS * c.scale).min(p.w.min(p.h) as f32 / 2.0);
    let bw = c.line_px();
    let edge = if theme::transparent_body() { glass_highlight() } else { theme::edge() };
    let pad = if dark { bw.ceil() as i32 + 1 } else { 0 };
    let span = (rt + bw + 2.0).ceil() as i32;
    let y0 = (p.bottom() - span).max(p.y + p.h / 2).clamp(0, c.ph);
    let y1 = (p.bottom() + pad).clamp(0, c.ph);
    let ranges = [
        ((p.x - pad).clamp(0, c.pw), (p.x + span).clamp(0, c.pw)),
        ((p.right() - span).clamp(0, c.pw), (p.right() + pad).clamp(0, c.pw)),
    ];
    for y in y0..y1 {
        for (x0, x1) in ranges {
            for x in x0..x1 {
                let d = sdf(l, t, rr, b, x as f32 + 0.5, y as f32 + 0.5, rt, rt);
                let inner = (0.5 - bw - d).clamp(0.0, 1.0);
                if inner >= 1.0 {
                    continue;
                }
                let idx = (y * c.pw + x) as usize;
                let old = c.px[idx];
                c.px[idx] = if !clear_inside && inner > 0.0 && old[3] > 0 {
                    old.map(|v| (v as f32 * inner).round() as u8)
                } else {
                    [0; 4]
                };
                let outer = (0.5 - d).clamp(0.0, 1.0);
                if outer > inner {
                    c.blend_px(x, y, edge, outer - inner);
                }
                if dark {
                    let cov_dark = (0.5 + bw - d).clamp(0.0, 1.0);
                    if cov_dark > outer {
                        c.blend_px(x, y, DARK_BORDER, cov_dark - outer);
                    }
                }
            }
        }
    }
}

fn panel_ex(c: &mut Canvas, strip_hover: f32) -> R {
    c.clear();
    let o = R::new(2, 2, c.w - 4, c.h - 4);
    let trans = theme::transparent_body();
    let (body, edge, sep) = (theme::body(), theme::edge(), theme::separator());
    let hl = glass_highlight();
    let veil = glass_veil();
    let ba = theme::border_alpha() as f32;
    let hover = strip_hover.clamp(0.0, 1.0);
    let close = strip_close(c);
    let gx = close.x as f32 + close.w as f32 / 2.0;
    // 行：o.y 顶边亮线；o.y+1 ..= o.y+15 玻璃；o.y+16 亮线；o.y+17 暗线；以下为主体
    let (glass0, line_y, sep_y) = (o.y + 1, o.y + 16, o.y + 17);
    let body_h = (o.bottom() - 1 - (sep_y + 1)).max(1) as f32;
    let stroke = |y: i32| if trans || y < sep_y { hl } else { edge };
    let fill = |x: i32, y: i32| {
        if y < glass0 || y == line_y {
            hl
        } else if y < line_y {
            let t = (y - glass0) as f32;
            let idle = 2.0 + 2.0 * t;
            let glow = 126.4 + 6.8 * t - 2.1 * (x as f32 + 0.5 - gx).abs();
            let hov = (5.0 + 6.0 * t).max(glow);
            let a = (ba + (idle + (hov - idle) * hover) * veil).clamp(0.0, 255.0);
            let (r, g, b) = theme::tint((130.0 + 2.8 * t).round() as u8);
            Rgba(r, g, b, a.round() as u8)
        } else if y == sep_y {
            if trans { Rgba(0, 0, 0, 72) } else { sep }
        } else if trans {
            // 「整体颜色 → 透明」：面板主体与主播放窗体完全同款半透明玻璃 + 整窗雾化
            let u = ((y - (sep_y + 1)) as f32 / body_h).clamp(0.0, 1.0);
            let idle = 8.0 + u * 28.0;
            let hov = idle + 10.0 * hover;
            let a = (ba + hov * veil).clamp(0.0, 255.0);
            let (r, g, b) = theme::tint((141.0 + 32.0 * u).round() as u8);
            Rgba(r, g, b, a.round() as u8)
        } else {
            body
        }
    };
    // 透明面板模式下 sep_y 传 None，让四角圆角与整窗毛玻璃覆盖整个面板（与主播放窗体一致）
    shape(c, o, RADIUS, (!trans).then_some(sep_y), stroke, fill);
    // 悬停时在光的中心显示关闭按钮
    if hover > 0.0 {
        c.icon(crate::skin::icons::W_CLOSE, close.x, close.y, Rgba::gray(235).alpha((hover * 255.0) as u8));
    }
    R::new(o.x + 1, sep_y + 1, o.w - 2, o.bottom() - 1 - (sep_y + 1))
}

/// 宽 w、高 h 的外框里「主体窗口」的区域：标题条下面的暗线以下，连同两侧和底边的亮线
/// （原版的主体是单独的一个窗口，开着「配置文件存放位置」时整块变暗；504×386 的配置窗口是 500×365）
pub fn body_rect(w: i32, h: i32) -> R {
    R::new(2, 2 + 17, w - 4, h - 4 - 17)
}

/// 标题条上的关闭按钮区域（悬停时显示；后面的光以它为中心）
pub fn strip_close(c: &Canvas) -> R {
    close_rect(c.w)
}

/// 宽 `w` 的面板标题条上的关闭按钮区域
pub fn close_rect(w: i32) -> R {
    R::new(w - 39, 3, 15, 15)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::app::{PANES, Pane, Sizes};
    use crate::gui::{panels::bar, resize, scale};

    #[test]
    fn snapped_frames_keep_their_borders_and_transparent_margins() {
        let sizes = Sizes::from_settings(&Default::default());
        for zoom in (scale::MIN..=scale::MAX).step_by(scale::STEP as usize) {
            let mut frames = Vec::new();
            for pane in PANES {
                let (w, h) = sizes.size(pane);
                let mut c = Canvas::with_scale(w, h, zoom as f32 / 100.0);
                let outer = R::new(0, 0, w, h).shrink(2);
                if pane == Pane::Bar {
                    let layout = bar::Layout::of(w, 0.0, 0.0);
                    bar::glass(&mut c, layout.frame, RADIUS, 0.0);
                } else {
                    panel(&mut c, 0.0);
                }
                if resize::limits(pane).is_some() {
                    resize::grip_margins(&mut c, pane);
                }
                let p = c.tr(outer);
                let glass = c.glass.unwrap();
                assert_eq!(glass.bounds, p);
                assert_eq!(glass.radius, RADIUS * c.scale);
                let bottom = if pane == Pane::Bar { p.bottom() } else { c.tx(body_rect(w, h).y) };
                assert_eq!(glass.bounds.y + glass.height, bottom);
                let alpha = |x: i32, y: i32| c.px[(y * c.pw + x) as usize][3];
                for y in 0..c.ph {
                    for x in 0..c.pw {
                        if !p.contains(x, y) {
                            assert!(alpha(x, y) <= 1, "{pane:?} {zoom}% ({x}, {y})");
                        }
                    }
                }
                assert!(alpha(c.pw / 2, p.y) > 1 && alpha(c.pw / 2, p.bottom() - 1) > 1);
                assert!(alpha(p.x, p.y) <= 1);
                assert!(alpha(p.x, c.ph / 2) > 1 && alpha(p.right() - 1, c.ph / 2) > 1);
                assert_eq!(alpha(0, c.ph / 2), u8::from(resize::limits(pane).is_some()));

                let (x, y) = sizes.default_offset(pane);
                let r = R::new(c.tx(x) + p.x, c.tx(y) + p.y, p.w, p.h);
                for other in &frames {
                    let overlap = r.inter(other);
                    assert!(overlap.w == 0 || overlap.h == 0, "{pane:?} {zoom}% {overlap:?}");
                }
                frames.push(r);
            }
        }
    }

    #[test]
    fn body_rect_matches_original_settings() {
        // 原版「配置」的主体窗口 500×365，在外框 (2, 19)（实测变暗的范围）
        assert_eq!(body_rect(504, 386), R::new(2, 19, 500, 365));
    }

    #[test]
    fn rounded_corners_and_glass_clarity_behave_across_scales() {
        let orig = theme::get();
        theme::set(theme::Theme { dark_border: true, glass_clarity: 200, halo_width: 2, ..orig });
        let sizes = Sizes::from_settings(&Default::default());
        for zoom in (scale::MIN..=scale::MAX).step_by(scale::STEP as usize) {
            let mut inner_frames: Vec<R> = Vec::new();
            for pane in PANES {
                let (w, h) = sizes.size(pane);
                let mut c = Canvas::with_scale(w, h, zoom as f32 / 100.0);
                let outer = R::new(0, 0, w, h).shrink(2);
                if pane == Pane::Bar {
                    let layout = bar::Layout::of(w, 0.0, 0.0);
                    bar::glass(&mut c, layout.frame, RADIUS, 0.0);
                } else {
                    panel(&mut c, 0.0);
                    seal_bottom_corners(&mut c, false);
                }
                if resize::limits(pane).is_some() {
                    resize::grip_margins(&mut c, pane);
                }
                let p = c.tr(outer);
                let bw = c.line_px().round() as i32;
                let px = |x: i32, y: i32| c.px[(y * c.pw + x) as usize];

                // 开启黑边时四边外侧有清晰圆角黑边，且四个外角直角顶点处完全透明（真圆角而非直角矩形）
                assert!(px(p.x - 1, c.ph / 2)[3] > 90 && px(p.right(), c.ph / 2)[3] > 90);
                for (cx, cy) in [
                    (p.x - bw, p.y - bw),
                    (p.right() - 1 + bw, p.y - bw),
                    (p.x - bw, p.bottom() - 1 + bw),
                    (p.right() - 1 + bw, p.bottom() - 1 + bw),
                ] {
                    assert!(px(cx, cy)[3] <= 1, "{pane:?} {zoom}% sharp corner leaked at ({cx},{cy})={:?}", px(cx, cy));
                }

                let (ox, oy) = sizes.default_offset(pane);
                let inner_r = R::new(c.tx(ox) + p.x, c.tx(oy) + p.y, p.w, p.h);
                for prev_inner in &inner_frames {
                    let hit = inner_r.inter(prev_inner);
                    assert!(hit.w == 0 || hit.h == 0, "{pane:?} {zoom}% overlapped: {hit:?}");
                }
                inner_frames.push(inner_r);
            }
        }

        // 玻璃通透度：255 比 0 更清透（玻璃底色 alpha 更低）
        theme::set(theme::Theme { glass_clarity: 0, dark_border: false, ..orig });
        let mut dense = Canvas::new(304, bar::H);
        bar::glass(&mut dense, R::new(2, 2, 300, 64), RADIUS, 0.5);
        theme::set(theme::Theme { glass_clarity: 255, dark_border: false, ..orig });
        let mut clear = Canvas::new(304, bar::H);
        bar::glass(&mut clear, R::new(2, 2, 300, 64), RADIUS, 0.5);
        assert!(clear.px[(34 * 304 + 152) as usize][3] < dense.px[(34 * 304 + 152) as usize][3]);
        theme::set(orig);
    }
}
