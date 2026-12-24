//! Monitor geometry: which active monitor a rectangle sits on, and the
//! primary monitor's work area. Used to rescue a saved window placement
//! whose monitor was disconnected while the app was closed.

use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, MonitorFromRect, MONITORINFO, MONITOR_DEFAULTTONULL,
    MONITOR_DEFAULTTOPRIMARY,
};

/// A rectangle in virtual-screen coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl ScreenRect {
    /// Build from a top-left corner and a size, saturating at the i32 edges.
    #[must_use]
    pub fn from_xywh(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self {
            left: x,
            top: y,
            right: x.saturating_add(width),
            bottom: y.saturating_add(height),
        }
    }

    pub fn in_points(self, scale: f32) -> Self {
        let point = |v: i32| (v as f32 / scale).round() as i32;
        Self {
            left: point(self.left),
            top: point(self.top),
            right: point(self.right),
            bottom: point(self.bottom),
        }
    }

    /// Non-negative width; a reversed rectangle reports 0.
    #[must_use]
    pub fn width(&self) -> i32 {
        self.right.saturating_sub(self.left).max(0)
    }

    /// Non-negative height; a reversed rectangle reports 0.
    #[must_use]
    pub fn height(&self) -> i32 {
        self.bottom.saturating_sub(self.top).max(0)
    }
}

/// Whether `rect` intersects any currently active monitor.
///
/// Returns `false` when no monitor contains part of the rectangle, e.g.
/// because the monitor it was saved on has been disconnected.
#[must_use]
pub fn rect_is_on_any_monitor(rect: ScreenRect) -> bool {
    let raw = RECT {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
    };
    // SAFETY: `raw` is a fully initialized RECT on the stack for the call, and
    // MonitorFromRect only reads through the pointer without retaining it.
    let monitor = unsafe { MonitorFromRect(std::ptr::addr_of!(raw), MONITOR_DEFAULTTONULL) };
    !monitor.is_invalid()
}

/// Effective pixels per layout point on the display containing the largest part of the window.
pub fn scale_for_rect(rect: ScreenRect) -> Option<f32> {
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
    let raw = RECT {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
    };
    // SAFETY: MonitorFromRect only reads raw. Both DPI outputs are writable locals.
    unsafe {
        let monitor = MonitorFromRect(&raw, MONITOR_DEFAULTTONULL);
        if monitor.is_invalid() {
            return None;
        }
        let (mut x, mut y) = (0, 0);
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y).ok()?;
        (x > 0).then_some(x as f32 / 96.0)
    }
}

/// The work area (monitor rectangle minus taskbar/docked bars) of the
/// primary monitor, or `None` when it cannot be determined.
#[must_use]
pub fn primary_work_area() -> Option<ScreenRect> {
    // SAFETY: `POINT` is passed by value, so no pointer validity is required.
    let monitor = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    if monitor.is_invalid() {
        return None;
    }
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `monitor` is a live HMONITOR and `info` is valid mutable out
    // storage that stays alive for the call; with `cbSize` set, GetMonitorInfoW
    // writes only into the provided MONITORINFO.
    let ok = unsafe { GetMonitorInfoW(monitor, std::ptr::addr_of_mut!(info)) };
    if !ok.as_bool() {
        return None;
    }
    Some(ScreenRect {
        left: info.rcWork.left,
        top: info.rcWork.top,
        right: info.rcWork.right,
        bottom: info.rcWork.bottom,
    })
}

/// Top-left corner that centers a `width` x `height` rectangle inside
/// `work_area`. A window at least as large as the work area in a dimension
/// is placed at the work area's origin in that dimension.
#[must_use]
pub fn centered_position(work_area: ScreenRect, width: i32, height: i32) -> (i32, i32) {
    let offset_x = work_area.width().saturating_sub(width).max(0) / 2;
    let offset_y = work_area.height().saturating_sub(height).max(0) / 2;
    (
        work_area.left.saturating_add(offset_x),
        work_area.top.saturating_add(offset_y),
    )
}

#[cfg(test)]
mod tests {
    use super::{centered_position, ScreenRect};

    #[test]
    fn centered_position_centers_inside_the_work_area() {
        let work = ScreenRect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        assert_eq!(centered_position(work, 1280, 800), (320, 120));
    }

    #[test]
    fn centered_position_respects_a_nonzero_work_area_origin() {
        let work = ScreenRect {
            left: 100,
            top: 50,
            right: 1700,
            bottom: 950,
        };
        assert_eq!(centered_position(work, 800, 600), (500, 200));
    }

    #[test]
    fn centered_position_clamps_an_oversized_window_to_the_origin() {
        let work = ScreenRect {
            left: 100,
            top: 50,
            right: 2020,
            bottom: 1090,
        };
        assert_eq!(centered_position(work, 2560, 1200), (100, 50));
    }

    #[test]
    fn centered_position_handles_zero_sized_edges() {
        let empty = ScreenRect {
            left: 10,
            top: 20,
            right: 10,
            bottom: 20,
        };
        assert_eq!(centered_position(empty, 800, 600), (10, 20));
        let work = ScreenRect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040,
        };
        assert_eq!(centered_position(work, 0, 0), (960, 520));
    }

    #[test]
    fn screen_rect_from_xywh_builds_the_expected_corners() {
        let rect = ScreenRect::from_xywh(10, 20, 300, 400);
        assert_eq!(
            rect,
            ScreenRect {
                left: 10,
                top: 20,
                right: 310,
                bottom: 420
            }
        );
        assert_eq!(rect.width(), 300);
        assert_eq!(rect.height(), 400);
    }

    #[test]
    fn screen_rect_saturates_at_the_i32_edges() {
        let rect = ScreenRect::from_xywh(i32::MAX - 10, -20, 100, 50);
        assert_eq!(rect.right, i32::MAX);
        assert_eq!(rect.bottom, 30);
        assert_eq!(rect.width(), 10);
        assert_eq!(rect.height(), 50);
    }

    #[test]
    fn screen_rect_reports_zero_size_for_reversed_corners() {
        let rect = ScreenRect {
            left: 100,
            top: 100,
            right: 50,
            bottom: -100,
        };
        assert_eq!(rect.width(), 0);
        assert_eq!(rect.height(), 0);
    }
}
