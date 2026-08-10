// Нативный диалог выбора файла — тот самый Explorer-стиль, автоматически
// выглядящий как в текущей версии Windows: это системный common dialog
// (IFileOpenDialog), а не наша самописная тема, поэтому Win10/11-вид
// достаётся бесплатно.

use windows::core::*;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
use windows::Win32::UI::Shell::*;

/// Показывает диалог выбора видеофайла. None — пользователь нажал
/// "Отмена" или что-то пошло не так на уровне COM.
pub fn pick_video_file() -> Option<String> {
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;

        let filters = [COMDLG_FILTERSPEC {
            pszName: w!("Видео"),
            pszSpec: w!("*.mp4;*.avi;*.mkv;*.wmv;*.mov;*.webm"),
        }];
        let _ = dialog.SetFileTypes(&filters);
        let _ = dialog.SetTitle(w!("Выбери видео для обоев"));

        if dialog.Show(None).is_err() {
            return None; // отмена — это тоже Err в этом API, а не паника
        }

        let item: IShellItem = dialog.GetResult().ok()?;
        let path_pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = path_pwstr.to_string().ok();
        CoTaskMemFree(Some(path_pwstr.0 as *const _));
        path
    }
}
