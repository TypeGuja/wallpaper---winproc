// MVP: находим/создаём WorkerW и встраиваем в него окно на весь экран.
// Видео декодируется через Media Foundation в отдельном модуле video.rs.
//
// #![windows_subsystem = "windows"] ниже убирает консольное окно (а вместе
// с ним — и eprintln!/println! вывод). Раскомментируй, когда всё уже
// проверено и работает; для отладки удобнее временно держать консоль.
// #![windows_subsystem = "windows"]

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

mod autostart;
mod hooks;
mod video;

const WALLPAPER_CLASS: PCWSTR = w!("RustWallpaperClass");

fn main() -> Result<()> {
    unsafe {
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

        // Ставим low-level mouse hook для будущей интерактивности —
        // клики по "пустому" рабочему столу будут долетать сюда.
        hooks::set_wallpaper_hwnd(hwnd);
        if let Err(e) = hooks::install() {
            eprintln!("Не удалось поставить mouse hook: {e:?}");
        }

        // MVP: путь к видео берём первым аргументом командной строки.
        // Позже, когда будет трей-иконка / конфиг, заменим на выбор файла.
        match std::env::args().nth(1) {
            Some(path) => {
                if let Err(e) = autostart::enable_autostart(&path) {
                    eprintln!("Не удалось прописать автозапуск: {e}");
                }
                std::thread::spawn(move || video::run_decode_loop(path));
            }
            None => {
                eprintln!(
                    "Не указан путь к видео первым аргументом — покажу заливку цветом вместо него."
                );
            }
        }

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

            // Маркер последнего клика — временная штука для наглядной
            // проверки, что low-level hook реально долетает до нас.
            if let Some((cx, cy)) = *hooks::LAST_CLICK.lock().unwrap() {
                let marker_brush = CreateSolidBrush(COLORREF(0x0000FF00)); // ярко-зелёный
                let old_brush = SelectObject(hdc, marker_brush);
                let _ = Ellipse(hdc, cx - 15, cy - 15, cx + 15, cy + 15);
                SelectObject(hdc, old_brush);
                let _ = DeleteObject(marker_brush);
            }

            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_DESTROY => {
            hooks::uninstall();
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}