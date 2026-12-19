//! 任务栏窗口缩略图下方的播放按钮；在 TaskbarButtonCreated 后注册。

use windows::Win32::Foundation::{E_OUTOFMEMORY, HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS, DeleteObject, HBITMAP,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Shell::{
    ITaskbarList3, THB_FLAGS, THB_ICON, THB_TOOLTIP, THBF_DISABLED, THBF_ENABLED, THBN_CLICKED,
    THUMBBUTTON, TaskbarList,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconIndirect, DestroyIcon, GetSystemMetrics, HICON, ICONINFO, RegisterWindowMessageW,
    IsChild, IsWindow, SM_CXICON, SM_CYICON,
};
use windows::core::{Error, Result, w};

use super::canvas::{Canvas, Rgba};
use crate::controller::Command;
use crate::skin::{Cell, icons};

const PREV: u16 = 0xA310;
const PLAY_PAUSE: u16 = 0xA311;
const NEXT: u16 = 0xA312;

/// 此通知也会在任务栏重建、隐藏的主窗口重新获得任务栏入口后发来。
pub fn taskbar_button_created_msg() -> u32 {
    static MESSAGE: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *MESSAGE.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarButtonCreated")) })
}

/// 仅解码缩略图工具栏的 WM_COMMAND，避免把菜单或其它窗口控件的命令当作播放操作。
pub fn command(hwnd: HWND, wp: WPARAM, lp: LPARAM) -> Option<Command> {
    // ThumbBarAddButtons 只约定了 wParam 的高低字；兼容附带窗口句柄的通知。
    if (wp.0 >> 16) as u16 != THBN_CLICKED as u16 {
        return None;
    }
    if lp.0 != 0 {
        let source = HWND(lp.0 as _);
        if !unsafe { IsWindow(Some(source)).as_bool() } || unsafe { IsChild(hwnd, source).as_bool() } {
            return None;
        }
    }
    match wp.0 as u16 {
        PREV => Some(Command::Prev),
        PLAY_PAUSE => Some(Command::PlayPause),
        NEXT => Some(Command::Next),
        _ => None,
    }
}

struct Bitmap(HBITMAP);

impl Drop for Bitmap {
    fn drop(&mut self) {
        unsafe { let _ = DeleteObject(self.0.into()); }
    }
}

struct Icon(HICON);

impl Drop for Icon {
    fn drop(&mut self) {
        unsafe { let _ = DestroyIcon(self.0); }
    }
}

/// THUMBBUTTON 使用系统标准图标尺寸，按显示器 DPI 绘制，不使用迷你工具条的小图标尺寸。
fn icon_size(hwnd: HWND) -> (i32, i32) {
    unsafe {
        let dpi = GetDpiForWindow(hwnd);
        let size = |index| {
            let pixels = if dpi == 0 { GetSystemMetrics(index) } else { GetSystemMetricsForDpi(index, dpi) };
            pixels.max(1)
        };
        (size(SM_CXICON), size(SM_CYICON))
    }
}

fn icon_pixels(cell: Cell, (w, h): (i32, i32)) -> Vec<[u8; 4]> {
    let side = w.min(h);
    // 大号图形的 32 格四边各裁 2 个逻辑像素，减少留白；按目标 DPI 直接重绘，避免拉伸小位图。
    let mut canvas = Canvas::with_scale(28, 28, side as f32 / 28.0);
    // 保留皮肤矢量图的暗描边，亮白主体在深色任务栏上醒目，描边保证浅色背景上也能辨认。
    canvas.icon(cell, -2, -2, Rgba::gray(255));
    let mut pixels = vec![[0; 4]; (w * h) as usize];
    let (left, top) = ((w - side) / 2, (h - side) / 2);
    for row in 0..side as usize {
        let dest = (top as usize + row) * w as usize + left as usize;
        let src = row * side as usize;
        pixels[dest..dest + side as usize].copy_from_slice(&canvas.px[src..src + side as usize]);
    }
    pixels
}

impl Icon {
    fn new(cell: Cell, size @ (w, h): (i32, i32)) -> Result<Self> {
        let pixels = icon_pixels(cell, size);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            let mut bits = std::ptr::null_mut();
            let color = Bitmap(CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0)?);
            if bits.is_null() {
                return Err(Error::from_hresult(E_OUTOFMEMORY));
            }
            std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits.cast::<[u8; 4]>(), pixels.len());
            // Alpha 图标仍需提供 1 位掩码；全零让 32 位颜色图的 alpha 决定透明度。
            let mask_bits = vec![0u8; (((w + 15) / 16) * 2 * h) as usize];
            let mask = CreateBitmap(w, h, 1, 1, Some(mask_bits.as_ptr().cast()));
            if mask.is_invalid() {
                return Err(Error::from_hresult(E_OUTOFMEMORY));
            }
            let mask = Bitmap(mask);
            let icon = CreateIconIndirect(&ICONINFO {
                fIcon: true.into(),
                hbmColor: color.0,
                hbmMask: mask.0,
                ..Default::default()
            })?;
            // CreateIconIndirect 已复制图像，临时位图在这里释放。
            Ok(Self(icon))
        }
    }
}

struct Icons {
    handles: [Icon; 4],
    size: (i32, i32),
}

impl Icons {
    fn new(size: (i32, i32)) -> Result<Self> {
        Ok(Self {
            handles: [
                Icon::new(icons::BIG_PREV, size)?,
                Icon::new(icons::BIG_PLAY, size)?,
                Icon::new(icons::BIG_PAUSE, size)?,
                Icon::new(icons::BIG_NEXT, size)?,
            ],
            size,
        })
    }

