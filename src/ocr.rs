use std::path::PathBuf;
use std::thread::sleep;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use chrono::Local;
use image::{RgbaImage, imageops};

use windows::core::{HSTRING, Interface};
use windows::Globalization::Language;
use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::Buffer;
use windows::Win32::System::WinRT::{IBufferByteAccess, RO_INIT_MULTITHREADED, RoInitialize};

use crate::capture;
use crate::i18n::{self, Key};

#[derive(Debug)]
pub struct Outcome {
    pub text: String,
    pub language: String,
}

/// 在后台线程上识别（调用方保证），结果文本已去除首尾空白。
pub fn recognize(image: &RgbaImage) -> Result<Outcome> {
    unsafe {
        // 同一线程重复初始化返回成功，可忽略
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
    }

    let engine = pick_engine()?;

    let work = if upscale_factor(image.width(), image.height()) == 2 {
        imageops::resize(
            image,
            image.width() * 2,
            image.height() * 2,
            imageops::FilterType::Lanczos3,
        )
    } else {
        image.clone()
    };

    let bitmap = bitmap_from(&work).context(i18n::t(Key::ErrOcrBitmap))?;
    let operation = engine.RecognizeAsync(&bitmap).context(i18n::t(Key::ErrOcrStart))?;

    // windows 0.101 没有阻塞的 Get()，轮询状态后取结果（本函数在独立线程调用）
    loop {
        match operation.Status().context(i18n::t(Key::ErrOcrStatus))?.0 {
            1 => break, // AsyncStatus::Completed
            3 => break, // AsyncStatus::Error：GetResults() 会返回底层错误
            2 => bail!("{}", i18n::t(Key::ErrOcrCancelled)),
            _ => sleep(Duration::from_millis(20)),
        }
    }

    let result = operation.GetResults().context(i18n::t(Key::ErrOcrResult))?;
    let text = result.Text()?.to_string_lossy().trim().to_string();
    if text.is_empty() {
        bail!("{}", i18n::t(Key::ErrOcrNoText));
    }
    let language = engine.RecognizerLanguage()?.LanguageTag()?.to_string_lossy();
    Ok(Outcome { text, language })
}

/// 优先简体中文（识别效果最好），否则回退到用户语言。
fn pick_engine() -> Result<OcrEngine> {
    let preferred = HSTRING::from("zh-Hans");
    if let Ok(language) = Language::CreateLanguage(&preferred)
        && OcrEngine::IsLanguageSupported(&language).unwrap_or(false)
    {
        return OcrEngine::TryCreateFromLanguage(&language).context(i18n::t(Key::ErrOcrEngine));
    }

    match OcrEngine::TryCreateFromUserProfileLanguages() {
        Ok(engine) => Ok(engine),
        Err(error) => {
            let available = available_languages();
            if available.is_empty() {
                Err(anyhow!(error).context(i18n::t(Key::ErrOcrNoLanguage)))
            } else {
                Err(anyhow!(error).context(i18n::fmt(Key::ErrOcrLangList, &[&available.join(", ")])))
            }
        }
    }
}

fn available_languages() -> Vec<String> {
    let Ok(list) = OcrEngine::AvailableRecognizerLanguages() else {
        return Vec::new();
    };
    (0..list.Size().unwrap_or(0))
        .filter_map(|index| list.GetAt(index).ok())
        .filter_map(|language| language.LanguageTag().ok().map(|tag| tag.to_string_lossy()))
        .collect()
}

