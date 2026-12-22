//! 「颜色透明」：整体颜色、焦点颜色、边框透明、透明雾化（与原版相同的四项，默认值也与原版相同）。
//!
//! 原版所有界面颜色都从「整体颜色」推出来：面板主体就是整体颜色，文字、悬停、分隔线等
//! 在它的基础上加 / 减一个灰度（暗色主题加、亮色主题减，以最亮的分量是否超过 0x80 区分），
//! 播放条和标题条的半透明玻璃按整体颜色的色相着色。这里按同样的规则推导。

use std::cell::Cell;

use super::canvas::Rgba;

/// 原版默认：整体颜色 #202020、焦点颜色 #FFA040、边框完全透明、不雾化
pub const DEFAULT_BODY: [u8; 3] = [0x20, 0x20, 0x20];
pub const DEFAULT_FOCUS: [u8; 3] = [0xFF, 0xA0, 0x40];

/// 「整体颜色」可选的 48 种（3 行 × 16 列；每行左半是暗色、右半是亮色）
#[rustfmt::skip]
pub const BODY_PRESETS: [[u8; 3]; 48] = [
    [0x00, 0x00, 0x00], [0x20, 0x10, 0x10], [0x20, 0x18, 0x10], [0x20, 0x20, 0x10], [0x10, 0x20, 0x10], [0x10, 0x18, 0x20], [0x10, 0x10, 0x20], [0x20, 0x10, 0x20],
    [0xA0, 0xA0, 0xA0], [0xC0, 0x60, 0x60], [0xC0, 0x90, 0x60], [0xB0, 0xB0, 0x60], [0x70, 0xB0, 0x70], [0x60, 0xA0, 0xB0], [0x70, 0x70, 0xC0], [0xB0, 0x70, 0xB0],
    [0x20, 0x20, 0x20], [0x40, 0x28, 0x28], [0x40, 0x30, 0x20], [0x40, 0x40, 0x20], [0x30, 0x40, 0x30], [0x20, 0x30, 0x40], [0x28, 0x28, 0x40], [0x40, 0x30, 0x40],
    [0xB8, 0xB8, 0xB8], [0xC0, 0x90, 0x90], [0xC0, 0xA0, 0x80], [0xB0, 0xB0, 0x80], [0x88, 0xB8, 0x88], [0x80, 0xB0, 0xB0], [0x98, 0x98, 0xC0], [0xB8, 0x90, 0xB8],
    [0x40, 0x40, 0x40], [0x60, 0x40, 0x40], [0x60, 0x50, 0x40], [0x60, 0x60, 0x40], [0x40, 0x60, 0x40], [0x40, 0x50, 0x60], [0x48, 0x48, 0x60], [0x60, 0x48, 0x60],
    [0xD0, 0xD0, 0xD0], [0xC0, 0xA8, 0xA8], [0xB8, 0xB0, 0xA0], [0xB8, 0xB8, 0xB0], [0xA8, 0xB8, 0xA8], [0xA0, 0xB8, 0xC0], [0xB0, 0xB0, 0xC0], [0xC0, 0xB0, 0xC0],
];

/// 「焦点颜色」可选的 16 种
#[rustfmt::skip]
pub const FOCUS_PRESETS: [[u8; 3]; 16] = [
    [0x00, 0x00, 0x00], [0x60, 0x10, 0x10], [0x60, 0x40, 0x10], [0x60, 0x60, 0x00], [0x10, 0x60, 0x10], [0x10, 0x40, 0x60], [0x10, 0x10, 0x60], [0x50, 0x10, 0x50],
    [0x80, 0x80, 0x80], [0xF0, 0x00, 0x00], [0xF0, 0xA0, 0x40], [0xF0, 0xF0, 0x40], [0x60, 0xE0, 0x60], [0x40, 0xD0, 0xE0], [0x40, 0x60, 0xF0], [0xF0, 0x40, 0xF0],
];

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Theme {
    pub body: [u8; 3],
    pub transparent_body: bool,
    pub focus: [u8; 3],
    /// 边框（播放条、标题条的玻璃）的不透明度 0 ~ 255
    pub border_alpha: u8,
    pub frost: bool,
    /// 玻璃与雾化的通透度 0 ~ 255（越大越清亮透彻）
    pub glass_clarity: u8,
    /// 是否绘制 1 逻辑像素圆角窗口黑边
    pub dark_border: bool,
    /// 是否绘制外围柔和圆角光晕晕染
    pub halo: bool,
    /// 晕染宽度（逻辑像素 1 ~ 10，默认 2）
    pub halo_width: u8,
}

impl Default for Theme {
    fn default() -> Self {
        Theme { body: DEFAULT_BODY, transparent_body: false, focus: DEFAULT_FOCUS, border_alpha: 0, frost: false, glass_clarity: 200, dark_border: false, halo: false, halo_width: 2 }
    }
}

impl Theme {
    pub fn from_settings(s: &crate::config::ThemeSettings) -> Theme {
        Theme {
            body: s.body,
            transparent_body: s.transparent_body,
            focus: s.focus,
            border_alpha: s.border_alpha,
            frost: s.frost,
            glass_clarity: s.glass_clarity,
            dark_border: s.dark_border,
            halo: s.halo,
            halo_width: if s.halo_width == 0 { 2 } else { s.halo_width.clamp(1, 10) },
        }
    }
}

thread_local! {
    static CUR: Cell<Theme> = Cell::new(Theme::default());
}

