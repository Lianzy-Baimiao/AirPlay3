//! 窗口外圈柔和圆角晕染层（鼠标穿透的分层窗口，垫在主界面 / 迷你条 / 配置窗口正下方）：
//! 效果与「音乐列表 / 网络电台」标题背后的暗色光晕同源——向外按二次高斯型曲线柔和衰减至完全透明，
//! 窗口内部与半透明玻璃区完全挖空（绝不压暗玻璃，吸附时也不污染邻窗亮边，宽度调大也不会被面板边界裁成直角）。

use windows::Win32::Foundation::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use super::app::{App, Pane};
use super::canvas::{Canvas, R};
use super::panels::{bar, frame};
use super::scale;
use super::theme;
use super::window::{self, Surface};

/// 晕染宽度范围（逻辑像素），默认 2px
pub const MIN_WIDTH: u8 = 1;
pub const MAX_WIDTH: u8 = 10;
pub const DEFAULT_WIDTH: u8 = 2;

/// 单个参与晕染合成的圆角外框（屏幕实际像素坐标）
#[derive(Clone, Copy, Debug)]
pub struct HaloFrame {
    pub bounds: R,
    pub r_top: f32,
    pub r_bottom: f32,
    pub opacity: f32,
}

#[derive(Clone, PartialEq, Eq)]
struct ShapeKey {
    /// 各外框相对晕染画布左上角的坐标 + 圆角（×100）+ 不透明度（0..=255）
    rel: Vec<(R, u32, u32, u8)>,
    width: u8,
    scale_key: u32,
}

pub struct HaloWin {
    pub hwnd: HWND,
    surface: Surface,
    canvas: Canvas,
    key: Option<ShapeKey>,
    pos_px: (i32, i32),
    shown: bool,
}

impl Default for HaloWin {
    fn default() -> Self {
        Self::new()
    }
}

impl HaloWin {
    pub fn new() -> Self {
        Self {
            hwnd: HWND::default(),
            surface: Surface::new(1, 1),
            canvas: Canvas::with_scale(1, 1, 1.0),
            key: None,
            pos_px: (i32::MIN, i32::MIN),
            shown: false,
        }
    }

    pub fn hide(&mut self) {
        if self.shown && !self.hwnd.is_invalid() {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
            self.shown = false;
        }
    }

    pub fn close(&mut self) {
        if !self.hwnd.is_invalid() {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
            self.hwnd = HWND::default();
            self.shown = false;
            self.key = None;
        }
    }

    /// 同步晕染窗口的形状、位置与 Z 序（紧贴在 `anchor` 正后方，鼠标穿透）
    pub fn sync(&mut self, anchor: HWND, frames: &[HaloFrame], width_logical: u8) {
        if anchor.is_invalid() || frames.is_empty() {
            self.hide();
            return;
        }
        let sc = scale::get();
        let width_logical = width_logical.clamp(MIN_WIDTH, MAX_WIDTH);
        let border_off = if theme::dark_border() { (sc + 0.25).floor().max(1.0) * 0.65 } else { 0.0 };
        let reach = (width_logical as f32 * 2.4 * sc).max(2.5);
        let pad = (reach + border_off).ceil() as i32 + 3;

        let min_x = frames.iter().map(|f| f.bounds.x).min().unwrap_or(0) - pad;
        let min_y = frames.iter().map(|f| f.bounds.y).min().unwrap_or(0) - pad;
        let max_x = frames.iter().map(|f| f.bounds.right()).max().unwrap_or(0) + pad;
        let max_y = frames.iter().map(|f| f.bounds.bottom()).max().unwrap_or(0) + pad;
        let (pw, ph) = ((max_x - min_x).max(1), (max_y - min_y).max(1));

        let key = ShapeKey {
            rel: frames
                .iter()
                .map(|f| {
                    (
                        R::new(f.bounds.x - min_x, f.bounds.y - min_y, f.bounds.w, f.bounds.h),
                        (f.r_top * 100.0).round() as u32,
                        (f.r_bottom * 100.0).round() as u32,
                        (f.opacity.clamp(0.0, 1.0) * 255.0).round() as u8,
                    )
                })
                .collect(),
            width: width_logical | (u8::from(theme::dark_border()) << 7),
            scale_key: (sc * 1000.0).round() as u32,
        };

        if self.hwnd.is_invalid() {
            let h = window::create_px("", min_x, min_y, pw, ph, false, None);
            if h.is_invalid() {
                return;
            }
            unsafe {
                let ex = GetWindowLongW(h, GWL_EXSTYLE);
                SetWindowLongW(h, GWL_EXSTYLE, ex | (WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW).0 as i32);
            }
            self.hwnd = h;
            self.key = None;
        }

        let redraw = self.key.as_ref() != Some(&key);
        if redraw {
            render_halo_px(&mut self.canvas, pw, ph, (min_x, min_y), frames, reach, border_off, width_logical);
            self.surface.present_at(self.hwnd, &self.canvas, Some((min_x, min_y)));
            self.pos_px = (min_x, min_y);
            self.key = Some(key);
        } else if self.pos_px != (min_x, min_y) {
            unsafe {
                let _ = SetWindowPos(
                    self.hwnd,
                    None,
                    min_x,
                    min_y,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
                );
            }
            self.pos_px = (min_x, min_y);
        }

        self.sync_z_order(anchor);
        if !self.shown {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
            self.shown = true;
        }
    }

