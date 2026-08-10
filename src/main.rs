// MVP: находим/создаём WorkerW и встраиваем в него окно на весь экран.
// Видео декодируется через Media Foundation в отдельном модуле video.rs.
//
// #![windows_subsystem = "windows"] ниже убирает консольное окно (а вместе
// с ним — и eprintln!/println! вывод). Раскомментируй, когда всё уже
// проверено и работает; для отладки удобнее временно держать консоль.
// #![windows_subsystem = "windows"]

use std::sync::OnceLock;

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

mod animation;
mod autostart;
mod character;
mod config;
mod filedialog;
mod hooks;
mod tray;
mod video;
mod zones;

const WALLPAPER_CLASS: PCWSTR = w!("RustWallpaperClass");

/// Путь к файлу с сохранённой позицией персонажа — доступен и из
/// main() (загрузка при старте), и из wnd_proc (сохранение на выходе).
static STATE_PATH: OnceLock<String> = OnceLock::new();

/// Рисует закрашенный эллипс с заданным цветом — маленький helper,
/// чтобы не дублировать CreateSolidBrush/SelectObject/DeleteObject
/// на каждую часть тела персонажа.
unsafe fn draw_filled_ellipse(hdc: HDC, cx: i32, cy: i32, rx: i32, ry: i32, color: COLORREF) {
    let brush = CreateSolidBrush(color);
    let old_brush = SelectObject(hdc, brush);
    let _ = Ellipse(hdc, cx - rx, cy - ry, cx + rx, cy + ry);
    SelectObject(hdc, old_brush);
    let _ = DeleteObject(brush);
}

