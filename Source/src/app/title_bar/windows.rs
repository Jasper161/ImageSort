use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetClientRect, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION, HTCLIENT, HTLEFT, HTRIGHT,
    HTTOP, HTTOPLEFT, HTTOPRIGHT, IsZoomed, WM_NCDESTROY, WM_NCHITTEST,
};

use super::{
    Rect, ResizeDirection, drag_region, egui, hits_window_buttons, resize_direction, title_row,
};

const SUBCLASS_ID: usize = 1;

pub(in crate::app) fn install_hit_test(
    frame: &eframe::Frame,
    ctx: &egui::Context,
    fullscreen: bool,
) -> bool {
    let Ok(handle) = frame.window_handle() else {
        return false;
    };
    let RawWindowHandle::Win32(window) = handle.as_raw() else {
        return false;
    };
    let scale = if fullscreen {
        0
    } else {
        ctx.pixels_per_point().to_bits() as usize
    };
    // Called on the window thread. Reusing the ID updates the scale for this window.
    unsafe {
        SetWindowSubclass(
            window.hwnd.get() as HWND,
            Some(hit_test),
            SUBCLASS_ID,
            scale,
        ) != 0
    }
}

unsafe extern "system" fn hit_test(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    scale: usize,
) -> LRESULT {
    if message == WM_NCDESTROY {
        unsafe { RemoveWindowSubclass(window, Some(hit_test), id) };
    }
    let default = unsafe { DefSubclassProc(window, message, wparam, lparam) };
    if message != WM_NCHITTEST || scale == 0 {
        return default;
    }

    let mut point = POINT {
        x: lparam as i16 as i32,
        y: (lparam >> 16) as i16 as i32,
    };
    let mut client = RECT::default();
    if unsafe { ScreenToClient(window, &mut point) == 0 || GetClientRect(window, &mut client) == 0 }
    {
        return default;
    }
    let scale = f32::from_bits(scale as u32);
    let position = egui::pos2(point.x as f32 / scale, point.y as f32 / scale);
    let width = client.right as f32 / scale;
    let bounds = Rect::from_min_size(
        egui::Pos2::ZERO,
        egui::vec2(width, client.bottom as f32 / scale),
    );
    let row = title_row(bounds);
    if point.x < client.right && point.y < client.bottom && hits_window_buttons(row, position) {
        return HTCLIENT as LRESULT;
    }
    if default != HTCLIENT as LRESULT {
        return default;
    }
    if unsafe { IsZoomed(window) == 0 }
        && let Some((direction, _)) = resize_direction(bounds, position)
    {
        use ResizeDirection as D;
        return match direction {
            D::NorthWest => HTTOPLEFT,
            D::NorthEast => HTTOPRIGHT,
            D::SouthWest => HTBOTTOMLEFT,
            D::SouthEast => HTBOTTOMRIGHT,
            D::West => HTLEFT,
            D::East => HTRIGHT,
            D::North => HTTOP,
            D::South => HTBOTTOM,
        } as LRESULT;
    }
    if drag_region(row).contains(position) {
        HTCAPTION as LRESULT
    } else {
        default
    }
}