    fn sync_z_order(&self, anchor: HWND) {
        if self.hwnd.is_invalid() || anchor.is_invalid() {
            return;
        }
        unsafe {
            let want_top = (GetWindowLongW(anchor, GWL_EXSTYLE) & WS_EX_TOPMOST.0 as i32) != 0;
            let now_top = (GetWindowLongW(self.hwnd, GWL_EXSTYLE) & WS_EX_TOPMOST.0 as i32) != 0;
            if want_top != now_top {
                let _ = SetWindowPos(
                    self.hwnd,
                    Some(if want_top { HWND_TOPMOST } else { HWND_NOTOPMOST }),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
                );
            }
            if GetWindow(anchor, GW_HWNDNEXT).ok() != Some(self.hwnd) {
                let _ = SetWindowPos(
                    self.hwnd,
                    Some(anchor),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
                );
            }
        }
    }
}

impl Drop for HaloWin {
    fn drop(&mut self) {
        self.close();
    }
}

/// 在实际像素画布 `pw × ph`（对应屏幕左上角 `origin`）上渲染柔和圆角晕染：
/// 根部采用与「窗口黑边」一致的纯黑浓度（alpha ≈ 186），无缝衔接黑边后向外柔和化开。
pub fn render_halo_px(
    c: &mut Canvas,
    pw: i32,
    ph: i32,
    origin: (i32, i32),
    frames: &[HaloFrame],
    reach: f32,
    border_off: f32,
    width_logical: u8,
) {
    if c.pw != pw || c.ph != ph || c.scale != 1.0 {
        *c = Canvas::with_scale(pw, ph, 1.0);
    } else {
        c.clear();
    }
    let reach = reach.max(2.0);
    let max_dist = border_off + reach;
    let reach_pad = max_dist.ceil() as i32 + 2;
    // 根部与窗口黑边（DARK_BORDER alpha=172..188 纯黑）同色同浓度衔接，再按幂次曲线平滑晕开
    let peak = 182.0 + 2.5 * (width_logical.clamp(MIN_WIDTH, MAX_WIDTH) as f32);

    // 只遍历各面板外圈附近可能产生光晕的条带区域，跳过大块空白内部以加速重绘
    for y in 0..ph {
        let sy = (origin.1 + y) as f32 + 0.5;
        let active_y = frames.iter().any(|f| {
            let b = f.bounds;
            origin.1 + y >= b.y - reach_pad && origin.1 + y < b.bottom() + reach_pad
        });
        if !active_y {
            continue;
        }
        for x in 0..pw {
            let sx = (origin.0 + x) as f32 + 0.5;
            let mut inside_any = false;
            let mut best_a = 0.0f32;
            let mut near_count = 0u32;

            for f in frames {
                if f.opacity <= 0.005 {
                    continue;
                }
                let b = f.bounds;
                if (origin.0 + x) < b.x - reach_pad
                    || (origin.0 + x) >= b.right() + reach_pad
                    || (origin.1 + y) < b.y - reach_pad
                    || (origin.1 + y) >= b.bottom() + reach_pad
                {
                    continue;
                }
                let d = frame::rounded_sdf(b, sx, sy, f.r_top, f.r_bottom);
                if d <= -0.35 {
                    inside_any = true;
                    break;
                }
                if d < max_dist {
                    if d < 1.8 {
                        near_count += 1;
                    }
                    let edge_in = (d + 0.5).clamp(0.0, 1.0);
                    let d_out = (d - border_off).max(0.0);
                    let u = (d_out / reach).clamp(0.0, 1.0);
                    let falloff = (1.0 - u).powf(1.65);
                    let a = peak * edge_in * falloff * f.opacity;
                    if a > best_a {
                        best_a = a;
                    }
                }
            }
            if inside_any || best_a < 0.5 {
                continue;
            }
            // 两块吸附面板之间的 1px 细缝适度收敛，避免接缝堆积过黑
            if near_count >= 2 {
                best_a *= 0.65;
            }
            let a = best_a.round().clamp(0.0, 255.0) as u8;
            // 纯黑 [0, 0, 0, a]，与窗口黑边颜色完全一致
            c.px[(y * pw + x) as usize] = [0, 0, 0, a];
        }
    }
}

