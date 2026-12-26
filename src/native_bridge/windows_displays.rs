//! Windows reports virtual desktop coordinates in pixels. Use the primary
//! screen's scale for saved positions (the unit winit uses to create a window).
//! Sizes stay in egui points so they follow the destination monitor's DPI.

use std::cell::RefCell;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{LPARAM, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO,
};
use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
use windows_sys::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;

struct Displays {
    scale: f32,
    layout: Vec<[i32; 4]>,
    work: Option<[f32; 4]>,
}

fn points(rect: RECT, scale: f32) -> [f32; 4] {
    [
        rect.left,
        rect.top,
        rect.right - rect.left,
        rect.bottom - rect.top,
    ]
    .map(|v| v as f32 / scale)
}

unsafe extern "system" fn collect(monitor: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> i32 {
    // SAFETY: EnumDisplayMonitors calls us synchronously with our own pointer.
    let displays = unsafe { &mut *(data as *mut Displays) };
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: the callback supplies the handle; cbSize describes this buffer.
    if unsafe { GetMonitorInfoW(monitor, &mut info) } != 0 {
        displays
            .layout
            .push(points(info.rcMonitor, displays.scale).map(|v| v.round() as i32));
        if info.dwFlags & MONITORINFOF_PRIMARY != 0 {
            displays.work = Some(points(info.rcWork, displays.scale));
        }
    }
    1
}

fn read() -> Displays {
    // SAFETY: no input pointers; a zero result falls back to the 96 DPI baseline.
    let dpi = unsafe { GetDpiForSystem() };
    let mut screens = Displays {
        scale: if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 },
        layout: Vec::new(),
        work: None,
    };
    // SAFETY: null DC and clip enumerate all screens. The output lives for the call.
    unsafe {
        EnumDisplayMonitors(
            std::ptr::null_mut(),
            std::ptr::null(),
            Some(collect),
            (&raw mut screens) as LPARAM,
        );
    }
    screens.layout.sort_unstable();
    screens
}

// Several windows can publish their positions on every mouse move. Do not
// enumerate monitors at that rate. The root heartbeat also samples this cache.
fn with_displays<T>(f: impl FnOnce(&Displays) -> T) -> T {
    thread_local! {
        static SCREENS: RefCell<(Instant, Displays)> = RefCell::new((Instant::now(), read()));
    }
    SCREENS.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.0.elapsed() >= Duration::from_secs(1) {
            *cache = (Instant::now(), read());
        }
        f(&cache.1)
    })
}

pub(super) fn layout() -> Vec<[i32; 4]> {
    with_displays(|d| d.layout.clone())
}

pub(super) fn work_area() -> Option<[f32; 4]> {
    with_displays(|d| d.work)
}

pub(super) fn position_scale(native_ppp: f32) -> f32 {
    with_displays(|d| native_ppp / d.scale)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_external_screen_left_of_the_primary_keeps_its_negative_coordinates() {
        let rect = RECT {
            left: -3200,
            top: -150,
            right: 0,
            bottom: 1650,
        };
        assert_eq!(points(rect, 1.25), [-2560.0, -120.0, 2560.0, 1440.0]);
    }

    #[test]
    fn monitor_geometry_is_consistent_when_windows_has_a_desktop() {
        let screens = read();
        if let Some([_, _, width, height]) = screens.work {
            assert!(width > 0.0 && height > 0.0);
            assert!(screens.layout.iter().any(|[x, y, w, h]| *x == 0
                && *y == 0
                && *w as f32 + 1.0 >= width
                && *h as f32 + 1.0 >= height));
        }
    }
}
