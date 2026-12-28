use super::*;
use std::{mem::zeroed, ptr::null};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};

/// Owned by the UI thread only, independently of the main window's visibility.
pub struct Badge(HWND);
impl Drop for Badge {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.0);
        }
    }
}

const ENGLISH: isize = 1;
const DIMMED: isize = 2;

unsafe extern "system" fn proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_ERASEBKGND => 1,
        WM_NCHITTEST => HTTRANSPARENT as _,
        WM_MOUSEACTIVATE => MA_NOACTIVATE as _,
        WM_TIMER if w == 1 => {
            let state = GetWindowLongPtrW(h, GWLP_USERDATA) as isize;
            SetWindowLongPtrW(h, GWLP_USERDATA, (state ^ DIMMED) as _);
            InvalidateRect(h, null(), 0);
            0
        }
        WM_PAINT => {
            let mut ps = zeroed();
            let dc = BeginPaint(h, &mut ps);
            let state = GetWindowLongPtrW(h, GWLP_USERDATA) as isize;
            let mut area = zeroed();
            GetClientRect(h, &mut area);
            view::draw_badge(
                dc,
                area.right,
                area.bottom,
                state & ENGLISH != 0,
                state & DIMMED != 0,
            );
            EndPaint(h, &ps);
            0
        }
        _ => DefWindowProcW(h, msg, w, l),
    }
}

fn layout(m: Rect, dpi: i32, en: bool) -> Rect {
    let scale = dpi.max(m.h * 96 / 1280).clamp(96, 240);
    let px = |n: i32| (n * scale + 48) / 96;
    let w = px(if en { 122 } else { 102 });
    Rect {
        x: m.x + m.w - w - px(16),
        y: m.y + px(48),
        w,
        h: px(34),
    }
}

impl Badge {
    pub unsafe fn show(m: Rect, en: bool) -> Option<Self> {
        let name = wide("CastironRecordingBadge");
        let instance = GetModuleHandleW(null());
        let class = WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: instance,
            lpszClassName: name.as_ptr(),
            ..zeroed()
        };
        if RegisterClassW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
            return None;
        }
        // Create hidden on the target monitor, resolve its DPI, then show in place.
        let h = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT,
            name.as_ptr(),
            null(),
            WS_POPUP,
            m.x,
            m.y,
            102,
            34,
            0,
            0,
            instance,
            null(),
        );
        if h == 0 {
            return None;
        }
        let badge = Self(h);
        let user = GetModuleHandleW(wide("user32.dll").as_ptr());
        let dpi = GetProcAddress(user, b"GetDpiForWindow\0".as_ptr()).map_or(96, |p| {
            let get: unsafe extern "system" fn(HWND) -> u32 = std::mem::transmute(p);
            get(h) as i32
        });
        let r = layout(m, dpi, en);
        SetWindowLongPtrW(h, GWLP_USERDATA, en as _);
        if SetLayeredWindowAttributes(h, 0, 245, LWA_ALPHA) == 0 {
            return None;
        }
        exclude_from_capture(h);
        let corner = r.h / 2;
        let mask = CreateRoundRectRgn(0, 0, r.w + 1, r.h + 1, corner, corner);
        if mask != 0 && SetWindowRgn(h, mask, 0) == 0 {
            DeleteObject(mask);
        }
        if SetWindowPos(
            h,
            HWND_TOPMOST,
            r.x,
            r.y,
            r.w,
            r.h,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        ) == 0
        {
            return None;
        }
        SetTimer(h, 1, 650, None);
        UpdateWindow(h);
        Some(badge)
    }
}

#[test]
fn placement() {
    for en in [true, false] {
        for (x, y, w, h, dpi) in [
            (0, 0, 800, 600, 96),
            (-2560, -320, 2560, 1440, 96),
            (0, 0, 3840, 2160, 192),
        ] {
            let a = layout(Rect { x, y, w, h }, dpi, en);
            assert!(a.x > x + w / 2 && a.x + a.w <= x + w && a.y >= y && a.y + a.h < y + h / 2);
        }
    }
}

#[test]
#[ignore = "briefly shows the badge over a white test window; no saved desktop frames"]
fn visible_badge() {
    unsafe {
        let m = screens()[0];
        let a = layout(m, 96, false);
        let back = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            wide("STATIC").as_ptr(),
            null(),
            WS_POPUP | WS_VISIBLE | 6,
            a.x - 100,
            a.y - 10,
            a.w + 110,
            150,
            0,
            0,
            0,
            null(),
        );
        assert_ne!(back, 0);
        let _back = Badge(back);
        UpdateWindow(back);
        let badge = Badge::show(m, false).unwrap();
        let h = badge.0;
        let mut affinity = 0;
        let mut r = zeroed();
        GetWindowRect(h, &mut r);
        GetWindowDisplayAffinity(h, &mut affinity);
        assert!(IsWindowVisible(h) != 0 && GetForegroundWindow() != h);
        assert_eq!(SendMessageW(h, WM_NCHITTEST, 0, 0), HTTRANSPARENT as isize);
        let begin = std::time::Instant::now();
        while begin.elapsed() < std::time::Duration::from_millis(820) {
            let mut msg = zeroed();
            while PeekMessageW(&mut msg, 0, 0, 0, PM_REMOVE) != 0 {
                DispatchMessageW(&msg);
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let pulse = GetWindowLongPtrW(h, GWLP_USERDATA) as isize & DIMMED;
        let dc = GetDC(0);
        let mut sample = Surface::new(20, 8).unwrap();
        let x = (r.left + r.right) / 2;
        let y = (r.top + r.bottom) / 2;
        let ok = sample.copy_from_dc(
            dc,
            Rect {
                x: x - 10,
                y: y - 4,
                w: 20,
                h: 8,
            },
        );
        ReleaseDC(0, dc);
        let white = sample.pixels().chunks_exact(4).all(|p| p[..3] == [255; 3]);
        eprintln!(
            "badge={}x{} affinity={affinity} background_visible={white} pulse={pulse}",
            r.right - r.left,
            r.bottom - r.top
        );
        drop(badge);
        assert_eq!(IsWindow(h), 0);
        assert_ne!(pulse, 0);
        assert_ne!(ok, 0);
        if supports_exclusion() {
            assert!(white && affinity == WDA_EXCLUDEFROMCAPTURE);
        }
    }
}
