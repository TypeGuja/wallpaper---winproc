// Отдельный поток idle-анимации: дыхание/моргание, плюс он же двигает
// вперёд автономное поведение персонажа (блуждание/сон — см.
// character::tick) и периодически автосохраняет позицию на диск —
// на случай, если процесс убьют без штатного WM_DESTROY.

use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::InvalidateRect;

use crate::character;

static WALLPAPER_HWND: AtomicIsize = AtomicIsize::new(0);
static STATE_PATH: Mutex<Option<String>> = Mutex::new(None);

const AUTOSAVE_EVERY_N_TICKS: u32 = 50; // при паузе 100мс это ~5 секунд

pub fn set_wallpaper_hwnd(hwnd: HWND) {
    WALLPAPER_HWND.store(hwnd.0 as isize, Ordering::SeqCst);
}

fn wallpaper_hwnd() -> HWND {
    HWND(WALLPAPER_HWND.load(Ordering::SeqCst) as *mut _)
}

/// Путь для автосохранения позиции. Если не задать — автосейв просто
/// не будет срабатывать (не критично, только удобство).
pub fn set_state_path(path: String) {
    *STATE_PATH.lock().unwrap() = Some(path);
}

/// Бесконечный цикл — вызывать из отдельного std::thread::spawn.
pub fn run() {
    let mut t: f32 = 0.0;
    let mut frame: u32 = 0;

    loop {
        t += 0.15;
        frame += 1;

        // Моргание: коротко и редко, а не гладкой синусоидой — иначе
        // выглядит как нервный тик, а не как обычное моргание.
        let blink = frame % 90 < 4; // примерно раз в 9 сек

        character::tick(t.sin(), blink);

        if frame % AUTOSAVE_EVERY_N_TICKS == 0 {
            if let Some(path) = STATE_PATH.lock().unwrap().clone() {
                character::save_position(&path);
            }
        }

        unsafe {
            let hwnd = wallpaper_hwnd();
            if !hwnd.0.is_null() {
                let _ = InvalidateRect(hwnd, None, false);
            }
        }

        std::thread::sleep(Duration::from_millis(100));
    }
}