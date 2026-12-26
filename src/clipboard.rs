use arboard::{Clipboard, ImageData};
use image::ImageFormat;
use std::borrow::Cow;
use std::io::Cursor;

#[derive(Debug, Clone)]
pub enum ClipboardPayload {
    Text(String),
    ImagePng {
        png_bytes: Vec<u8>,
        width: usize,
        height: usize,
    },
}

/// Odczytuje aktualną zawartość schowka systemowego (preferuje obraz, następnie tekst).
pub fn read_clipboard() -> Result<ClipboardPayload, String> {
    let mut cb = Clipboard::new().map_err(|e| format!("Nie można otworzyć schowka: {e}"))?;

    // Najpierw sprawdź obraz (np. zrzut ekranu)
    if let Ok(img) = cb.get_image()
        && img.width > 0
        && img.height > 0
        && !img.bytes.is_empty()
    {
        let width = img.width;
        let height = img.height;
        let png_bytes = encode_rgba_to_png(&img.bytes, width as u32, height as u32)?;
        return Ok(ClipboardPayload::ImagePng {
            png_bytes,
            width,
            height,
        });
    }

    match cb.get_text() {
        Ok(text) if !text.is_empty() => Ok(ClipboardPayload::Text(text)),
        Ok(_) => Err("Schowek jest pusty".to_string()),
        Err(e) => Err(format!("Brak tekstu lub obrazu w schowku: {e}")),
    }
}

/// Zapisuje tekst do schowka systemowego.
pub fn set_text(text: &str) -> Result<(), String> {
    let mut cb = Clipboard::new().map_err(|e| format!("Nie można otworzyć schowka: {e}"))?;
    cb.set_text(text.to_string())
        .map_err(|e| format!("Nie udało się zapisać tekstu w schowku: {e}"))
}

/// Dekoduje PNG i zapisuje obraz do schowka systemowego; zwraca `(width, height)`.
pub fn set_image_png(png_bytes: &[u8]) -> Result<(u32, u32), String> {
    let decoded = image::load_from_memory_with_format(png_bytes, ImageFormat::Png)
        .or_else(|_| image::load_from_memory(png_bytes))
        .map_err(|e| format!("Błąd dekodowania obrazu PNG: {e}"))?;

    let rgba = decoded.to_rgba8();
    let (w, h) = rgba.dimensions();
    let img_data = ImageData {
        width: w as usize,
        height: h as usize,
        bytes: Cow::Owned(rgba.into_raw()),
    };

    let mut cb = Clipboard::new().map_err(|e| format!("Nie można otworzyć schowka: {e}"))?;
    cb.set_image(img_data)
        .map_err(|e| format!("Nie udało się zapisać obrazu w schowku: {e}"))?;
    Ok((w, h))
}

fn encode_rgba_to_png(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
    let buf = image::RgbaImage::from_raw(width, height, rgba.to_vec())
        .ok_or_else(|| "Nieprawidłowe wymiary obrazu ze schowka".to_string())?;
    let mut out = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(buf)
        .write_to(&mut out, ImageFormat::Png)
        .map_err(|e| format!("Błąd kodowania PNG: {e}"))?;
    Ok(out.into_inner())
}
