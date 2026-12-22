//! 「配置」窗口的控件画法（位置、大小照原版截图逐像素量的）：
//! 一行一个的开关条（右边一个凹进去的勾选框）、灰色方块勾选框、细边框的下拉框和输入框、色块、圆点滑块、凹槽分隔线。
//! 开关条有两种样子（「颜色透明 → 多彩设置项」）：
//! - 多彩（默认，原版的样子）：彩色的“药丸”，两圈暗边、顶上一抹高光，按功能分组上色
//! - 素色：暗底、细边，颜色都从主题推出来，跟着皮肤走

use crate::gui::canvas::{Canvas, R, Rgba};
use crate::gui::text::{self, Font, Hint};
use crate::gui::theme;
use crate::skin::sdf::{S, Shape};

pub const FONT: Font = Font::px(12.0, false);
/// 彩色药丸上的文字
pub const PILL_TEXT: Rgba = Rgba::gray(0x3B);
/// 灰掉的彩色药丸：底色压暗比例（保留柔和暗底，文字改用浅灰以保证清晰可读）
const DIM: f32 = 0.36;

/// 药丸的颜色组（原版按功能分组上色）
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tone {
    Grey,
    Khaki,
    Teal,
    Lavender,
    Pink,
}

impl Tone {
    pub fn rgb(self) -> Rgba {
        match self {
            Tone::Grey => Rgba(0xC8, 0xC8, 0xC8, 255),
            Tone::Khaki => Rgba(0xC8, 0xC8, 0xA8, 255),
            Tone::Teal => Rgba(0xA8, 0xC8, 0xC8, 255),
            Tone::Lavender => Rgba(0xB0, 0xB8, 0xC8, 255),
            Tone::Pink => Rgba(0xC8, 0xB0, 0xC8, 255),
        }
    }
}

fn scale(c: Rgba, k: f32) -> Rgba {
    let f = |v: u8| (v as f32 * k).round().min(255.0) as u8;
    Rgba(f(c.0), f(c.1), f(c.2), c.3)
}

fn white(c: Rgba, t: f32) -> Rgba {
    c.mix(Rgba(255, 255, 255, 255), t)
}

/// 一个像素（画布外的忽略）
fn put(c: &mut Canvas, x: i32, y: i32, col: Rgba, cov: f32) {
    if c.clip_rect().contains(x, y) {
        c.blend(x, y, col, cov);
    }
}

/// 抗锯齿细边框（四个角微圆，高倍缩放下按实际像素平滑绘制，不再出现阶梯方块）
fn ring(c: &mut Canvas, r: R, col: Rgba, corner: f32) {
    let rad = if corner < 0.95 { 1.6 } else { 0.8 };
    c.round_rect(r, rad, None, Some(col));
}

/// 开关条上文字、图标的颜色（dim = 不能改、或关着的）。tone = Some 是多彩的药丸，None 是素色。
/// 禁用状态采用柔和浅灰文字配深灰底，既一眼看出未启用，又能清楚读出上面的字。
pub fn pill_ink(tone: Option<Tone>, dim: bool) -> Rgba {
    match tone {
        Some(t) if dim => scale(t.rgb(), 0.78),
        Some(_) => PILL_TEXT,
        None => theme::g(if dim { 0x96 } else { 0xE0 }),
    }
}

/// 开关条：r 是最外圈（高 21）
pub fn pill(c: &mut Canvas, r: R, tone: Option<Tone>, dim: bool, hot: bool) {
    let Some(tone) = tone else {
        // 素色：外面一圈暗线（挨着的两条共用），里面一圈细边，中间是比面板亮一点的底
        let (edge, fill) = match (dim, hot) {
            (true, _) => (0x4A, 0x2C),
            (false, true) => (0x78, 0x47),
            (false, false) => (0x57, 0x38),
        };
        ring(c, r, theme::g(0x17), 0.4);
        ring(c, r.shrink(1), theme::g(edge), 0.55);
        c.fill(r.shrink(2), theme::g(fill));
        return;
    };
    // 多彩：两圈暗边，里面是底色，顶上几行有一点高光
    ring(c, r, Rgba::gray(0x1E), 0.4);
    ring(c, r.shrink(1), Rgba::gray(0x3D), 0.55);
    ring(c, r.shrink(2), Rgba::gray(0x17), 0.75);
    let f = r.shrink(3);
    let base = if dim { scale(tone.rgb(), DIM) } else { tone.rgb() };
    const HL: [f32; 7] = [0.0, 0.127, 0.109, 0.091, 0.091, 0.073, 0.055];
    for (i, y) in (f.y..f.bottom()).enumerate() {
        let t = if dim { 0.0 } else { HL.get(i).copied().unwrap_or(0.0) };
        c.fill(R::new(f.x, y, f.w, 1), white(base, t));
    }
    // 底色与内圈之间的四个角
    let (x1, y1) = (f.right() - 1, f.bottom() - 1);
    for (x, y) in [(f.x, f.y), (x1, f.y), (f.x, y1), (x1, y1)] {
        put(c, x, y, Rgba::gray(0x17), 0.62);
    }
    if hot && !dim {
        c.fill(f, Rgba(255, 255, 255, 22));
    }
}

