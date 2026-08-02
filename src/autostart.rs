// Автозапуск при входе в систему через штатный ключ реестра
// HKCU\Software\Microsoft\Windows\CurrentVersion\Run — тот же
// документированный способ, что использует обычный легальный софт.
// Он прозрачно виден в Task Manager -> Startup и любом autoruns-подобном
// инструменте — никакого сокрытия, это просто "запусти меня при логине".

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::System::Registry::*;

const RUN_KEY_PATH: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const VALUE_NAME: &str = "RustWallpaper";

/// Прописывает текущий exe (+ путь к видео как аргумент) в автозагрузку
/// текущего пользователя. Идемпотентно — можно звать при каждом запуске.
pub fn enable_autostart(video_path: &str) -> std::result::Result<(), String> {
    let exe_path =
        std::env::current_exe().map_err(|e| format!("не удалось получить путь к exe: {e}"))?;

    // "<exe>" "<video_path>" — в кавычках на случай пробелов в путях.
    let command = format!("\"{}\" \"{}\"", exe_path.display(), video_path);

    unsafe {
        let subkey_wide = to_wide(RUN_KEY_PATH);
        let value_name_wide = to_wide(VALUE_NAME);
        let command_wide = to_wide(&command);

        let mut hkey = HKEY::default();
        let status = RegCreateKeyW(HKEY_CURRENT_USER, PCWSTR(subkey_wide.as_ptr()), &mut hkey);
        if status != ERROR_SUCCESS {
            return Err(format!("RegCreateKeyW: {status:?}"));
        }

        // REG_SZ ждёт сырые байты null-terminated UTF-16 строки.
        let value_bytes: &[u8] =
            std::slice::from_raw_parts(command_wide.as_ptr() as *const u8, command_wide.len() * 2);

        let status = RegSetValueExW(
            hkey,
            PCWSTR(value_name_wide.as_ptr()),
            0,
            REG_SZ,
            Some(value_bytes),
        );
        let _ = RegCloseKey(hkey);

        if status != ERROR_SUCCESS {
            return Err(format!("RegSetValueExW: {status:?}"));
        }
    }

    Ok(())
}

/// Готовит null-terminated UTF-16 строку под сырые WinAPI-вызовы.
fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}