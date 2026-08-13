// Декодирование видео через Media Foundation и раздача готовых кадров
// в общий буфер, который читает WM_PAINT в main.rs.
//
// Работает в отдельном потоке (run_decode_loop), никогда не трогает
// напрямую окно, кроме InvalidateRect — сам рендер остаётся в UI-потоке.

use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::*;

/// Декодированный кадр в формате BGRA, построчно сверху вниз (top-down) —
/// в таком виде его можно напрямую скормить StretchDIBits.
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>, // BGRA, width * height * 4 байт
}

pub static FRAME: Mutex<Option<Frame>> = Mutex::new(None);

// Текущий путь к видео — можно менять на лету через set_video_path()
// (например, из меню трея), не перезапуская процесс.
static CURRENT_PATH: Mutex<String> = Mutex::new(String::new());
static RESTART_REQUESTED: AtomicBool = AtomicBool::new(false);

// Разрешение, в котором просим MF декодировать (обычно = разрешению
// экрана). (0, 0) = декодировать в нативном разрешении файла как есть.
// Смысл: нет причин тратить память и CPU на пиксели видео, которые
// всё равно крупнее, чем то, что физически поместится на экран.
static TARGET_SIZE: Mutex<(u32, u32)> = Mutex::new((0, 0));

pub fn set_target_size(width: u32, height: u32) {
    *TARGET_SIZE.lock().unwrap() = (width, height);
}

/// Меняет видео на лету. Активное декодирование прервётся и откроет
/// новый файл в течение примерно одного ReadSample-цикла (доли секунды),
/// не дожидаясь конца текущего ролика.
pub fn set_video_path(path: String) {
    *CURRENT_PATH.lock().unwrap() = path;
    RESTART_REQUESTED.store(true, Ordering::SeqCst);
}

// HWND окна-обоев, чтобы дёргать InvalidateRect из потока декодера.
// Храним как isize: сам HWND — это просто хэндл (число), гонять его
// между потоками безопасно, а тип-обёртка в windows-rs не Send/Sync
// просто из осторожности компилятора.
static WALLPAPER_HWND: AtomicIsize = AtomicIsize::new(0);

pub fn set_wallpaper_hwnd(hwnd: HWND) {
    WALLPAPER_HWND.store(hwnd.0 as isize, Ordering::SeqCst);
}

fn wallpaper_hwnd() -> HWND {
    HWND(WALLPAPER_HWND.load(Ordering::SeqCst) as *mut _)
}

/// Бесконечный цикл: открыть текущее видео (CURRENT_PATH), прогнать до
/// конца или до запроса смены файла, открыть заново. Вызывать из
/// std::thread::spawn — функция никогда не возвращается в штатном режиме.
pub fn run_decode_loop(initial_path: String) {
    *CURRENT_PATH.lock().unwrap() = initial_path;

    unsafe {
        if let Err(e) = CoInitializeEx(None, COINIT_MULTITHREADED).ok() {
            eprintln!("CoInitializeEx: {e:?}");
            return;
        }
        if let Err(e) = MFStartup(MF_VERSION, MFSTARTUP_FULL) {
            eprintln!("MFStartup: {e:?}");
            return;
        }

        loop {
            let path = CURRENT_PATH.lock().unwrap().clone();
            if path.is_empty() {
                std::thread::sleep(Duration::from_millis(200));
                continue;
            }

            RESTART_REQUESTED.store(false, Ordering::SeqCst);
            if let Err(e) = decode_once(&path) {
                eprintln!("Ошибка декодирования видео: {e:?}");
                // Не спамим CPU, если файл битый/недоступен.
                std::thread::sleep(Duration::from_secs(2));
            }
            // decode_once возвращается по достижении конца потока или
            // по запросу смены файла — открываем источник заново, читая
            // актуальный CURRENT_PATH на следующем витке.
        }
    }
}