/// 设置当前主题（界面线程）
pub fn set(t: Theme) {
    CUR.with(|c| c.set(t));
}

pub fn get() -> Theme {
    CUR.with(|c| c.get())
}

fn rgb(c: [u8; 3]) -> Rgba {
    Rgba(c[0], c[1], c[2], 255)
}

/// 面板主体的颜色（整体颜色）
pub fn body() -> Rgba {
    rgb(get().body)
}

/// 焦点颜色（当前播放的行、当前歌词、选中的分页……）
pub fn focus() -> Rgba {
    rgb(get().focus)
}

pub fn border_alpha() -> u8 {
    get().border_alpha
}

pub fn glass_clarity() -> u8 {
    get().glass_clarity
}

pub fn dark_border() -> bool {
    get().dark_border
}

pub fn transparent_body() -> bool {
    get().transparent_body
}

pub fn halo() -> bool {
    get().halo
}

pub fn round_all_corners() -> bool {
    let t = get();
    t.dark_border || t.halo
}

pub fn halo_width() -> u8 {
    let w = get().halo_width;
    if w == 0 { super::halo::DEFAULT_WIDTH } else { w.clamp(super::halo::MIN_WIDTH, super::halo::MAX_WIDTH) }
}

fn max3(c: Rgba) -> u8 {
    c.0.max(c.1).max(c.2)
}

/// 每个分量加上 d（饱和到 0 ~ 255）
fn add(c: Rgba, d: i32) -> Rgba {
    let f = |v: u8| (v as i32 + d).clamp(0, 255) as u8;
    Rgba(f(c.0), f(c.1), f(c.2), c.3)
}

/// 主体颜色是否是亮色（原版以最亮的分量是否达到 0x80 区分；透明面板模式下统一按亮字配半透明玻璃）
pub fn light() -> bool {
    !get().transparent_body && max3(body()) >= 0x80
}

/// 默认主题（主体 #202020）下的灰度 v 在当前主题下的颜色：与主体的差值不变，亮色主题方向相反
pub fn g(v: u8) -> Rgba {
    if get().transparent_body {
        return Rgba::gray(v);
    }
    let d = v as i32 - DEFAULT_BODY[0] as i32;
    add(body(), if light() { -d } else { d })
}

/// 同上，带不透明度
pub fn ga(v: u8, a: u8) -> Rgba {
    g(v).alpha(a)
}

/// 面板主体边缘的亮线：主体与白色 65 : 190 混合
pub fn edge() -> Rgba {
    let b = body();
    let f = |v: u8| (v as u32 + ((255 - v as u32) * 65 + 127) / 255) as u8;
    Rgba(f(b.0), f(b.1), f(b.2), 255)
}

/// 标题条与主体之间的暗线：主体 × 190 / 256
pub fn separator() -> Rgba {
    let b = body();
    let f = |v: u8| ((v as u32 * 190) >> 8) as u8;
    Rgba(f(b.0), f(b.1), f(b.2), 255)
}

/// 玻璃（灰度 v）按主体的色相着色：每个分量减去主体中它与最亮分量的差
pub fn tint(v: u8) -> (u8, u8, u8) {
    let b = body();
    let m = max3(b) as i32;
    let f = |c: u8| (v as i32 - (m - c as i32)).clamp(0, 255) as u8;
    (f(b.0), f(b.1), f(b.2))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 与原版实测的颜色一致（原版在不同整体颜色下的截图）
    #[test]
    fn derived_colors_match_original() {
        let cases: [([u8; 3], Rgba, Rgba, (u8, u8, u8)); 6] = [
            ([0x20, 0x20, 0x20], Rgba(0x59, 0x59, 0x59, 255), Rgba(0x17, 0x17, 0x17, 255), (0xA5, 0xA5, 0xA5)),
            ([0x10, 0x20, 0x40], Rgba(0x4D, 0x59, 0x71, 255), Rgba(0x0B, 0x17, 0x2F, 255), (0x75, 0x85, 0xA5)),
            ([0x80, 0x80, 0x80], Rgba(0xA0, 0xA0, 0xA0, 255), Rgba(0x5F, 0x5F, 0x5F, 255), (0xA5, 0xA5, 0xA5)),
            ([0xD0, 0xB0, 0xB0], Rgba(0xDC, 0xC4, 0xC4, 255), Rgba(0x9A, 0x82, 0x82, 255), (0xA5, 0x85, 0x85)),
            ([0xFF, 0xFF, 0xFF], Rgba(0xFF, 0xFF, 0xFF, 255), Rgba(0xBD, 0xBD, 0xBD, 255), (0xA5, 0xA5, 0xA5)),
            ([0x40, 0x10, 0x10], Rgba(0x71, 0x4D, 0x4D, 255), Rgba(0x2F, 0x0B, 0x0B, 255), (0xA5, 0x75, 0x75)),
        ];
        for (b, e, s, t) in cases {
            set(Theme { body: b, ..Theme::default() });
            assert_eq!((edge(), separator(), tint(0xA5)), (e, s, t), "整体颜色 {b:02x?}");
        }
        // 默认主题下 g() 不改变灰度；亮色主题方向相反
        set(Theme::default());
        assert_eq!(g(200), Rgba::gray(200));
        set(Theme { body: [0xD0, 0xD0, 0xD0], ..Theme::default() });
        assert_eq!(g(200), Rgba::gray(0xD0 - 168));
        set(Theme::default());
    }
}
