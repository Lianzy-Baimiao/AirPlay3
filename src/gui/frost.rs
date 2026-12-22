//! 「透明雾化」只覆盖玻璃。整窗 ACCENT_ENABLE_BLURBEHIND 连 alpha=0 的吸附边距也会模糊。

use windows::System::{DispatcherQueue, DispatcherQueueController};
use windows::UI::Color;
use windows::UI::Composition::{CompositionColorBrush, CompositionRoundedRectangleGeometry, Compositor, Desktop::DesktopWindowTarget, SpriteVisual};
use windows::Win32::Foundation::{E_NOTIMPL, HMODULE, HWND};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_HOSTBACKDROPBRUSH, DwmSetWindowAttribute};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::Win32::System::WinRT::{Composition::ICompositorDesktopInterop, DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT, DispatcherQueueOptions};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HRESULT, Interface, Owned, Result, s, w};
use windows_numerics::{Vector2, Vector3};

use super::canvas::Glass;

/// 与主线程的消息循环共用队列。旧版 Win10 没有这个入口，仍能启动并绘制普通半透明窗口。
pub(super) fn init_queue() -> Option<(DispatcherQueueController, Owned<HMODULE>)> {
    if DispatcherQueue::GetForCurrentThread().is_ok() {
        return None;
    }
    type CreateQueue = unsafe extern "system" fn(DispatcherQueueOptions, *mut *mut std::ffi::c_void) -> HRESULT;
    unsafe {
        let module = Owned::new(LoadLibraryExW(w!("CoreMessaging.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?);
        let proc = GetProcAddress(*module, s!("CreateDispatcherQueueController"))?;
        let create: CreateQueue = std::mem::transmute(proc);
        let options = DispatcherQueueOptions {
            dwSize: size_of::<DispatcherQueueOptions>() as u32,
            threadType: DQTYPE_THREAD_CURRENT,
            apartmentType: DQTAT_COM_NONE,
        };
        let mut controller = std::ptr::null_mut();
        if create(options, &mut controller).is_err() || controller.is_null() {
            return None;
        }
        Some((DispatcherQueueController::from_raw(controller), module))
    }
}

fn set_backdrop(hwnd: HWND, on: bool) -> Result<()> {
    let enabled = i32::from(on);
    unsafe {
        if DwmSetWindowAttribute(hwnd, DWMWA_USE_HOSTBACKDROPBRUSH, (&enabled as *const i32).cast(), size_of::<i32>() as u32).is_ok() {
            return Ok(());
        }
        // Win10 用 WCA_ACCENT_POLICY (19) 的 ACCENT_ENABLE_HOSTBACKDROP (5)。
        #[repr(C)]
        struct CompositionData {
            attrib: u32,
            data: *mut u32,
            size: usize,
        }
        type SetAttribute = unsafe extern "system" fn(HWND, *mut CompositionData) -> i32;
        let user32 = GetModuleHandleW(w!("user32.dll"))?;
        let proc = GetProcAddress(user32, s!("SetWindowCompositionAttribute")).ok_or(E_NOTIMPL)?;
        let set: SetAttribute = std::mem::transmute(proc);
        let mut policy = [if on { 5u32 } else { 0 }, 0, 0, 0];
        let mut data = CompositionData { attrib: 19, data: policy.as_mut_ptr(), size: size_of_val(&policy) };
        if set(hwnd, &mut data) == 0 {
            return Err(E_NOTIMPL.into());
        }
    }
    Ok(())
}

/// 合成层在父窗口位图之上，前景用鼠标穿透的子窗口显示，随父窗口一起移动、隐藏。
pub(super) struct Layer {
    parent: HWND,
    pub foreground: HWND,
    target: DesktopWindowTarget,
    sprite: SpriteVisual,
    tint_brush: CompositionColorBrush,
    geometry: CompositionRoundedRectangleGeometry,
    last: Option<(Glass, u8)>,
}

impl Layer {
    pub fn new(parent: HWND) -> Result<Self> {
        DispatcherQueue::GetForCurrentThread()?;
        let compositor = Compositor::new()?;
        let interop: ICompositorDesktopInterop = compositor.cast()?;
        let sprite = compositor.CreateSpriteVisual()?;
        let geometry = compositor.CreateRoundedRectangleGeometry()?;
        sprite.SetBrush(&compositor.CreateHostBackdropBrush()?)?;
        sprite.SetClip(&compositor.CreateGeometricClipWithGeometry(&geometry)?)?;
        let tint = compositor.CreateSpriteVisual()?;
        let tint_brush = compositor.CreateColorBrushWithColor(Color { A: 0, R: 0, G: 0, B: 0 })?;
        tint.SetBrush(&tint_brush)?;
        tint.SetRelativeSizeAdjustment(Vector2::new(1.0, 1.0))?;
        sprite.Children()?.InsertAtTop(&tint)?;
        let target = unsafe { interop.CreateDesktopWindowTarget(parent, false)? };
        let foreground = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT, w!("STATIC"), w!(""), WS_CHILD | WS_DISABLED,
                0, 0, 0, 0, Some(parent), None, None, None,
            )?
        };
        let layer = Self { parent, foreground, target, sprite, tint_brush, geometry, last: None };
        set_backdrop(parent, true)?;
        layer.target.SetRoot(&layer.sprite)?;
        unsafe {
            let _ = ShowWindow(foreground, SW_SHOWNOACTIVATE);
        }
        Ok(layer)
    }

    pub fn update(&mut self, glass: Option<Glass>, clarity: u8) -> Result<()> {
        let state = glass.map(|g| (g, clarity));
        if state == self.last {
            return Ok(());
        }
        let t = clarity as f32 / 255.0;
        // 通透度高时完全去掉黑底遮罩并减弱磨砂层不透明度，恢复像原版一样清亮通透的玻璃感；往左拉则变浓变稳
        let dark_a = ((1.0 - t / 0.6).clamp(0.0, 1.0) * 44.0).round() as u8;
        self.tint_brush.SetColor(Color { A: dark_a, R: 0, G: 0, B: 0 })?;
        let frost_k = 1.0 - 0.92 * t;
        if let Some(g) = glass {
            let r = g.bounds;
            self.sprite.SetOffset(Vector3::new(r.x as f32, r.y as f32, 0.0))?;
            // 裁剪路径按整个框取圆角，标题栏在主体开始处截断，下边仍为直线。
            self.geometry.SetSize(Vector2::new(r.w as f32, r.h as f32))?;
            self.geometry.SetCornerRadius(Vector2::new(g.radius, g.radius))?;
            self.sprite.SetSize(Vector2::new(r.w as f32, g.height as f32))?;
        }
        self.sprite.SetOpacity(glass.map_or(0.0, |g| (g.opacity * frost_k).clamp(0.0, 1.0)))?;
        self.last = state;
        Ok(())
    }
}

impl Drop for Layer {
    fn drop(&mut self) {
        let _ = self.target.Close();
        unsafe {
            if IsChild(self.parent, self.foreground).as_bool() {
                let _ = set_backdrop(self.parent, false);
                let _ = DestroyWindow(self.foreground);
            }
        }
    }
}
