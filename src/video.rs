// Декодирование видео через Media Foundation и раздача готовых кадров
// в общий буфер, который читает WM_PAINT в main.rs.
//
// Работает в отдельном потоке (run_decode_loop), никогда не трогает
// напрямую окно, кроме InvalidateRect — сам рендер остаётся в UI-потоке.

use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::Graphics::Gdi::InvalidateRect;

/// Декодированный кадр в формате BGRA, построчно сверху вниз (top-down) —
/// в таком виде его можно напрямую скормить StretchDIBits.
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>, // BGRA, width * height * 4 байт
}

pub static FRAME: Mutex<Option<Frame>> = Mutex::new(None);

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

/// Бесконечный цикл: открыть видео, прогнать до конца, открыть заново
/// (зацикливание). Вызывать из std::thread::spawn, не из UI-потока —
/// функция никогда не возвращается в штатном режиме.
pub fn run_decode_loop(path: String) {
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
            if let Err(e) = decode_once(&path) {
                eprintln!("Ошибка декодирования видео: {e:?}");
                // Не спамим CPU, если файл битый/недоступен.
                std::thread::sleep(Duration::from_secs(2));
            }
            // decode_once возвращается по достижении конца потока —
            // просто открываем источник заново, получаем зацикливание.
        }
    }
}

unsafe fn decode_once(path: &str) -> Result<()> {
    let wide_path: HSTRING = path.into();
    let reader: IMFSourceReader = MFCreateSourceReaderFromURL(&wide_path, None)?;

    // Просим MF отдавать кадры сразу в RGB32 (по факту BGRA в памяти),
    // чтобы самим не возиться с YUV-конвертацией.
    let output_type: IMFMediaType = MFCreateMediaType()?;
    output_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
    output_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
    reader.SetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32, None, &output_type)?;

    let actual_type = reader.GetCurrentMediaType(MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32)?;
    let (width, height) = get_frame_size(&actual_type)?;

    loop {
        let mut flags: u32 = 0;
        let mut timestamp: i64 = 0;
        let mut sample: Option<IMFSample> = None;

        reader.ReadSample(
            MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32,
            0,
            None,
            Some(&mut flags),
            Some(&mut timestamp),
            Some(&mut sample),
        )?;

        if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
            return Ok(()); // конец файла — вызывающий откроет источник заново
        }

        let Some(sample) = sample else { continue };
        copy_sample_to_frame(&sample, width, height)?;

        let hwnd = wallpaper_hwnd();
        if !hwnd.0.is_null() {
            let _ = InvalidateRect(hwnd, None, false);
        }

        // Грубая пауза под ~30 fps. Для точного тайминга можно брать
        // длительность сэмпла (GetSampleDuration), но для MVP этого хватит.
        std::thread::sleep(Duration::from_millis(33));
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
    let mut dst = vec![0u8; row_bytes * height as usize];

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
        let copy_len = (row_bytes * height as usize).min(cur_len as usize);
        std::ptr::copy_nonoverlapping(ptr, dst.as_mut_ptr(), copy_len);
        let _ = buffer.Unlock();
    }

    let mut frame_guard = FRAME.lock().unwrap();
    *frame_guard = Some(Frame { width, height, pixels: dst });

    Ok(())
}