    fn raw(&self) -> [HICON; 4] {
        self.handles.each_ref().map(|icon| icon.0)
    }
}

fn buttons(icons: [HICON; 4], playing: bool, available: bool) -> [THUMBBUTTON; 3] {
    let defs = [
        (PREV, icons[0], "上一首"),
        (PLAY_PAUSE, icons[if playing { 2 } else { 1 }], if playing { "暂停" } else { "播放" }),
        (NEXT, icons[3], "下一首"),
    ];
    defs.map(|(id, icon, tip)| {
        let mut button = THUMBBUTTON {
            dwMask: THB_ICON | THB_TOOLTIP | THB_FLAGS,
            iId: id.into(),
            hIcon: icon,
            dwFlags: if available { THBF_ENABLED } else { THBF_DISABLED },
            ..Default::default()
        };
        for (dest, code) in button.szTip.iter_mut().take(259).zip(tip.encode_utf16()) {
            *dest = code;
        }
        button
    })
}

pub struct Thumbbar {
    taskbar: ITaskbarList3,
    hwnd: HWND,
    icons: Icons,
    state: (bool, bool),
}

impl Thumbbar {
    /// 调用线程须已初始化 COM；每次 TaskbarButtonCreated 后创建一次。
    pub fn new(hwnd: HWND, playing: bool, available: bool) -> Result<Self> {
        let taskbar: ITaskbarList3 = unsafe { CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER)? };
        unsafe { taskbar.HrInit()?; }
        let icons = Icons::new(icon_size(hwnd))?;
        unsafe { taskbar.ThumbBarAddButtons(hwnd, &buttons(icons.raw(), playing, available))?; }
        Ok(Self { taskbar, hwnd, icons, state: (playing, available) })
    }

    /// 播放状态或显示器 DPI 改变时才更新。失败时保留旧状态，下一次可重试。
    pub fn update(&mut self, playing: bool, available: bool) -> Result<()> {
        let size = icon_size(self.hwnd);
        if self.state == (playing, available) && self.icons.size == size {
            return Ok(());
        }
        let replacement = if self.icons.size != size { Some(Icons::new(size)?) } else { None };
        let icons = replacement.as_ref().unwrap_or(&self.icons);
        unsafe { self.taskbar.ThumbBarUpdateButtons(self.hwnd, &buttons(icons.raw(), playing, available))?; }
        if let Some(icons) = replacement {
            self.icons = icons;
        }
        self.state = (playing, available);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn click(id: u16) -> WPARAM {
        WPARAM(((THBN_CLICKED as usize) << 16) | id as usize)
    }

    #[test]
    fn accepts_only_our_thumbnail_button_clicks() {
        let command = |wp, lp| super::command(HWND::default(), wp, lp);
        assert!(matches!(command(click(PREV), LPARAM(0)), Some(Command::Prev)));
        assert!(matches!(command(click(PLAY_PAUSE), LPARAM(0)), Some(Command::PlayPause)));
        assert!(matches!(command(click(NEXT), LPARAM(0)), Some(Command::Next)));
        assert!(command(click(PREV - 1), LPARAM(0)).is_none());
        assert!(command(click(NEXT + 1), LPARAM(0)).is_none());
        // 普通菜单、键盘快捷键和子窗口的通知即使 ID 相同也不能执行播放操作。
        assert!(command(WPARAM(PLAY_PAUSE as usize), LPARAM(0)).is_none());
        assert!(command(WPARAM((1 << 16) | PLAY_PAUSE as usize), LPARAM(0)).is_none());
        assert!(command(click(PLAY_PAUSE), LPARAM(123)).is_none());
    }

    #[test]
    fn playback_changes_the_action_hint_without_changing_navigation() {
        let icons = [HICON(1 as _), HICON(2 as _), HICON(3 as _), HICON(4 as _)];
        let paused = buttons(icons, false, true);
        let playing = buttons(icons, true, true);
        assert_eq!(paused[0], playing[0]);
        assert_eq!(paused[2], playing[2]);
        assert_ne!(paused[1].hIcon, playing[1].hIcon);
        let tip = |button: &THUMBBUTTON| String::from_utf16_lossy(&button.szTip[..button.szTip.iter().position(|&v| v == 0).unwrap()]);
        assert_eq!(tip(&paused[1]), "播放");
        assert_eq!(tip(&playing[1]), "暂停");
        for button in [paused[1], playing[1]] {
            assert!(matches!(command(HWND::default(), click(button.iId as u16), LPARAM(0)), Some(Command::PlayPause)));
        }
        let empty = buttons(icons, false, false);
        assert!(empty.iter().all(|b| b.dwFlags.contains(THBF_DISABLED)));
        assert!(paused.iter().all(|b| !b.dwFlags.contains(THBF_DISABLED)));
    }

    #[test]
    fn icons_keep_transparency_when_scaled_for_the_system() {
        for size @ (w, h) in [(16, 16), (32, 32), (40, 40), (48, 48), (64, 64), (40, 48)] {
            for cell in [icons::BIG_PREV, icons::BIG_PLAY, icons::BIG_PAUSE, icons::BIG_NEXT] {
                let pixels = icon_pixels(cell, size);
                assert_eq!(pixels.len(), (w * h) as usize);
                assert!(pixels.iter().any(|p| p[3] > 0));
                assert!(pixels.iter().any(|p| p[3] == 0));
                assert!(pixels.iter().all(|p| p[..3].iter().all(|&v| v <= p[3])));
            }
        }
    }
}
