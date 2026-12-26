//! A window's last picture, kept as plain GDI pixels (rule 1824, Windows only). A window drawn by the GPU goes blank as
//! soon as its swapchain is let go, and Flare must let go of it before Windows gives a new GPU device. So the picture is
//! copied first and painted into the window itself; the next swapchain covers it again.

use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, HBITMAP, HDC, HGDIOBJ, ReleaseDC, SRCCOPY,
    SelectObject,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetClientRect, IsIconic, IsWindowVisible};

#[link(name = "user32")]
unsafe extern "system" {
    fn PrintWindow(hwnd: HWND, hdc: HDC, flags: u32) -> i32;
}

const PW_CLIENTONLY: u32 = 1;
const PW_RENDERFULLCONTENT: u32 = 2;

/// The copied client area.
pub struct StillPicture {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    w: i32,
    h: i32,
}

impl Drop for StillPicture {
    fn drop(&mut self) {
        // SAFETY: the objects `take` made, released once and in the usual order.
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bmp);
            DeleteDC(self.dc);
        }
    }
}

/// True for no pixels or one colour everywhere: nothing worth keeping.
fn blank(pixels: &[u32]) -> bool {
    pixels
        .first()
        .is_none_or(|first| pixels.iter().all(|p| p & 0xFF_FFFF == first & 0xFF_FFFF))
}

/// Copies what the window shows now. None for a hidden or minimised window, and when Windows has no picture of it.
pub fn take(hwnd: isize) -> Option<StillPicture> {
    let h = hwnd as HWND;
    // SAFETY: plain GDI calls on a window of this thread. The bitmap's memory is read and written only while the
    // picture that owns the bitmap is alive, and nothing else has it.
    unsafe {
        if IsWindowVisible(h) == 0 || IsIconic(h) != 0 {
            return None;
        }
        let mut r: RECT = std::mem::zeroed();
        if GetClientRect(h, &mut r) == 0 || r.right <= 0 || r.bottom <= 0 {
            return None;
        }
        let dc = CreateCompatibleDC(std::ptr::null_mut());
        if dc.is_null() {
            return None;
        }
        let mut bi: BITMAPINFO = std::mem::zeroed();
        bi.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: r.right,
            biHeight: -r.bottom,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..std::mem::zeroed()
        };
        let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
        let bmp = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
        if bmp.is_null() || bits.is_null() {
            DeleteDC(dc);
            return None;
        }
        let picture = StillPicture {
            old: SelectObject(dc, bmp),
            dc,
            bmp,
            w: r.right,
            h: r.bottom,
        };
        let copied = PrintWindow(h, dc, PW_CLIENTONLY | PW_RENDERFULLCONTENT) != 0;
        let pixels = std::slice::from_raw_parts_mut(
            bits.cast::<u32>(),
            r.right as usize * r.bottom as usize,
        );
        if !copied || blank(pixels) {
            return None;
        }
        // The window may be see-through to Windows, which then reads this byte.
        for p in pixels {
            *p |= 0xFF00_0000;
        }
        Some(picture)
    }
}

impl StillPicture {
    /// Paints the copy into the window, under whatever swapchain it has. Windows lets nothing be painted into a window
    /// that is off every monitor.
    pub fn paint(&self, hwnd: isize) {
        let h = hwnd as HWND;
        // SAFETY: a window of this thread and our own bitmap; the window's DC is given back.
        unsafe {
            let dc = GetDC(h);
            if !dc.is_null() {
                BitBlt(dc, 0, 0, self.w, self.h, self.dc, 0, 0, SRCCOPY);
                ReleaseDC(h, dc);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_of_one_colour_is_not_worth_keeping() {
        assert!(blank(&[]));
        assert!(blank(&[0, 0xFF00_0000, 0]));
        assert!(!blank(&[0, 1, 0]));
    }

    #[test]
    fn a_window_that_is_gone_has_no_picture() {
        assert!(take(0).is_none());
    }
}
