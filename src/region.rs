use super::*;
use std::{
    mem::{size_of, zeroed},
    ptr::null,
};
use windows_sys::Win32::{System::LibraryLoader::GetModuleHandleW, UI::Input::KeyboardAndMouse::*};

#[derive(Clone, Debug, PartialEq)]
pub struct Selection {
    device: String,
    monitor: Rect,
    pub area: Rect,
}
fn numbers(r: Rect) -> String {
    format!("{},{},{},{}", r.x, r.y, r.w, r.h)
}
fn parse_rect(t: &str) -> Option<Rect> {
    let v = t
        .split(',')
        .map(str::parse::<i32>)
        .collect::<Result<Vec<_>, _>>()
        .ok()?;
    let [x, y, w, h] = v.try_into().ok()?;
    Some(Rect { x, y, w, h })
}
impl Selection {
    pub fn serialize(&self) -> String {
        format!(
            "{}|{}|{}",
            self.device,
            numbers(self.monitor),
            numbers(self.area)
        )
    }
    pub fn parse(t: &str) -> Self {
        // A malformed or disconnected selection must never expand to the desktop.
        let empty = Rect {
            x: 0,
            y: 0,
            w: 0,
            h: 0,
        };
        let mut parts = t.split('|');
        Self {
            device: parts.next().unwrap_or_default().to_owned(),
            monitor: parts.next().and_then(parse_rect).unwrap_or(empty),
            area: parts.next().and_then(parse_rect).unwrap_or(empty),
        }
    }
    pub fn valid(&self, monitor: Rect, device: &str) -> bool {
        let a = self.area;
        !device.is_empty()
            && self.device == device
            && self.monitor == monitor
            && a.w >= 2
            && a.h >= 2
            && a.x >= monitor.x
            && a.y >= monitor.y
            && a.x as i64 + a.w as i64 <= monitor.x as i64 + monitor.w as i64
            && a.y as i64 + a.h as i64 <= monitor.y as i64 + monitor.h as i64
    }
    pub fn resolve(&self, monitors: &[Rect]) -> Option<Rect> {
        monitors
            .iter()
            .take(physical_count(monitors))
            .find(|&&m| m == self.monitor && self.valid(m, &device_id(m)))
            .map(|_| self.area)
    }
}
pub fn physical_count(monitors: &[Rect]) -> usize {
    if monitors.len() > 1 {
        monitors.len() - 1
    } else {
        monitors.len()
    }
}
fn device_id(m: Rect) -> String {
    unsafe {
        let h = MonitorFromPoint(POINT { x: m.x, y: m.y }, MONITOR_DEFAULTTONULL);
        let mut info: MONITORINFOEXW = zeroed();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as _;
        if h == 0 || GetMonitorInfoW(h, (&mut info as *mut MONITORINFOEXW).cast()) == 0 {
            return String::new();
        }
        let decode = |s: &[u16]| {
            String::from_utf16_lossy(&s[..s.iter().position(|&x| x == 0).unwrap_or(s.len())])
        };
        let mut id = decode(&info.szDevice);
        let mut d: DISPLAY_DEVICEW = zeroed();
        d.cb = size_of::<DISPLAY_DEVICEW>() as _;
        if EnumDisplayDevicesW(info.szDevice.as_ptr(), 0, &mut d, 1) != 0 {
            id.push_str(&decode(&d.DeviceID))
        }
        id
    }
}

