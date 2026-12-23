//! 中文输入法（IME）候选窗与组合框定位：通过系统 `imm32.dll` 设置 `COMPOSITIONFORM` 与 `CANDIDATEFORM`，
//! 解决自绘分层窗口下输入法文字条出现在屏幕左上角的问题（不增加额外 crate 依赖）。

use std::cell::Cell;
use std::sync::OnceLock;

use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{DEFAULT_CHARSET, LOGFONTW};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::core::{PCSTR, s, w};

use super::scale;

pub const WM_IME_STARTCOMPOSITION: u32 = 0x010D;

const CFS_POINT: u32 = 0x0002;
const CFS_EXCLUDE: u32 = 0x0080;

type Himc = isize;
type WinBool = i32;

#[repr(C)]
struct CompositionForm {
    dw_style: u32,
    pt_current_pos: POINT,
    rc_area: RECT,
}

#[repr(C)]
struct CandidateForm {
    dw_index: u32,
    dw_style: u32,
    pt_current_pos: POINT,
    rc_area: RECT,
}

type FnGetContext = unsafe extern "system" fn(HWND) -> Himc;
type FnReleaseContext = unsafe extern "system" fn(HWND, Himc) -> WinBool;
type FnSetCompositionWindow = unsafe extern "system" fn(Himc, *const CompositionForm) -> WinBool;
type FnSetCandidateWindow = unsafe extern "system" fn(Himc, *const CandidateForm) -> WinBool;
type FnSetCompositionFontW = unsafe extern "system" fn(Himc, *const LOGFONTW) -> WinBool;

struct Imm32 {
    get_context: FnGetContext,
    release_context: FnReleaseContext,
    set_composition_window: FnSetCompositionWindow,
    set_candidate_window: FnSetCandidateWindow,
    set_composition_font_w: FnSetCompositionFontW,
}

fn imm32() -> Option<&'static Imm32> {
    static API: OnceLock<Option<Imm32>> = OnceLock::new();
    API.get_or_init(|| unsafe {
        let m = LoadLibraryW(w!("imm32.dll")).ok()?;
        let load = |name: PCSTR| GetProcAddress(m, name);
        Some(Imm32 {
            get_context: std::mem::transmute(load(s!("ImmGetContext"))?),
            release_context: std::mem::transmute(load(s!("ImmReleaseContext"))?),
            set_composition_window: std::mem::transmute(load(s!("ImmSetCompositionWindow"))?),
            set_candidate_window: std::mem::transmute(load(s!("ImmSetCandidateWindow"))?),
            set_composition_font_w: std::mem::transmute(load(s!("ImmSetCompositionFontW"))?),
        })
    })
    .as_ref()
}

thread_local! {
    static IN_SET_POS: Cell<bool> = const { Cell::new(false) };
    static LAST_POS: Cell<(isize, i32, i32, i32)> = const { Cell::new((0, i32::MIN, i32::MIN, 0)) };
}

/// 将输入法组合框与候选框定位到窗口内的逻辑坐标 `(x, y)`（行高 `h`），自动换算为物理像素。
/// - `force = false` 时若 `(hwnd, px, py, ph)` 未变化则直接跳过，避免动画/重绘帧反复跨进程调用 TSF/IMM32。
/// - `force = true` 仅用于 `WM_IME_STARTCOMPOSITION` 开始组合输入时强制同步位置与字体。
pub fn set_pos(hwnd: HWND, logical_x: i32, logical_y: i32, logical_h: i32, force: bool) {
    if hwnd.is_invalid() {
        return;
    }
    let px = scale::to_px(logical_x);
    let py = scale::to_px(logical_y);
    let ph = scale::to_px(logical_h.max(12)).max(12);
    let key = (hwnd.0 as isize, px, py, ph);

    let should_run = IN_SET_POS.with(|in_call| {
        if in_call.get() {
            return false;
        }
        if !force && LAST_POS.with(|c| c.get() == key) {
            return false;
        }
        in_call.set(true);
        true
    });
    if !should_run {
        return;
    }

    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            IN_SET_POS.with(|in_call| in_call.set(false));
        }
    }
    let _guard = Guard;

    let Some(api) = imm32() else { return };
    LAST_POS.with(|c| c.set(key));

    unsafe {
        let himc = (api.get_context)(hwnd);
        if himc == 0 {
            return;
        }
        if force {
            let mut lf = LOGFONTW {
                lfHeight: -scale::to_px(12).max(12),
                lfCharSet: DEFAULT_CHARSET,
                ..Default::default()
            };
            for (dst, ch) in lf.lfFaceName.iter_mut().zip("Microsoft YaHei UI".encode_utf16()) {
                *dst = ch;
            }
            let _ = (api.set_composition_font_w)(himc, &lf);
        }

        let area = RECT { left: px, top: py, right: px + 2, bottom: py + ph };
        let cf = CompositionForm {
            dw_style: CFS_POINT,
            pt_current_pos: POINT { x: px, y: py },
            rc_area: area,
        };
        let _ = (api.set_composition_window)(himc, &cf);

        let cand = CandidateForm {
            dw_index: 0,
            dw_style: CFS_EXCLUDE,
            pt_current_pos: POINT { x: px, y: py + ph },
            rc_area: area,
        };
        let _ = (api.set_candidate_window)(himc, &cand);
        let _ = (api.release_context)(hwnd, himc);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WS_EX_LAYERED, WS_POPUP};

    #[test]
    fn imm32_layout_and_roundtrip() {
        assert_eq!(std::mem::size_of::<CompositionForm>(), 28);
        assert_eq!(std::mem::size_of::<CandidateForm>(), 32);
        let api = imm32().expect("应能成功加载系统 imm32.dll");

        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED,
                w!("STATIC"),
                w!(""),
                WS_POPUP,
                0,
                0,
                320,
                430,
                None,
                None,
                None,
                None,
            )
            .expect("create test hwnd");
            set_pos(hwnd, 220, 410, 13, true);

            let m = LoadLibraryW(w!("imm32.dll")).unwrap();
            type FnGetCompWin = unsafe extern "system" fn(Himc, *mut CompositionForm) -> WinBool;
            let get_comp: FnGetCompWin = std::mem::transmute(GetProcAddress(m, s!("ImmGetCompositionWindow")).unwrap());
            let himc = (api.get_context)(hwnd);
            assert_ne!(himc, 0);
            let mut got = CompositionForm {
                dw_style: 0,
                pt_current_pos: POINT { x: 0, y: 0 },
                rc_area: RECT::default(),
            };
            assert_ne!(get_comp(himc, &mut got), 0);
            assert_eq!(got.dw_style, CFS_POINT);
            assert_eq!(got.pt_current_pos.x, scale::to_px(220));
            assert_eq!(got.pt_current_pos.y, scale::to_px(410));
            let _ = (api.release_context)(hwnd, himc);
            let _ = DestroyWindow(hwnd);
        }
    }
}