/// 开关条上的文字（左边留 8 像素，与其它控件一样在 21 像素高内垂直居中）
pub fn pill_text(c: &mut Canvas, r: R, label: &str, tone: Option<Tone>, dim: bool) {
    c.push_clip(r.shrink(3));
    let y = r.y + (r.h - 16) / 2 + 1;
    c.text(label, FONT, r.x + 8, y, pill_ink(tone, dim), Hint::ClearType);
    c.pop_clip();
}

/// 素色勾选框里勾的颜色：焦点颜色；它与勾选框的底分不清时（比如焦点颜色选了黑色）用文字的颜色
fn tick_ink(bg: Rgba) -> Rgba {
    let f = theme::focus();
    let far = |a: u8, b: u8| (a as i32 - b as i32).abs();
    if far(f.0, bg.0).max(far(f.1, bg.1)).max(far(f.2, bg.2)) >= 0x50 { f } else { theme::g(0xE0) }
}

/// 开关条里的勾选框：在右边，15 × 13，凹进去的样子
pub fn pill_box(c: &mut Canvas, pill: R, tone: Option<Tone>, on: bool, dim: bool) {
    let b = R::new(pill.right() - 23, pill.y + 4, 15, 13);
    let Some(tone) = tone else {
        // 素色：暗格，勾上时里面是焦点颜色的勾
        let bg = theme::g(if dim { 0x24 } else { 0x1E });
        ring(c, b, theme::g(if dim { 0x55 } else if on { 0x84 } else { 0x68 }), 1.0);
        c.fill(b.shrink(1), bg);
        if on {
            check(c, b.x + 2, b.y + 1, if dim { theme::g(0x90) } else { tick_ink(bg) }, false);
        }
        return;
    };
    // 多彩：勾上时更暗、有白色的勾
    let base = if dim { scale(tone.rgb(), DIM) } else { tone.rgb() };
    let edge = scale(base, if on { 0.61 } else { 0.865 });
    ring(c, b, edge, 1.0);
    if on {
        // 左上暗、右下亮
        let i = b.shrink(1);
        for y in i.y..i.bottom() {
            for x in i.x..i.right() {
                let t = ((x - i.x) as f32 / i.w as f32 * 0.5 + (y - i.y) as f32 / i.h as f32) / 1.5;
                put(c, x, y, scale(base, 0.62 + 0.27 * t), 1.0);
            }
        }
        check(c, b.x + 2, b.y + 1, if dim { Rgba::gray(165) } else { Rgba::gray(253) }, !dim);
    } else {
        c.fill(R::new(b.x + 1, b.y + 1, b.w - 2, 1), white(base, 0.16));
        for y in b.y + 2..b.bottom() - 1 {
            put(c, b.x + 1, y, white(base, 0.055), 1.0);
            put(c, b.right() - 2, y, white(base, 0.055), 1.0);
        }
    }
}

/// 勾：11 × 10 的区域里，短边从左下到中间、长边到右上；shadow 时右下有一道暗影
pub fn check(c: &mut Canvas, x: i32, y: i32, col: Rgba, shadow: bool) {
    let s = Shape::of(vec![S::Line(1.6, 5.6, 4.4, 8.4, 2.2), S::Line(4.4, 8.4, 9.6, 1.6, 2.2)]);
    let draw = |c: &mut Canvas, dx: i32, dy: i32, col: Rgba| {
        let (ox, oy, k) = (x + dx, y + dy, c.scale);
        let (fx, fy) = (ox as f32, oy as f32);
        c.shade(R::new(ox - 1, oy - 1, 14, 13), true, |lx, ly| (col, (0.5 - s.d(lx - fx, ly - fy) * k).clamp(0.0, 1.0)));
    };
    if shadow {
        draw(c, 1, 1, Rgba(0x50, 0x54, 0x5B, 200));
    }
    draw(c, 0, 0, col);
}