/// 滑块 0..=255 映射到晕染宽度 1..=10 px
pub fn slider_to_width(v: u8) -> u8 {
    let span = (MAX_WIDTH - MIN_WIDTH) as f32;
    MIN_WIDTH + ((v as f32 / 255.0) * span).round() as u8
}

/// 晕染宽度 1..=10 px 映射回滑块 0..=255
pub fn width_to_slider(w: u8) -> u8 {
    let w = w.clamp(MIN_WIDTH, MAX_WIDTH);
    let span = (MAX_WIDTH - MIN_WIDTH) as f32;
    (((w - MIN_WIDTH) as f32 / span) * 255.0).round() as u8
}

impl App {
    /// 同步主界面 / 迷你条及配置窗口的柔和圆角晕染层（与「窗口黑边」开关独立）
    pub fn sync_halo(&mut self) {
        let on = theme::halo() && !self.quitting;
        let width = theme::halo_width();
        let sc = scale::get();

        // 1) 配置窗口的独立晕染层
        if let Some(sw) = self.settings_win.as_mut() {
            if on && !sw.win.hwnd.is_invalid() {
                let (wx, wy) = (scale::to_px(sw.win.pos.0), scale::to_px(sw.win.pos.1));
                let frame_opt = sw.win.canvas.glass.and_then(|g| {
                    (g.opacity > 0.01).then_some(HaloFrame {
                        bounds: R::new(wx + g.bounds.x, wy + g.bounds.y, g.bounds.w, g.bounds.h),
                        r_top: g.radius,
                        r_bottom: g.radius,
                        opacity: g.opacity,
                    })
                });
                match frame_opt {
                    Some(f) => sw.halo.get_or_insert_with(HaloWin::new).sync(sw.win.hwnd, &[f], width),
                    None => if let Some(h) = sw.halo.as_mut() { h.hide(); },
                }
            } else if let Some(h) = sw.halo.as_mut() {
                h.hide();
            }
        }

        // 2) 主界面 / 迷你条的联合晕染层
        if !on || self.away.is_some() {
            if let Some(h) = self.halo.as_mut() {
                h.hide();
            }
            return;
        }

        let mut frames = Vec::with_capacity(5);
        let anchor = if let Some(m) = self.minibar.as_ref() {
            let fade_op = m.fade.map_or(1.0, |a| super::anim::fade_alpha(&a, a.t().max(0.0)));
            if fade_op > 0.01 {
                for (on_strip, p) in [(true, &m.top), (m.strip, &m.bottom)] {
                    if !on_strip {
                        continue;
                    }
                    let (wx, wy) = (scale::to_px(p.pos.0), scale::to_px(p.pos.1));
                    let inner = scale::rect_px(R::new(2, 2, super::minibar::W - 4, super::minibar::H - 4));
                    let r = 3.0 * sc;
                    frames.push(HaloFrame {
                        bounds: R::new(wx + inner.x, wy + inner.y, inner.w, inner.h),
                        r_top: r,
                        r_bottom: r,
                        opacity: fade_op,
                    });
                }
            }
            for (i, (pane, w)) in self.wins.iter().enumerate().skip(1) {
                let closing = w.anim.is_some_and(|a| a.dir == super::anim::Dir::Out);
                if !(m.panes[i] || closing) || self.ui.fade.hidden(*pane) {
                    continue;
                }
                if let Some(f) = pane_halo_frame(w, sc) {
                    frames.push(f);
                }
            }
            // 取 Z 序最靠下的可见窗口做锚点，避免盖到单独打开的附属面板
            self.wins
                .iter()
                .enumerate()
                .skip(1)
                .find(|(i, (_, w))| m.panes[*i] || w.anim.is_some_and(|a| a.dir == super::anim::Dir::Out))
                .map_or(m.top.hwnd, |(_, (_, w))| w.hwnd)
        } else {
            for (i, (pane, w)) in self.wins.iter().enumerate() {
                let closing = w.anim.is_some_and(|a| a.dir == super::anim::Dir::Out);
                if !(self.pane_shown(i) || closing) || !self.paints(*pane) || self.ui.fade.hidden(*pane) {
                    continue;
                }
                if let Some(mut f) = pane_halo_frame(w, sc) {
                    if *pane == Pane::Bar {
                        let _ = bar::H;
                    }
                    frames.push(f);
                    let _ = &mut f;
                }
            }
            self.bar_hwnd()
        };

        if frames.is_empty() || anchor.is_invalid() {
            if let Some(h) = self.halo.as_mut() {
                h.hide();
            }
            return;
        }
        self.halo.get_or_insert_with(HaloWin::new).sync(anchor, &frames, width);
    }
}