fn main() -> Result<()> {
    unsafe {
        // Диалогу выбора файла (IFileOpenDialog) нужен COM в STA-режиме
        // на потоке, который его показывает — у нас это главный поток.
        // (Поток декодера видео инициализирует COM отдельно и в другом
        // режиме — MULTITHREADED — это нормально, у каждого потока своя
        // COM-апартаментность.)
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);

        config::init();

        // FindWindowW в windows-rs 0.58 возвращает Result<HWND, Error>,
        // а не голый HWND — Err означает "окно не найдено".
        let progman = FindWindowW(w!("Progman"), None).unwrap_or_default();
        if progman.0.is_null() {
            eprintln!("Не найден Progman — что-то не так с explorer.exe");
            return Ok(());
        }

        // Недокументированное сообщение: заставляет Progman создать
        // WorkerW-окно позади иконок рабочего стола, если его ещё нет.
        let mut _result: usize = 0;
        SendMessageTimeoutW(
            progman,
            0x052C,
            WPARAM(0),
            LPARAM(0),
            SMTO_NORMAL,
            1000,
            Some(&mut _result),
        );

        // Ищем WorkerW: перебираем top-level окна, находим то, у которого
        // есть дочернее SHELLDLL_DefView (это иконки рабочего стола),
        // а сам искомый WorkerW — следующее окно ПОСЛЕ него в Z-порядке.
        let mut worker_w = HWND(std::ptr::null_mut());
        // ВАЖНО: наш коллбэк намеренно возвращает FALSE, когда находит
        // WorkerW, чтобы прервать перебор. windows-rs трактует это как
        // "ошибку" и дёргает GetLastError() (который равен 0, отсюда
        // странный текст "операция успешно завершена") — это ложный
        // сигнал, результат игнорируем.
        let _ = EnumWindows(Some(enum_windows_proc), LPARAM(&mut worker_w as *mut HWND as isize));

        if worker_w.0.is_null() {
            eprintln!("Не удалось найти WorkerW. Возможно поведение изменилось в этой сборке Windows.");
            return Ok(());
        }

        // Регистрируем класс и создаём наше окно-обои.
        let hinstance = GetModuleHandleW(None)?;
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: WALLPAPER_CLASS,
            hbrBackground: HBRUSH((COLOR_WINDOW.0 as usize + 1) as *mut _),
            ..Default::default()
        };
        RegisterClassW(&wc);

        let screen_w = GetSystemMetrics(SM_CXSCREEN);
        let screen_h = GetSystemMetrics(SM_CYSCREEN);

        let hwnd = CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, // не в фокусе, не в Alt-Tab, не в панели задач
            WALLPAPER_CLASS,
            w!("Rust Wallpaper"),
            WS_POPUP | WS_VISIBLE,
            0,
            0,
            screen_w,
            screen_h,
            None,
            None,
            hinstance,
            None,
        )?;

        // Встраиваем наше окно как дочернее в WorkerW — теперь оно
        // рисуется под иконками рабочего стола вместе с ним.
        let _ = SetParent(hwnd, worker_w);

        let _ = ShowWindow(hwnd, SW_SHOW);

        // Сообщаем модулю video, какое окно перерисовывать при новом кадре.
        video::set_wallpaper_hwnd(hwnd);

        // Нет смысла декодировать видео крупнее экрана — просим MF сразу
        // уменьшать при декодировании, экономим и память, и CPU.
        video::set_target_size(screen_w as u32, screen_h as u32);

        // Ставим low-level mouse hook для будущей интерактивности —
        // клики по "пустому" рабочему столу будут долетать сюда.
        hooks::set_wallpaper_hwnd(hwnd);
        if let Err(e) = hooks::install() {
            eprintln!("Не удалось поставить mouse hook: {e:?}");
        }

        // Idle-анимация персонажа отключена — фича временно убрана
        // (вернём её позже, другой реализацией/через TenzaX32).
        // animation::set_wallpaper_hwnd(hwnd);
        // std::thread::spawn(animation::run);

        // Если видео ещё не выбрано (первый запуск, пустой конфиг) —
        // сразу показываем нативный диалог выбора файла.
        let mut cfg = config::get();
        if cfg.video_path.is_none() {
            if let Some(path) = filedialog::pick_video_file() {
                config::update(|c| c.video_path = Some(path));
                cfg = config::get();
            }
        }

        if let Some(path) = cfg.video_path.clone() {
            if cfg.autostart {
                if let Err(e) = autostart::enable_autostart() {
                    eprintln!("Не удалось прописать автозапуск: {e}");
                }
            }
            std::thread::spawn(move || video::run_decode_loop(path));
        } else {
            eprintln!("Видео не выбрано — покажу заливку цветом вместо него.");
        }

        // Трей-иконка — единственный видимый интерфейс приложения.
        // Правый клик по ней открывает меню (сменить видео/автозапуск/выход).
        tray::set_autostart_checked(cfg.autostart);
        tray::install(hwnd);

        // Обычный message loop.
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).into() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    Ok(())
}