pub(crate) fn adjust(mut a: Rect, m: Rect, dx: i32, dy: i32, resize: bool) -> Rect {
    if resize {
        a.w = (a.w + dx).clamp(2, m.w - a.x);
        a.h = (a.h + dy).clamp(2, m.h - a.y);
    } else {
        a.x = (a.x + dx).clamp(0, m.w - a.w);
        a.y = (a.y + dy).clamp(0, m.h - a.h);
    }
    a
}
struct Overlay {
    monitor: Rect,
    area: Rect,
    anchor: Option<(i32, i32)>,
    en: bool,
    done: Option<bool>,
}
impl Overlay {
    fn drag(&mut self, l: LPARAM) {
        if let Some((x, y)) = self.anchor {
            let x = x.clamp(0, self.monitor.w - 1);
            let y = y.clamp(0, self.monitor.h - 1);
            let u = (l as i16 as i32).clamp(0, self.monitor.w - 1);
            let v = ((l >> 16) as i16 as i32).clamp(0, self.monitor.h - 1);
            self.area = Rect {
                x: x.min(u).min(self.monitor.w - 2),
                y: y.min(v).min(self.monitor.h - 2),
                w: ((x - u).abs() + 1).max(2),
                h: ((y - v).abs() + 1).max(2),
            };
        }
    }
    unsafe fn paint(&self, h: HWND) {
        let mut ps = zeroed();
        let dc = BeginPaint(h, &mut ps);
        let a = self.area;
        let mut r = RECT {
            left: a.x,
            top: a.y,
            right: a.x + a.w,
            bottom: a.y + a.h,
        };
        let screen = RECT {
            left: 0,
            top: 0,
            right: self.monitor.w,
            bottom: self.monitor.h,
        };
        let dark = GetStockObject(BLACK_BRUSH);
        FillRect(dc, &screen, dark);
        let fill = CreateSolidBrush(0x8d8d8d);
        FillRect(dc, &r, fill);
        DeleteObject(fill);
        let border = CreateSolidBrush(0x6493f3);
        for _ in 0..2 {
            FrameRect(dc, &r, border);
            InflateRect(&mut r, 1, 1);
        }
        DeleteObject(border);
        let y = if a.y >= 52 {
            a.y - 48
        } else {
            (a.y + a.h + 4).min(self.monitor.h - 48)
        };
        let mut label = RECT {
            left: 0,
            top: y,
            right: self.monitor.w,
            bottom: y + 44,
        };
        let help = if self.en {
            "Drag to select   ·   Arrows to move   ·   Shift + arrows to resize   ·   Enter to confirm   ·   Esc to cancel"
        } else {
            "Выделите область   ·   Стрелки — сдвиг   ·   Shift + стрелки — размер   ·   Enter — выбрать   ·   Esc — отмена"
        };
        let mut t = wide(&format!("{} × {}   ·   {}", a.w, a.h, help));
        FillRect(dc, &label, dark);
        SetTextColor(dc, 0xffffff);
        SetBkMode(dc, TRANSPARENT as _);
        let old = SelectObject(dc, GetStockObject(DEFAULT_GUI_FONT));
        DrawTextW(
            dc,
            t.as_mut_ptr(),
            -1,
            &mut label,
            DT_CENTER | DT_WORDBREAK | DT_NOPREFIX,
        );
        SelectObject(dc, old);
        EndPaint(h, &ps);
    }
}
// Store only a UI-thread pointer for the synchronous lifetime of the popup.
unsafe extern "system" fn proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let p = GetWindowLongPtrW(h, GWLP_USERDATA) as *mut Overlay;
    if p.is_null() {
        return DefWindowProcW(h, msg, w, l);
    }
    match msg {
        WM_PAINT => {
            (*p).paint(h);
            return 0;
        }
        WM_ERASEBKGND => return 1,
        WM_CLOSE | WM_DISPLAYCHANGE | WM_RBUTTONDOWN | WM_KILLFOCUS => {
            (*p).done = Some(false);
        }
        WM_LBUTTONDOWN => {
            (*p).anchor = Some((l as i16 as i32, (l >> 16) as i16 as i32));
            (*p).drag(l);
            SetCapture(h);
        }
        WM_MOUSEMOVE if (*p).anchor.is_some() => {
            (*p).drag(l);
        }
        WM_LBUTTONUP => {
            (*p).drag(l);
            (*p).anchor = None;
            ReleaseCapture();
        }
        WM_KEYDOWN => match w as u16 {
            VK_ESCAPE => (*p).done = Some(false),
            VK_RETURN => (*p).done = Some(true),
            k => {
                let (dx, dy) = match k {
                    VK_LEFT => (-1, 0),
                    VK_RIGHT => (1, 0),
                    VK_UP => (0, -1),
                    VK_DOWN => (0, 1),
                    _ => return 0,
                };
                (*p).area = adjust(
                    (*p).area,
                    (*p).monitor,
                    dx,
                    dy,
                    GetKeyState(VK_SHIFT as i32) < 0,
                );
            }
        },
        _ => return DefWindowProcW(h, msg, w, l),
    }
    InvalidateRect(h, null(), 0);
    0
}

