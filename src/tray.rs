// Иконка в трее — единственный видимый "интерфейс" приложения (само
// окно-обои не в Alt-Tab и не в панели задач, см. main.rs). Правый клик
// открывает системное контекстное меню: сменить видео, включить/
// выключить автозапуск, выйти.

use std::sync::atomic::{AtomicIsize, Ordering};

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Кастомное сообщение, которым Shell_NotifyIconW уведомляет нас о
/// кликах по иконке (клик/правый клик и т.п. приходят в lparam).
pub const WM_TRAY_CALLBACK: u32 = WM_APP + 1;

const TRAY_ICON_ID: u32 = 1;

pub const CMD_CHANGE_VIDEO: u32 = 100;
pub const CMD_TOGGLE_AUTOSTART: u32 = 101;
pub const CMD_EXIT: u32 = 102;

static AUTOSTART_CHECKED: AtomicIsize = AtomicIsize::new(0);

/// Обновляет галочку "Автозапуск" в меню (само меню строится заново
/// при каждом открытии, так что просто запоминаем текущее значение).
pub fn set_autostart_checked(checked: bool) {
    AUTOSTART_CHECKED.store(checked as isize, Ordering::SeqCst);
}

pub unsafe fn install(hwnd: HWND) {
    let mut data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ICON_ID,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: WM_TRAY_CALLBACK,
        hIcon: LoadIconW(None, IDI_APPLICATION).unwrap_or_default(),
        ..Default::default()
    };

    let tip: Vec<u16> = "Rust Wallpaper".encode_utf16().chain(std::iter::once(0)).collect();
    let len = tip.len().min(data.szTip.len());
    data.szTip[..len].copy_from_slice(&tip[..len]);

    let _ = Shell_NotifyIconW(NIM_ADD, &data);
}

pub unsafe fn remove(hwnd: HWND) {
    let data = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ICON_ID,
        ..Default::default()
    };
    let _ = Shell_NotifyIconW(NIM_DELETE, &data);
}

/// Строит и показывает контекстное меню у текущей позиции курсора.
/// Вызывать в ответ на WM_TRAY_CALLBACK с событием правого клика.
pub unsafe fn show_menu(hwnd: HWND) {
    let Ok(menu) = CreatePopupMenu() else { return };

    let _ = AppendMenuW(menu, MF_STRING, CMD_CHANGE_VIDEO as usize, w!("Сменить видео..."));

    let autostart_flags = if AUTOSTART_CHECKED.load(Ordering::SeqCst) != 0 {
        MF_STRING | MF_CHECKED
    } else {
        MF_STRING
    };
    let _ = AppendMenuW(menu, autostart_flags, CMD_TOGGLE_AUTOSTART as usize, w!("Автозапуск"));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(menu, MF_STRING, CMD_EXIT as usize, w!("Выход"));

    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);

    // Без установки окна foreground popup-меню иногда не закрывается
    // кликом мимо — стандартная WinAPI-заморочка для окон без фокуса
    // (а наше окно-обои принципиально WS_EX_NOACTIVATE).
    let _ = SetForegroundWindow(hwnd);
    let _ = TrackPopupMenu(menu, TPM_RIGHTBUTTON, pt.x, pt.y, 0, hwnd, None);
    let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));

    let _ = DestroyMenu(menu);
}