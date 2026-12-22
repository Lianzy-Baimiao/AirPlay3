//! 分层窗口（WS_EX_LAYERED + UpdateLayeredWindow 逐像素 alpha），与原版 AIRPLAY_GUI_CLASS 相同的做法。

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use super::canvas::Canvas;
use super::frost::Layer;

pub const CLASS: PCWSTR = w!("AIRPLAY_GUI_CLASS");

pub fn register(wndproc: WNDPROC) {
    unsafe {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS,
            lpfnWndProc: wndproc,
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hIcon: LoadIconW(Some(hinst.into()), PCWSTR(1 as _)).unwrap_or_default(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
    }
}

/// 前台窗口是本程序的
pub fn foreground_is_ours() -> bool {
    unsafe {
        let fg = GetForegroundWindow();
        let mut pid = 0u32;
        GetWindowThreadProcessId(fg, Some(&mut pid));
        pid == windows::Win32::System::Threading::GetCurrentProcessId()
    }
}

/// 创建分层弹出窗口（位置、尺寸是逻辑像素）。`taskbar` 为 true 时出现在任务栏（主窗口），否则为工具窗口。
pub fn create(title: &str, x: i32, y: i32, w: i32, h: i32, taskbar: bool, owner: Option<HWND>) -> HWND {
    use super::scale::to_px;
    create_px(title, to_px(x), to_px(y), to_px(w), to_px(h), taskbar, owner)
}

/// 同 `create`，位置、尺寸是实际像素
pub fn create_px(title: &str, x: i32, y: i32, w: i32, h: i32, taskbar: bool, owner: Option<HWND>) -> HWND {
    let t: Vec<u16> = title.encode_utf16().chain([0]).collect();
    let mut ex = WS_EX_LAYERED;
    if !taskbar {
        ex |= WS_EX_TOOLWINDOW;
    }
    unsafe {
        CreateWindowExW(
            ex,
            CLASS,
            PCWSTR(t.as_ptr()),
            WS_POPUP | WS_MINIMIZEBOX | WS_SYSMENU,
            x,
            y,
            w,
            h,
            owner,
            None,
            GetModuleHandleW(None).ok().map(|h| h.into()),
            None,
        )
        .unwrap_or_default()
    }
}

/// 一块与窗口同尺寸的 DIB，用于 UpdateLayeredWindow
pub struct Surface {
    pub w: i32,
    pub h: i32,
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut [u8; 4],
    frost: Option<Layer>,
    frost_failed: bool,
}

impl Surface {
    pub fn new(w: i32, h: i32) -> Surface {
        unsafe {
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w.max(1),
                    biHeight: -h.max(1),
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let dc = CreateCompatibleDC(None);
            let mut bits = std::ptr::null_mut();
            let bmp = CreateDIBSection(Some(dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0).unwrap_or_default();
            let old = SelectObject(dc, bmp.into());
            Surface { w, h, dc, bmp, old, bits: bits as *mut [u8; 4], frost: None, frost_failed: false }
        }
    }

    /// 把画布内容提交到分层窗口（位置 x, y 是逻辑像素；尺寸为画布的实际像素）
    pub fn present(&mut self, hwnd: HWND, c: &Canvas, x: i32, y: i32) {
        self.present_at(hwnd, c, Some((super::scale::to_px(x), super::scale::to_px(y))));
    }

    /// pos 是实际像素；为 None 时不改变窗口位置（子窗口的位置由调用方用 SetWindowPos 按父窗口坐标设置）
    pub fn present_at(&mut self, hwnd: HWND, c: &Canvas, pos: Option<(i32, i32)>) {
        if self.w != c.pw || self.h != c.ph {
            let mut resized = Surface::new(c.pw, c.ph);
            resized.frost = self.frost.take();
            resized.frost_failed = self.frost_failed;
            *self = resized;
        }
        if self.bits.is_null() {
            return;
        }
        let pixels = unsafe { std::slice::from_raw_parts_mut(self.bits, (self.w * self.h) as usize) };
        pixels.copy_from_slice(&c.px);
        let size = SIZE { cx: self.w, cy: self.h };
        let pt = pos.map(|(x, y)| POINT { x, y });
        if !super::theme::get().frost {
            self.frost = None;
            self.frost_failed = false;
        } else if !self.frost_failed && (c.glass.is_some() || self.frost.is_some()) {
            if let Err(e) = self.present_frost(hwnd, c, size) {
                log::warn!("透明雾化不可用，改用普通透明窗口: {e}");
                self.frost = None;
                self.frost_failed = true;
            } else {
                // 父窗口只提供命中区域（B=0,G=0,R=0,A=1），不叠加额外灰白底色，避免把半透明前景叠画两次。
                for pixel in pixels {
                    *pixel = [0, 0, 0, u8::from(pixel[3] != 0)];
                }
            }
        }
        let _ = update(hwnd, self.dc, size, pt.as_ref());
    }

    fn present_frost(&mut self, hwnd: HWND, c: &Canvas, size: SIZE) -> windows::core::Result<()> {
        let layer = match &mut self.frost {
            Some(layer) => layer,
            None => self.frost.insert(Layer::new(hwnd)?),
        };
        layer.update(c.glass, super::theme::glass_clarity())?;
        update(layer.foreground, self.dc, size, None)
    }
}

fn update(hwnd: HWND, dc: HDC, size: SIZE, pos: Option<&POINT>) -> windows::core::Result<()> {
    let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
    let src = POINT { x: 0, y: 0 };
    unsafe { UpdateLayeredWindow(hwnd, None, pos.map(std::ptr::from_ref), Some(&size), Some(dc), Some(&src), COLORREF(0), Some(&blend), ULW_ALPHA) }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bmp.into());
            let _ = DeleteDC(self.dc);
        }
    }
}