unsafe extern "system" fn enum_windows_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let shell_view = FindWindowExW(hwnd, None, w!("SHELLDLL_DefView"), None).unwrap_or_default();
    if !shell_view.0.is_null() {
        // Нашли Progman-подобное окно с иконками. Следующее окно
        // после него — искомый WorkerW.
        let worker_candidate = FindWindowExW(None, hwnd, w!("WorkerW"), None).unwrap_or_default();
        if !worker_candidate.0.is_null() {
            let out_ptr = lparam.0 as *mut HWND;
            *out_ptr = worker_candidate;
            return BOOL(0); // останавливаем перебор — нашли, что искали
        }
    }
    BOOL(1) // продолжаем перебор
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);

            let mut client_rect = RECT::default();
            let _ = GetClientRect(hwnd, &mut client_rect);
            let dest_w = client_rect.right - client_rect.left;
            let dest_h = client_rect.bottom - client_rect.top;

            let frame_guard = video::FRAME.lock().unwrap();
            if let Some(frame) = frame_guard.as_ref() {
                let bmi = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: frame.width as i32,
                        biHeight: -(frame.height as i32), // отрицательная высота = top-down
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..Default::default()
                    },
                    ..Default::default()
                };

                // По умолчанию GDI растягивает ближайшим соседом
                // (BLACKONWHITE) — отсюда "пиксельное месиво" на любом
                // видео с разрешением меньше экрана, независимо от
                // битрейта исходника. HALFTONE даёт нормальную
                // интерполяцию при масштабировании.
                let _ = SetStretchBltMode(hdc, HALFTONE);
                // Обязательный ритуал GDI при включении HALFTONE — без
                // этого вызова возможен сдвиг картинки на пару пикселей.
                let _ = SetBrushOrgEx(hdc, 0, 0, None);

                StretchDIBits(
                    hdc,
                    0,
                    0,
                    dest_w,
                    dest_h,
                    0,
                    0,
                    frame.width as i32,
                    frame.height as i32,
                    Some(frame.pixels.as_ptr() as *const _),
                    &bmi,
                    DIB_RGB_COLORS,
                    SRCCOPY,
                );
            } else {
                drop(frame_guard);
                // Видео ещё ни разу не декодировалось (или не задано) —
                // старая заливка-заглушка вместо чёрного экрана.
                let brush = CreateSolidBrush(COLORREF(0x00332211));
                FillRect(hdc, &ps.rcPaint, brush);
                let _ = DeleteObject(brush);
            }

            // Персонаж временно отключён (уберём/переделаем позже) —
            // сам код остался нетронутым в character.rs/animation.rs,
            // просто не рисуется и не тикает.

            // Кликабельные зоны-виджеты поверх видео: обычная рамка,
            // подсветка — если под курсором (см. hooks::HOVER_ZONE_INDEX).
            let hovered = hooks::HOVER_ZONE_INDEX.load(std::sync::atomic::Ordering::SeqCst);
            SetBkMode(hdc, TRANSPARENT);
            SetTextColor(hdc, COLORREF(0x00FFFFFF));
            for (i, zone) in zones::zones().iter().enumerate() {
                let color = if i as isize == hovered {
                    COLORREF(0x00FFAA44) // подсветка под курсором
                } else {
                    COLORREF(0x00885522)
                };
                let brush = CreateSolidBrush(color);
                let old_brush = SelectObject(hdc, brush);
                let _ = Rectangle(hdc, zone.rect.left, zone.rect.top, zone.rect.right, zone.rect.bottom);
                SelectObject(hdc, old_brush);
                let _ = DeleteObject(brush);

                let mut text_rect = zone.rect;
                let mut label_wide: Vec<u16> = zone.label.encode_utf16().collect();
                DrawTextW(
                    hdc,
                    &mut label_wide,
                    &mut text_rect,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE,
                );
            }

            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_DESTROY => {
            if let Some(path) = STATE_PATH.get() {
                character::save_position(path);
            }
            tray::remove(hwnd);
            hooks::uninstall();
            PostQuitMessage(0);
            LRESULT(0)
        }
        msg if msg == tray::WM_TRAY_CALLBACK => {
            // lparam несёт исходное оконное сообщение от иконки трея
            // (клик, правый клик и т.п.) — нас интересует именно правый.
            let event = lparam.0 as u32;
            if event == WM_RBUTTONUP || event == WM_CONTEXTMENU {
                tray::show_menu(hwnd);
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as u32;
            match id {
                tray::CMD_CHANGE_VIDEO => {
                    if let Some(path) = filedialog::pick_video_file() {
                        config::update(|c| c.video_path = Some(path.clone()));
                        video::set_video_path(path.clone());
                        if config::get().autostart {
                            let _ = autostart::enable_autostart();
                        }
                    }
                }
                tray::CMD_TOGGLE_AUTOSTART => {
                    let mut enabled = false;
                    config::update(|c| {
                        c.autostart = !c.autostart;
                        enabled = c.autostart;
                    });
                    tray::set_autostart_checked(enabled);
                    if enabled {
                        let _ = autostart::enable_autostart();
                    } else {
                        autostart::disable_autostart();
                    }
                }
                tray::CMD_EXIT => {
                    let _ = DestroyWindow(hwnd);
                }
                _ => {}
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}