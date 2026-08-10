// Ловим клики/движение мыши глобально через low-level hook, потому что
// наше окно сидит позади иконок рабочего стола (в WorkerW) — обычные
// оконные сообщения мыши до него просто не доходят, их первым
// перехватывает сам рабочий стол (Progman/SHELLDLL_DefView).
//
// ВАЖНО: хук должен ставиться в потоке, который крутит message loop
// (у нас это main-поток) — иначе система не будет вовремя вызывать
// колбэк, а мышь во всей системе начнёт подлагивать.

use std::sync::atomic::{AtomicIsize, Ordering};

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::{InvalidateRect, ScreenToClient};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::character;
use crate::zones;

static WALLPAPER_HWND: AtomicIsize = AtomicIsize::new(0);
static HOOK_HANDLE: AtomicIsize = AtomicIsize::new(0);

/// Индекс зоны под курсором (для подсветки в WM_PAINT), -1 = нет наведения.
pub static HOVER_ZONE_INDEX: AtomicIsize = AtomicIsize::new(-1);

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
    if code >= 0 {
        let msg = wparam.0 as u32;
        if msg == WM_LBUTTONDOWN || msg == WM_LBUTTONUP || msg == WM_MOUSEMOVE {
            let data = &*(lparam.0 as *const MSLLHOOKSTRUCT);
            let pt = data.pt;
            let hwnd = wallpaper_hwnd();

            if !hwnd.0.is_null() {
                // Пока персонажа тащат, не требуем, чтобы курсор оставался
                // строго над "пустым" рабочим столом — иначе перетаскивание
                // будет обрываться на полпути, стоит на долю секунды
                // проехать над иконкой или чужим окном.
                let dragging = character::is_dragging();
                let hit = WindowFromPoint(pt);

                if dragging || is_desktop_window(hit) {
                    let mut client_pt = pt;
                    let _ = ScreenToClient(hwnd, &mut client_pt);
                    let (cx, cy) = (client_pt.x, client_pt.y);
                    let mut need_redraw = false;

                    match msg {
                        WM_LBUTTONDOWN => {
                            if !character::on_mouse_down(cx, cy) {
                                // Персонажа не задели — обычная логика зон.
                                if let Some(idx) = zones::hit_test(cx, cy) {
                                    zones::execute(&zones::zones()[idx].action);
                                }
                            }
                            need_redraw = true;
                        }
                        WM_LBUTTONUP => {
                            need_redraw = character::on_mouse_up(cx, cy);
                        }
                        WM_MOUSEMOVE => {
                            let char_redraw = character::on_mouse_move(cx, cy);

                            let new_zone = zones::hit_test(cx, cy).map(|i| i as isize).unwrap_or(-1);
                            let old_zone = HOVER_ZONE_INDEX.swap(new_zone, Ordering::SeqCst);

                            need_redraw = char_redraw || old_zone != new_zone;
                        }
                        _ => {}
                    }

                    if need_redraw {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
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