/// 不在药丸里的勾选框：13 × 12 的灰色方块（勾上时有暗色的勾），右边是文字
pub fn plain_check(c: &mut Canvas, r: R, label: &str, on: bool, hot: bool) {
    plain_check_ex(c, r, label, on, hot, true);
}

/// 同上；不能改时方块和文字都很暗
pub fn plain_check_ex(c: &mut Canvas, r: R, label: &str, on: bool, hot: bool, enabled: bool) {
    let b = R::new(r.x, r.y + (r.h - 12) / 2, 13, 12);
    let fill = if !enabled { 0x48 } else if hot { 0x96 } else { 0x81 };
    c.fill(b, Rgba::gray(fill));
    if on {
        check(c, b.x + 1, b.y, Rgba::gray(if enabled { 0x21 } else { 0x95 }), false);
    }
    let ink = if enabled { 0xE0 } else { 0x8C };
    c.text(label, FONT, b.x + 19, r.y + (r.h - 16) / 2 + 1, theme::g(ink), Hint::ClearType);
}

/// 细边框的框（下拉框、输入框）
fn frame(c: &mut Canvas, r: R, enabled: bool, focused: bool) {
    let col = if focused { 0x96 } else if enabled { 0x62 } else { 0x4C };
    ring(c, r, theme::g(col), 1.0);
}

/// 实心的向下小三角：左上角 (x, y)，宽 w、高 h（物理像素级 SDF 抗锯齿，300% 放大无锯齿）
pub fn tri_down(c: &mut Canvas, x: f32, y: f32, w: f32, h: f32, col: Rgba) {
    let tri = Shape::of(vec![S::Poly(vec![(0.0, 0.0), (w, 0.0), (w * 0.5, h)], 0.15)]);
    let sc = c.scale;
    let bounds = R::new(x.floor() as i32 - 2, y.floor() as i32 - 2, w.ceil() as i32 + 4, h.ceil() as i32 + 4);
    c.shade(bounds, true, |lx, ly| (col, (0.5 - tri.d(lx - x, ly - y) * sc).clamp(0.0, 1.0)));
}

/// 下拉框：左边是当前的选项，右边一个小三角
pub fn dropdown(c: &mut Canvas, r: R, value: &str, enabled: bool, hot: bool) {
    frame(c, r, enabled, hot && enabled);
    let ty = r.y + (r.h - 16) / 2 + 1;
    c.push_clip(R::new(r.x + 1, r.y + 1, r.w - 18, r.h - 2));
    c.text(value, FONT, r.x + 4, ty, theme::g(if enabled { 0xE0 } else { 0x8C }), Hint::ClearType);
    c.pop_clip();
    let (ax, ay) = ((r.right() - 12) as f32, (r.y + r.h / 2 - 2) as f32);
    tri_down(c, ax, ay, 7.0, 4.2, theme::g(if enabled { 0x85 } else { 0x56 }));
}

/// 输入框：有内容时靠左显示，没有时居中显示灰色的提示文字；focused 时有光标
pub fn edit(c: &mut Canvas, r: R, value: &str, hint: &str, enabled: bool, focused: bool) {
    frame(c, r, enabled, focused);
    let ty = r.y + (r.h - 16) / 2 + 1;
    c.push_clip(r.shrink(2));
    if value.is_empty() && !focused {
        let tw = text::measure(hint, FONT).0 as i32;
        c.text(hint, FONT, r.x + (r.w - tw) / 2, ty, theme::g(if enabled { 0x98 } else { 0x7A }), Hint::ClearType);
    } else {
        let tw = text::measure(value, FONT).0 as i32;
        // 文字过长时显示末尾
        let x = (r.x + 4).min(r.right() - 6 - tw);
        c.text(value, FONT, x, ty, theme::g(if enabled { 0xE0 } else { 0x8C }), Hint::ClearType);
        if focused {
            c.fill(R::new(x + tw + 1, r.y + 4, 1, r.h - 8), theme::g(0xE0));
        }
    }
    c.pop_clip();
}

/// 选文件夹的框：像输入框，右边一个「+」
pub fn path_box(c: &mut Canvas, r: R, value: &str, hint: &str, enabled: bool, hot: bool) {
    edit(c, R::new(r.x, r.y, r.w, r.h), value, hint, enabled, false);
    if hot && enabled {
        frame(c, r, true, true);
    }
    let (cx, cy) = (r.right() - 12, r.y + r.h / 2);
    let col = theme::g(if enabled { 0x8F } else { 0x41 });
    c.fill(R::new(cx - 4, cy, 9, 2), col);
    c.fill(R::new(cx, cy - 4, 2, 9), col);
}

