// Ловим клики/движение мыши глобально через low-level hook, потому что
// наше окно сидит позади иконок рабочего стола (в WorkerW) — обычные
// оконные сообщения мыши до него просто не доходят, их первым
// перехватывает сам рабочий стол (Progman/SHELLDLL_DefView).
//
// ВАЖНО: хук должен ставиться в потоке, который крутит message loop
// (у нас это main-поток) — иначе система не будет вовремя вызывать
// колбэк, а мышь во всей системе начнёт подлагивать.

use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::Mutex;

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{InvalidateRect, ScreenToClient};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

static WALLPAPER_HWND: AtomicIsize = AtomicIsize::new(0);
static HOOK_HANDLE: AtomicIsize = AtomicIsize::new(0);
/// Последняя точка клика по "пустому" рабочему столу, в координатах
/// клиентской области нашего окна-обоев. WM_PAINT рисует по ней маркер —
/// просто чтобы наглядно подтвердить, что клики реально долетают.
pub static LAST_CLICK: Mutex<Option<(i32, i32)>> = Mutex::new(None);

pub fn set_wallpaper_hwnd(hwnd: HWND) {
    WALLPAPER_HWND.store(hwnd.0 as isize, Ordering::SeqCst);
}

fn wallpaper_hwnd() -> HWND {
    HWND(WALLPAPER_HWND.load(Ordering::SeqCst) as *mut _)
}

/// Ставит глобальный low-level mouse hook. Вызывать из main-потока,
/// до входа в message loop.
pub unsafe fn install() -> Result<()> {
    let hinstance = GetModuleHandleW(None)?;
    let hook = SetWindowsHookExW(WH_MOUSE_LL, Some(low_level_mouse_proc), hinstance, 0)?;
    HOOK_HANDLE.store(hook.0 as isize, Ordering::SeqCst);
    Ok(())
}

pub unsafe fn uninstall() {
    let handle = HOOK_HANDLE.swap(0, Ordering::SeqCst);
    if handle != 0 {
        let _ = UnhookWindowsHookEx(HHOOK(handle as *mut _));
    }
}

unsafe extern "system" fn low_level_mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 && wparam.0 as u32 == WM_LBUTTONDOWN {
        let data = &*(lparam.0 as *const MSLLHOOKSTRUCT);
        let pt = data.pt;

        // Смотрим, что реально находится под курсором. Если там иконка
        // рабочего стола или окно другого приложения — это не наш клик,
        // пропускаем. Если там "пустой" рабочий стол (WorkerW /
        // SHELLDLL_DefView / Progman) — считаем, что кликнули по обоям.
        let hit = WindowFromPoint(pt);
        if is_desktop_window(hit) {
            let hwnd = wallpaper_hwnd();
            if !hwnd.0.is_null() {
                let mut client_pt = pt;
                let _ = ScreenToClient(hwnd, &mut client_pt);

                let mut last = LAST_CLICK.lock().unwrap();
                *last = Some((client_pt.x, client_pt.y));
                drop(last);

                let _ = InvalidateRect(hwnd, None, false);
            }
        }
    }

    // ВСЕГДА передаём событие дальше по цепочке хуков — иначе сломаем
    // ввод мыши для всей системы, не только для себя.
    CallNextHookEx(None, code, wparam, lparam)
}

unsafe fn is_desktop_window(hwnd: HWND) -> bool {
    if hwnd.0.is_null() {
        return false;
    }
    let mut class_name = [0u16; 256];
    let len = GetClassNameW(hwnd, &mut class_name);
    if len == 0 {
        return false;
    }
    let name = String::from_utf16_lossy(&class_name[..len as usize]);
    matches!(name.as_str(), "WorkerW" | "SHELLDLL_DefView" | "Progman")
}