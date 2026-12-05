//! COM 初始化辅助。原生 UI 线程显式初始化为 WinRT STA；工作线程（解码、渲染、扫描）用 MTA。

use std::cell::Cell;

use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::Threading::{AvSetMmThreadCharacteristicsW, GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL};
use windows::core::w;

/// 必须在 UI 线程上创建和释放，并且活得比所有界面 COM / WinRT 对象更久。
pub struct UiApartment(std::marker::PhantomData<std::rc::Rc<()>>);

impl UiApartment {
    pub fn new() -> windows::core::Result<Self> {
        unsafe { windows::Win32::System::WinRT::RoInitialize(windows::Win32::System::WinRT::RO_INIT_SINGLETHREADED)?; }
        Ok(Self(std::marker::PhantomData))
    }
}

impl Drop for UiApartment {
    fn drop(&mut self) {
        unsafe { windows::Win32::System::WinRT::RoUninitialize(); }
    }
}

thread_local! {
    static INITED: Cell<bool> = const { Cell::new(false) };
}

/// 当前线程初始化为 MTA（每线程一次；不要在 UI 线程调用）。
pub fn init_mta() {
    INITED.with(|f| {
        if !f.get() {
            let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            f.set(true);
        }
    });
}

/// 音频渲染线程提升到 MMCSS "Pro Audio"，失败时退回最高线程优先级。
pub fn boost_audio_thread() {
    unsafe {
        let mut idx = 0u32;
        if AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut idx).is_err() {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL);
        }
    }
}