/// 一排色块（每格 20 × 15，间距 23 × 18）；cur 那一格打勾，hover 那一格边框亮一点
pub fn swatches(c: &mut Canvas, r: R, colors: &[[u8; 3]], cur: Option<usize>, hover: Option<usize>) {
    for (i, rgb) in colors.iter().enumerate() {
        let cell = R::new(r.x + (i % 16) as i32 * 23, r.y + (i / 16) as i32 * 18, 20, 15);
        let base = Rgba(rgb[0], rgb[1], rgb[2], 255);
        ring(c, cell, Rgba::gray(if hover == Some(i) { 0x9A } else { 0x3D }), 1.0);
        ring(c, cell.shrink(1), scale(base, 0.35), 1.0);
        ring(c, cell.shrink(2), white(base, 0.15), 1.0);
        let f = cell.shrink(3);
        c.vgrad(f, white(base, 0.06), base);
        if cur == Some(i) {
            check(c, cell.x + 5, cell.y + 3, Rgba::gray(253), true);
        }
    }
}

/// 色块区域里的第几格
pub fn swatch_at(r: R, n: usize, x: i32, y: i32) -> Option<usize> {
    if x < r.x || y < r.y {
        return None;
    }
    let (col, row) = ((x - r.x) / 23, (y - r.y) / 18);
    let i = (row * 16 + col) as usize;
    (col < 16 && (x - r.x) % 23 < 20 && (y - r.y) % 18 < 15 && i < n).then_some(i)
}

/// 滑块的轨道（r 是整个滑块的区域）：圆点中心从 left 走到 right
pub fn slider_span(r: R) -> (i32, i32) {
    (r.x + 6, r.right() - 6)
}

/// 圆点滑块：物理像素级 SDF 抗锯齿凹槽与圆点（100% ~ 300% 缩放圆润无锯齿）
pub fn slider(c: &mut Canvas, r: R, v: u8, hot: bool) {
    slider_ex(c, r, v, hot, true);
}

pub fn slider_ex(c: &mut Canvas, r: R, v: u8, hot: bool, enabled: bool) {
    let (l, rr) = slider_span(r);
    let cy = r.y + r.h / 2;
    let k = if enabled { 1.0 } else { 0.45 };
    c.round_rect(
        R::new(l, cy - 2, rr - l, 4),
        2.0,
        Some(Rgba::gray((0x49 as f32 * k).round() as u8)),
        Some(Rgba::gray((0x38 as f32 * k).round() as u8)),
    );
    let kx = l as f32 + (rr - l) as f32 * v as f32 / 255.0;
    let (fx, fy) = (kx + 0.5, cy as f32 + 0.5);
    let sc = c.scale;
    let boost = if hot && enabled { 18.0 } else { 0.0 };
    c.shade(R::new(kx.floor() as i32 - 9, cy - 9, 20, 20), true, |lx, ly| {
        let d = (lx - fx).hypot(ly - fy);
        let cov = ((7.8 - d) * sc).clamp(0.0, 1.0);
        let g = if d < 3.6 {
            0xCE as f32
        } else if d < 5.0 {
            0xCE as f32 - (d - 3.6) * 63.0
        } else {
            (0x75 as f32 - (d - 5.0) * 18.0).max(0x28 as f32)
        };
        let g = (g * k + boost).min(255.0) as u8;
        (Rgba::gray(g), cov)
    });
}

/// 滑块上 x 处对应的值
pub fn slider_value(r: R, x: i32) -> u8 {
    let (l, rr) = slider_span(r);
    (((x - l) as f32 / (rr - l) as f32).clamp(0.0, 1.0) * 255.0).round() as u8
}

/// 凹槽分隔线：中间亮两头柔和渐隐（兼容实色与透明面板模式）
pub fn groove(c: &mut Canvas, r: R, peak: u8) {
    let cy = r.y as f32 + r.h as f32 * 0.5;
    let sc = c.scale;
    let trans = theme::transparent_body();
    c.shade(r, true, |lx, ly| {
        let t = ((lx - r.x as f32) / r.w.max(1) as f32).clamp(0.0, 1.0);
        let h_fade = (t.min(1.0 - t) * 5.0).clamp(0.0, 1.0);
        let dy = (ly - cy).abs();
        let v_cov = ((1.2 - dy) * sc).clamp(0.0, 1.0);
        if trans {
            (Rgba(255, 255, 255, 255), h_fade * v_cov * 0.18)
        } else {
            let col = theme::g(peak);
            (col, h_fade * v_cov)
        }
    });
}