pub unsafe fn pick(owner: HWND, c: &Settings, m: Rect) -> Res<Option<Selection>> {
    let id = device_id(m);
    if id.is_empty() || m.w < 2 || m.h < 2 {
        return Err("GDI · monitor".into());
    }
    let area = if let Some(old) = c
        .region
        .as_ref()
        .or(c.last_region.as_ref())
        .filter(|r| r.valid(m, &id))
    {
        Rect {
            x: old.area.x - m.x,
            y: old.area.y - m.y,
            ..old.area
        }
    } else {
        let w = m.w.min(1280);
        let h = m.h.min(720);
        Rect {
            x: (m.w - w) / 2,
            y: (m.h - h) / 2,
            w,
            h,
        }
    };
    let mut state = Overlay {
        monitor: m,
        area,
        anchor: None,
        en: c.en,
        done: None,
    };
    let name = wide("CastironRegion");
    let inst = GetModuleHandleW(null());
    let class = WNDCLASSW {
        lpfnWndProc: Some(proc),
        hInstance: inst,
        lpszClassName: name.as_ptr(),
        hCursor: LoadCursorW(0, IDC_CROSS),
        ..zeroed()
    };
    if RegisterClassW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
        return Err(std::io::Error::last_os_error().into());
    }
    let h = CreateWindowExW(
        WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
        name.as_ptr(),
        name.as_ptr(),
        WS_POPUP,
        m.x,
        m.y,
        m.w,
        m.h,
        0,
        0,
        inst,
        null(),
    );
    if h == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    if SetLayeredWindowAttributes(h, 0, 133, LWA_ALPHA) == 0 {
        let err = std::io::Error::last_os_error();
        DestroyWindow(h);
        return Err(err.into());
    }
    SetLastError(0);
    if SetWindowLongPtrW(h, GWLP_USERDATA, (&mut state as *mut Overlay) as _) == 0
        && GetLastError() != 0
    {
        let e = std::io::Error::last_os_error();
        DestroyWindow(h);
        return Err(e.into());
    }
    ShowWindow(owner, SW_HIDE);
    ShowWindow(h, SW_SHOW);
    SetForegroundWindow(h);
    SetFocus(h);
    // Avoid trapping the UI behind a disabled overlay if focus was refused.
    if GetFocus() != h {
        state.done = Some(false);
    }
    while state.done.is_none() {
        let mut msg = zeroed();
        let ret = GetMessageW(&mut msg, 0, 0, 0);
        if ret <= 0 {
            if ret == 0 {
                PostQuitMessage(msg.wParam as _)
            }
            break;
        }
        if msg.message == WM_HOTKEY {
            continue;
        }
        DispatchMessageW(&msg);
    }
    SetWindowLongPtrW(h, GWLP_USERDATA, 0);
    DestroyWindow(h);
    ShowWindow(owner, SW_SHOW);
    SetForegroundWindow(owner);
    Ok((state.done == Some(true)).then(|| Selection {
        device: id,
        monitor: m,
        area: Rect {
            x: m.x + state.area.x,
            y: m.y + state.area.y,
            ..state.area
        },
    }))
}

#[test]
fn region_roundtrip_and_drag() {
    let m = Rect {
        x: -1920,
        y: 0,
        w: 1920,
        h: 1080,
    };
    let mut ov = Overlay {
        monitor: m,
        area: m,
        anchor: Some((1700, 900)),
        done: None,
        en: false,
    };
    ov.drag((181 << 16) | 421);
    assert_eq!(
        ov.area,
        Rect {
            x: 421,
            y: 181,
            w: 1280,
            h: 720
        }
    );
    ov.drag((-4i32 << 16 | 0xfffb) as isize);
    assert_eq!((ov.area.x, ov.area.y), (0, 0));
    ov.anchor = Some((1919, 1079));
    ov.drag(1079 << 16 | 1919);
    assert_eq!(
        ov.area,
        Rect {
            x: 1918,
            y: 1078,
            w: 2,
            h: 2
        }
    );
    let area = Rect {
        x: -1499,
        y: 181,
        w: 1280,
        h: 720,
    };
    let selection = Selection {
        monitor: m,
        device: "DISPLAY2".into(),
        area,
    };
    let mut c = Settings::defaults();
    c.region = Some(selection.clone());
    let mut loaded = Settings::defaults();
    loaded.apply(&c.serialize());
    assert_eq!(loaded.region.as_ref(), Some(&selection));
    assert!(!selection.valid(Rect { w: 1600, ..m }, "DISPLAY2"));
}
#[test]
fn monitor_geometry_and_identity() {
    let list = unsafe { screens() };
    for &monitor in list.iter().take(physical_count(&list)) {
        let device = device_id(monitor);
        let s = Selection {
            device,
            monitor,
            area: monitor,
        };
        assert_eq!(s.resolve(&list), Some(monitor));
        eprintln!("display {}x{} dpi={}", monitor.w, monitor.h, unsafe {
            let dc = GetDC(0);
            let dpi = GetDeviceCaps(dc, LOGPIXELSX as i32);
            ReleaseDC(0, dc);
            dpi
        });
    }
}