unsafe fn decode_once(path: &str) -> Result<()> {
    // В этой версии windows-rs .0 у MF_SOURCE_READER_FIRST_VIDEO_STREAM
    // оказался i32, а методы ждут u32 — кастуем один раз.
    let stream_index = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

    let wide_path: HSTRING = path.into();

    // ВАЖНО: без этого атрибута MF не разрешает себе конвертировать
    // видео из "родного" формата (для H.264/mp4 это обычно YUV/NV12)
    // в запрошенный ниже RGB32 — SetCurrentMediaType на RGB32 просто
    // падает с ошибкой почти для любого реального видеофайла, и
    // декодер вечно крутится в цикле "ошибка -> заглушка -> повтор".
    let mut attributes: Option<IMFAttributes> = None;
    MFCreateAttributes(&mut attributes, 1)?;
    let attributes = attributes.ok_or_else(|| Error::from(E_FAIL))?;
    attributes.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;

    let reader: IMFSourceReader = MFCreateSourceReaderFromURL(&wide_path, &attributes)?;

    // Просим MF отдавать кадры сразу в RGB32 (по факту BGRA в памяти),
    // чтобы самим не возиться с YUV-конвертацией.
    let output_type: IMFMediaType = MFCreateMediaType()?;
    output_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
    output_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;

    // Если видео крупнее экрана — просим MF уменьшить его прямо при
    // декодировании (это делает встроенный video processor MFT, раз
    // MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING включён выше). Меньше
    // пикселей на кадр = меньше памяти на буфер и меньше работы CPU
    // на копирование/растяжение при каждой отрисовке.
    let target = *TARGET_SIZE.lock().unwrap();
    if target.0 > 0 && target.1 > 0 {
        let packed = ((target.0 as u64) << 32) | target.1 as u64;
        let _ = output_type.SetUINT64(&MF_MT_FRAME_SIZE, packed);
    }

    reader.SetCurrentMediaType(stream_index, None, &output_type)?;

    let actual_type = reader.GetCurrentMediaType(stream_index)?;
    let (width, height) = get_frame_size(&actual_type)?;

    // Точка отсчёта для пейсинга кадров — см. пояснение ниже.
    let mut frame_deadline = std::time::Instant::now();

    loop {
        let mut flags: u32 = 0;
        let mut timestamp: i64 = 0;
        let mut sample: Option<IMFSample> = None;

        reader.ReadSample(
            stream_index,
            0,
            None,
            Some(&mut flags),
            Some(&mut timestamp),
            Some(&mut sample),
        )?;

        if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
            return Ok(()); // конец файла — вызывающий откроет источник заново
        }

        if RESTART_REQUESTED.load(Ordering::SeqCst) {
            return Ok(()); // сменили видео из трея — тоже выходим на переоткрытие
        }

        let Some(sample) = sample else { continue };

        // Реальная длительность этого кадра из самого видео (в 100-нс
        // единицах), а не фиксированные "примерно 30fps". Это важно:
        // если декодирование конкретного кадра (например, из-за более
        // высокого битрейта у короткого ролика) само по себе занимает
        // заметное время, фиксированная пауза ПОВЕРХ него растягивает
        // реальный интервал между кадрами — видео идёт медленнее, чем
        // снято. Здесь же считаем целевой момент показа СЛЕДУЮЩЕГО кадра
        // от времени показа предыдущего и спим только остаток — если
        // декодирование и так съело весь бюджет времени, просто не спим
        // вообще, не накапливая отставание.
        let duration_100ns = sample.GetSampleDuration().unwrap_or(333_000); // фолбэк ~33мс
        let frame_duration = Duration::from_nanos(duration_100ns.max(0) as u64 * 100);

        copy_sample_to_frame(&sample, width, height)?;

        let hwnd = wallpaper_hwnd();
        if !hwnd.0.is_null() {
            let _ = InvalidateRect(hwnd, None, false);
        }

        frame_deadline += frame_duration;
        let now = std::time::Instant::now();
        if frame_deadline > now {
            std::thread::sleep(frame_deadline - now);
        } else {
            // Отстали от графика (медленный декод/система под нагрузкой) —
            // не пытаемся мгновенно "нагнать", просто едем дальше от
            // текущего момента, чтобы не закопаться в спираль отставания.
            frame_deadline = now;
        }
    }
}

unsafe fn get_frame_size(media_type: &IMFMediaType) -> Result<(u32, u32)> {
    // MF_MT_FRAME_SIZE хранит width/height упакованными в один UINT64:
    // старшие 32 бита — ширина, младшие 32 бита — высота (см. макрос
    // MFGetAttributeSize в mfapi.h — готового хелпера в windows-rs нет,
    // распаковываем вручную).
    let packed = media_type.GetUINT64(&MF_MT_FRAME_SIZE)?;
    let width = (packed >> 32) as u32;
    let height = (packed & 0xFFFF_FFFF) as u32;
    Ok((width, height))
}

unsafe fn copy_sample_to_frame(sample: &IMFSample, width: u32, height: u32) -> Result<()> {
    let buffer: IMFMediaBuffer = sample.ConvertToContiguousBuffer()?;

    let row_bytes = (width * 4) as usize;
    let total_bytes = row_bytes * height as usize;

    // Переиспользуем буфер предыдущего кадра вместо новой аллокации на
    // каждый кадр (~30 раз в секунду). "Живой" кадр логически всегда
    // один — старая версия просто выбрасывала многомегабайтный Vec и
    // тут же аллоцировала новый, что раздувало память процесса за счёт
    // фрагментации кучи, даже без утечек как таковых.
    let mut frame_guard = FRAME.lock().unwrap();
    let needs_realloc = match frame_guard.as_ref() {
        Some(f) => f.width != width || f.height != height,
        None => true,
    };
    if needs_realloc {
        *frame_guard = Some(Frame { width, height, pixels: vec![0u8; total_bytes] });
    }
    let dst = &mut frame_guard.as_mut().unwrap().pixels;

    // IMF2DBuffer сам разруливает stride и bottom-up/top-down ориентацию —
    // частый источник "перевёрнутой" или "съехавшей" картинки с RGB32 в MF.
    if let Ok(buffer2d) = buffer.cast::<IMF2DBuffer>() {
        let mut scan0: *mut u8 = std::ptr::null_mut();
        let mut pitch: i32 = 0;
        buffer2d.Lock2D(&mut scan0, &mut pitch)?;

        for y in 0..height as isize {
            let src_row = scan0.offset(y * pitch as isize);
            let dst_row = dst.as_mut_ptr().add(y as usize * row_bytes);
            std::ptr::copy_nonoverlapping(src_row, dst_row, row_bytes);
        }

        let _ = buffer2d.Unlock2D();
    } else {
        // Фолбэк на линейный Lock, если буфер не поддерживает IMF2DBuffer.
        let mut ptr: *mut u8 = std::ptr::null_mut();
        let mut max_len: u32 = 0;
        let mut cur_len: u32 = 0;
        buffer.Lock(&mut ptr, Some(&mut max_len), Some(&mut cur_len))?;
        let copy_len = total_bytes.min(cur_len as usize);
        std::ptr::copy_nonoverlapping(ptr, dst.as_mut_ptr(), copy_len);
        let _ = buffer.Unlock();
    }

    Ok(())
}