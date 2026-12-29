//! Has Windows tell a window its size once more (rule 2034). Flare holds a new size back while the graphics card does not
//! answer; the window's own code then gets it as if it came now, with the state (normal or maximised) it has by then.

use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetClientRect, IsIconic, IsZoomed, PostMessageW, SIZE_MAXIMIZED, SIZE_RESTORED, WM_SIZE,
};

/// Posts the window its size now. False for a minimised window, which gets a size when it comes back, or one that is gone.
pub fn post(hwnd: isize) -> bool {
    let hwnd = hwnd as HWND;
    let mut r = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: plain questions about a window handle and a posted message; a handle that is gone makes them fail.
    unsafe {
        if IsIconic(hwnd) != 0 || GetClientRect(hwnd, &mut r) == 0 || r.right <= 0 || r.bottom <= 0
        {
            return false;
        }
        let state = if IsZoomed(hwnd) != 0 {
            SIZE_MAXIMIZED
        } else {
            SIZE_RESTORED
        };
        let size = (r.bottom as isize & 0xffff) << 16 | (r.right as isize & 0xffff);
        PostMessageW(hwnd, WM_SIZE, state as usize, size) != 0
    }
}
