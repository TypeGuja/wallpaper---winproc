// Кликабельные зоны поверх видео-обоев — по сути "виджеты"-ярлыки:
// прямоугольник на экране + подпись + действие (открыть файл или сайт).
//
// MVP: список захардкожен ниже. Как только это подтвердится рабочим,
// следующий логичный шаг — вынести в конфиг-файл (JSON/TOML), который
// можно редактировать без перекомпиляции.

use std::sync::OnceLock;

use windows::core::*;
use windows::Win32::Foundation::RECT;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

pub enum ZoneAction {
    OpenUrl(&'static str),
    OpenPath(&'static str),
}

pub struct Zone {
    pub rect: RECT,
    pub label: &'static str,
    pub action: ZoneAction,
}

static ZONES: OnceLock<Vec<Zone>> = OnceLock::new();

pub fn zones() -> &'static [Zone] {
    // Демо-зоны убраны. Список сюда будет подгружаться из конфиг-файла —
    // см. обсуждение формата в чате.
    ZONES.get_or_init(Vec::new).as_slice()
}

/// Индекс зоны под точкой (в клиентских координатах окна-обоев), либо
/// None, если точка ни в одну зону не попадает.
pub fn hit_test(x: i32, y: i32) -> Option<usize> {
    zones().iter().position(|z| point_in_rect(x, y, &z.rect))
}

fn point_in_rect(x: i32, y: i32, r: &RECT) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

pub fn execute(action: &ZoneAction) {
    unsafe {
        let target = match action {
            ZoneAction::OpenUrl(url) => HSTRING::from(*url),
            ZoneAction::OpenPath(path) => HSTRING::from(*path),
        };
        // Возвращаемое значение ShellExecuteW — HINSTANCE-подобный код
        // (> 32 значит "успех"), для MVP просто игнорируем ошибку.
        let _ = ShellExecuteW(None, w!("open"), &target, None, None, SW_SHOWNORMAL);
    }
}