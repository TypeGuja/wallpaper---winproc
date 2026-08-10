// Конфиг приложения: путь к видео + флаг автозапуска. Формат — простой
// "ключ=значение" построчно в текстовом файле рядом с exe, без внешних
// крейтов на serde — конфиг маленький, не стоит того.

use std::path::PathBuf;
use std::sync::Mutex;

#[derive(Clone)]
pub struct Config {
    pub video_path: Option<String>,
    pub autostart: bool,
}

/// Текущий конфиг в памяти — читают и меняют и main(), и обработчики
/// меню трея (wnd_proc), поэтому общий Mutex, а не просто локальная
/// переменная в main().
pub static CURRENT: Mutex<Config> = Mutex::new(Config { video_path: None, autostart: false });

fn config_path() -> Option<PathBuf> {
    let mut path = std::env::current_exe().ok()?;
    path.set_file_name("wallpaper_config.txt");
    Some(path)
}

/// Загружает конфиг с диска в CURRENT. Вызывать один раз при старте.
pub fn init() {
    let mut cfg = Config { video_path: None, autostart: false };

    if let Some(path) = config_path() {
        if let Ok(content) = std::fs::read_to_string(&path) {
            for line in content.lines() {
                if let Some((key, value)) = line.split_once('=') {
                    match key.trim() {
                        "video_path" => {
                            let v = value.trim();
                            if !v.is_empty() {
                                cfg.video_path = Some(v.to_string());
                            }
                        }
                        "autostart" => cfg.autostart = value.trim() == "1",
                        _ => {}
                    }
                }
            }
        }
    }

    *CURRENT.lock().unwrap() = cfg;
}

/// Копия текущего конфига (для чтения без удержания лока надолго).
pub fn get() -> Config {
    CURRENT.lock().unwrap().clone()
}

/// Меняет конфиг через замыкание и сразу сохраняет на диск.
pub fn update(f: impl FnOnce(&mut Config)) {
    let mut c = CURRENT.lock().unwrap();
    f(&mut c);
    save(&c);
}

fn save(cfg: &Config) {
    let Some(path) = config_path() else { return };
    let content = format!(
        "video_path={}\nautostart={}\n",
        cfg.video_path.as_deref().unwrap_or(""),
        if cfg.autostart { 1 } else { 0 },
    );
    let _ = std::fs::write(path, content);
}