fn bitmap_from(image: &RgbaImage) -> Result<SoftwareBitmap> {
    let bytes = to_bgra_bytes(image);
    let buffer = Buffer::Create(bytes.len() as u32).context(i18n::t(Key::ErrBufferCreate))?;
    buffer
        .SetLength(bytes.len() as u32)
        .context(i18n::t(Key::ErrBufferLength))?;

    let access = buffer
        .cast::<IBufferByteAccess>()
        .context(i18n::t(Key::ErrBufferAccess))?;
    unsafe {
        let pointer = access.Buffer().context(i18n::t(Key::ErrBufferPointer))?;
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), pointer, bytes.len());
    }

    SoftwareBitmap::CreateCopyFromBuffer(
        &buffer,
        BitmapPixelFormat::Bgra8,
        image.width() as i32,
        image.height() as i32,
    )
    .context(i18n::t(Key::ErrBitmapCreate))
}

/// RgbaImage 的 RGBA 字节序转成 SoftwareBitmap 需要的 BGRA。
pub fn to_bgra_bytes(image: &RgbaImage) -> Vec<u8> {
    let mut out = Vec::with_capacity(image.as_raw().len());
    for pixel in image.as_raw().as_chunks::<4>().0 {
        out.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
    }
    out
}

/// 小图放大 2 倍提高识别率（小字、低分辨率更稳），大图不放大避免变慢。
pub fn upscale_factor(width: u32, height: u32) -> u32 {
    if width.max(height) <= 1200 { 2 } else { 1 }
}

pub fn save_txt(text: &str) -> Result<PathBuf> {
    let dir = capture::shots_dir();
    std::fs::create_dir_all(&dir)
        .with_context(|| i18n::fmt(Key::ErrCreateDir, &[&dir.display()]))?;
    let path = dir.join(format!(
        "{}_{}.txt",
        i18n::t(Key::NameOcr),
        Local::now().format("%Y%m%d_%H%M%S_%3f")
    ));
    std::fs::write(&path, text).with_context(|| i18n::fmt(Key::ErrSaveAt, &[&path.display()]))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bgra_bytes_swap_red_and_blue() {
        let image = RgbaImage::from_raw(1, 1, vec![255, 128, 64, 200]).expect("尺寸匹配");
        assert_eq!(to_bgra_bytes(&image), vec![64, 128, 255, 200]);
    }

    #[test]
    fn small_images_are_upscaled_large_ones_are_not() {
        assert_eq!(upscale_factor(800, 600), 2);
        assert_eq!(upscale_factor(1200, 300), 2);
        assert_eq!(upscale_factor(3000, 2000), 1);
    }

    #[test]
    fn pick_engine_reports_available_languages() {
        // 无 OCR 语言时不 panic，返回带可用语言的错误
        match pick_engine() {
            Ok(_) => {}
            Err(error) => assert!(error.to_string().contains(i18n::t(Key::ErrOcrLangKeyword)), "{error:#}"),
        }
    }

    /// 手动运行：cargo test ocr_recognizes_rendered_text -- --ignored --nocapture
    /// 用 GDI 渲染文字后走完整识别链路（缓冲区 → SoftwareBitmap → 引擎），验证本机 OCR 可用。
    #[test]
    #[ignore = "需要本机 OCR 语言包"]
    fn ocr_recognizes_rendered_text() {
        let (width, height) = (320u32, 80u32);
        let mut pixels = vec![0x00FFFFFFu32; (width * height) as usize];
        let mut cache = crate::text::TextCache::new();
        {
            let mut canvas = crate::canvas::Canvas::new(&mut pixels, width, height);
            let mask = cache.mask("Hello OCR", 40).expect("应当生成文字掩码");
            mask.draw(&mut canvas, (6.0, 6.0), 0x00000000);
        }
        let rgba: Vec<u8> = pixels
            .iter()
            .flat_map(|&color| {
                [
                    ((color >> 16) & 0xff) as u8,
                    ((color >> 8) & 0xff) as u8,
                    (color & 0xff) as u8,
                    255,
                ]
            })
            .collect();
        let image = RgbaImage::from_raw(width, height, rgba).expect("尺寸匹配");

        let outcome = recognize(&image).expect("应当识别成功");
        println!("{outcome:#?}");
        assert!(outcome.text.to_lowercase().contains("hello"), "{outcome:#?}");
    }
}