fn pane_halo_frame(w: &super::app::Win, sc: f32) -> Option<HaloFrame> {
    let g = w.canvas.glass?;
    if g.opacity <= 0.01 || g.bounds.w <= 0 || g.bounds.h <= 0 {
        return None;
    }
    let (wx, wy) = (scale::to_px(w.pos.0), scale::to_px(w.pos.1));
    let r = g.radius.min(4.0 * sc);
    Some(HaloFrame {
        bounds: R::new(wx + g.bounds.x, wy + g.bounds.y, g.bounds.w, g.bounds.h),
        r_top: r,
        r_bottom: r,
        opacity: g.opacity,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halo_diffuses_softly_around_rounded_corners_and_leaves_interior_clear() {
        let frame = HaloFrame {
            bounds: R::new(10, 10, 100, 60),
            r_top: 4.0,
            r_bottom: 4.0,
            opacity: 1.0,
        };
        let mut c = Canvas::with_scale(1, 1, 1.0);
        render_halo_px(&mut c, 120, 80, (0, 0), &[frame], 4.8, 0.65, 2);
        let a = |x: i32, y: i32| c.px[(y * 120 + x) as usize][3];

        // 窗口内部（含半透明玻璃区）完全透明，绝不压暗玻璃
        assert_eq!(a(50, 40), 0);
        assert_eq!(a(15, 15), 0);

        // 外侧晕染根部紧跟黑边浓度，并向外逐像素平滑衰减至 0
        let a1 = a(9, 40);
        let a2 = a(8, 40);
        let a3 = a(7, 40);
        let a6 = a(4, 40);
        assert!(a1 > 130 && a1 > a2 && a2 > a3 && a3 > 0 && a6 == 0, "expected rich soft falloff, got {a1} > {a2} > {a3} > {a6}");

        // 滑块往返换算准确，默认 2px
        for w in MIN_WIDTH..=MAX_WIDTH {
            assert_eq!(slider_to_width(width_to_slider(w)), w);
        }
    }
}
