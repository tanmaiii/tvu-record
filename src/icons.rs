use eframe::egui;
use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    Graphics::Gdi::*,
    UI::WindowsAndMessaging::*,
};
use windows_capture::window::Window;

const SIZE: usize = 32;

/// Window/class icons are borrowed handles: never destroy them.
pub fn window_icon(window: &Window) -> Option<egui::ColorImage> {
    let hwnd = HWND(window.as_raw_hwnd());
    // SAFETY: the enumerated HWND is only queried through User32; a closed or hung
    // window returns failure, and each cross-process message has a short timeout.
    unsafe {
        for kind in [2usize, 0, 1] {
            let mut result = 0;
            let sent = SendMessageTimeoutW(
                hwnd,
                WM_GETICON,
                WPARAM(kind),
                LPARAM(0),
                SMTO_ABORTIFHUNG | SMTO_BLOCK,
                40,
                Some(&mut result),
            );
            if sent.0 != 0
                && result != 0
                && let Some(image) = render(HICON(result as *mut _))
            {
                return Some(image);
            }
        }
        for index in [GCLP_HICONSM, GCLP_HICON] {
            let icon = GetClassLongPtrW(hwnd, index);
            if icon != 0
                && let Some(image) = render(HICON(icon as *mut _))
            {
                return Some(image);
            }
        }
    }
    None
}

struct Surface {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    pixels: *mut u8,
}
impl Surface {
    fn new() -> Option<Self> {
        // SAFETY: a top-down 32-bit DIB owns SIZE*SIZE*4 bytes until this surface is dropped.
        unsafe {
            let dc = CreateCompatibleDC(None);
            if dc.0.is_null() {
                return None;
            }
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: SIZE as i32,
                    biHeight: -(SIZE as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut pixels = std::ptr::null_mut();
            let bitmap =
                match CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut pixels, None, 0) {
                    Ok(bitmap) => bitmap,
                    Err(_) => {
                        let _ = DeleteDC(dc);
                        return None;
                    }
                };
            let previous = SelectObject(dc, bitmap.into());
            std::ptr::write_bytes(pixels, 0, SIZE * SIZE * 4);
            Some(Self {
                dc,
                bitmap,
                previous,
                pixels: pixels.cast(),
            })
        }
    }
    fn bytes(&self) -> &[u8] {
        // SAFETY: the selected DIB remains owned by self and has the fixed size above.
        unsafe { std::slice::from_raw_parts(self.pixels, SIZE * SIZE * 4) }
    }
}
impl Drop for Surface {
    fn drop(&mut self) {
        // SAFETY: restore the previous selection before releasing our bitmap and DC.
        unsafe {
            SelectObject(self.dc, self.previous);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

fn render(icon: HICON) -> Option<egui::ColorImage> {
    let color = Surface::new()?;
    let mask = Surface::new()?;
    // SAFETY: both DCs own valid selected DIBs and icon is a borrowed User32 handle.
    unsafe {
        DrawIconEx(
            color.dc,
            0,
            0,
            icon,
            SIZE as i32,
            SIZE as i32,
            0,
            None,
            DI_NORMAL,
        )
        .ok()?;
        DrawIconEx(
            mask.dc,
            0,
            0,
            icon,
            SIZE as i32,
            SIZE as i32,
            0,
            None,
            DI_MASK,
        )
        .ok()?;
        let _ = GdiFlush();
    }
    let has_alpha = color
        .bytes()
        .as_chunks::<4>()
        .0
        .iter()
        .any(|pixel| pixel[3] != 0);
    let mut rgba = Vec::with_capacity(SIZE * SIZE * 4);
    for (pixel, mask) in color
        .bytes()
        .as_chunks::<4>()
        .0
        .iter()
        .zip(mask.bytes().as_chunks::<4>().0.iter())
    {
        let alpha = if has_alpha {
            pixel[3]
        } else if mask[0] == 0 {
            255
        } else {
            0
        };
        // DrawIconEx produces premultiplied BGRA; egui expects unmultiplied RGBA.
        let channel = |value: u8| {
            if has_alpha && alpha != 0 {
                ((value as u32 * 255 / alpha as u32).min(255)) as u8
            } else {
                value
            }
        };
        rgba.extend_from_slice(&[
            channel(pixel[2]),
            channel(pixel[1]),
            channel(pixel[0]),
            alpha,
        ]);
    }
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [SIZE, SIZE],
        &rgba,
    ))
}
