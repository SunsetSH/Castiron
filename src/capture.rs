use super::*;
use std::{
    fs::File,
    io::Write,
    path::PathBuf,
    sync::mpsc::Receiver,
    time::{Duration, Instant},
};
use windows_sys::Win32::System::SystemInformation::GetLocalTime;
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}
// On pre-2004 Windows, WDA_EXCLUDEFROMCAPTURE has different semantics:
// a black box would end up in every frame. Keep that fallback disabled.
pub(crate) unsafe fn supports_exclusion() -> bool {
    use std::mem::{size_of, zeroed};
    use windows_sys::Win32::System::{
        LibraryLoader::{GetModuleHandleW, GetProcAddress},
        SystemInformation::OSVERSIONINFOW,
    };
    let module = GetModuleHandleW(wide("ntdll.dll").as_ptr());
    let Some(p) = GetProcAddress(module, b"RtlGetVersion\0".as_ptr()) else {
        return false;
    };
    let version: unsafe extern "system" fn(*mut OSVERSIONINFOW) -> i32 = std::mem::transmute(p);
    let mut v: OSVERSIONINFOW = zeroed();
    v.dwOSVersionInfoSize = size_of::<OSVERSIONINFOW>() as u32;
    version(&mut v) == 0 && v.dwBuildNumber >= 19041
}

pub(crate) unsafe fn exclude_from_capture(h: HWND) -> bool {
    supports_exclusion() && SetWindowDisplayAffinity(h, WDA_EXCLUDEFROMCAPTURE) != 0
}

pub unsafe fn screens() -> Vec<Rect> {
    unsafe extern "system" fn add(_: isize, _: isize, r: *mut RECT, l: isize) -> i32 {
        let r = *r;
        let list = &mut *(l as *mut Vec<Rect>);
        list.push(Rect {
            x: r.left,
            y: r.top,
            w: r.right - r.left,
            h: r.bottom - r.top,
        });
        1
    }
    let mut v: Vec<Rect> = vec![];
    EnumDisplayMonitors(0, std::ptr::null(), Some(add), &mut v as *mut _ as _);
    v.sort_by_key(|r| (r.x != 0 || r.y != 0, r.x, r.y));
    if v.len() != 1 {
        v.push(Rect {
            x: GetSystemMetrics(SM_XVIRTUALSCREEN),
            y: GetSystemMetrics(SM_YVIRTUALSCREEN),
            w: GetSystemMetrics(SM_CXVIRTUALSCREEN),
            h: GetSystemMetrics(SM_CYVIRTUALSCREEN),
        })
    }
    v
}
struct CursorShape {
    handle: HCURSOR,
    hotspot: (i32, i32),
    size: (i32, i32),
    mono: Option<Vec<u8>>,
}

impl CursorShape {
    unsafe fn load(handle: HCURSOR, src: Rect, w: i32, h: i32) -> Option<Self> {
        let mut icon: ICONINFO = std::mem::zeroed();
        if GetIconInfo(handle, &mut icon) == 0 {
            return None;
        }
        let mut b: BITMAP = std::mem::zeroed();
        let ok = GetObjectW(
            icon.hbmMask,
            std::mem::size_of_val(&b) as _,
            (&mut b as *mut BITMAP).cast(),
        );
        let mono = if ok != 0 && icon.hbmColor == 0 && (w < src.w || h < src.h) {
            shrink_mask(icon.hbmMask, &b, src, w, h)
        } else {
            None
        };
        DeleteObject(icon.hbmMask);
        if icon.hbmColor != 0 {
            DeleteObject(icon.hbmColor);
        } else {
            b.bmHeight /= 2;
        }
        (ok != 0 && b.bmWidth > 0 && b.bmHeight > 0).then_some(Self {
            handle,
            hotspot: (icon.xHotspot as i32, icon.yHotspot as i32),
            size: (
                (b.bmWidth * w / src.w).max(1),
                (b.bmHeight * h / src.h).max(1),
            ),
            mono,
        })
    }
}

// A nearest-neighbour reduction of a one-pixel I-beam can skip every
// visible pixel. Fold the two monochrome AND/XOR planes into one operation
// per destination pixel, preserving thin strokes and transparent margins.
unsafe fn shrink_mask(mask: HBITMAP, b: &BITMAP, src: Rect, w: i32, h: i32) -> Option<Vec<u8>> {
    if b.bmBitsPixel != 1
        || !(1..=512).contains(&b.bmWidth)
        || !(2..=1024).contains(&b.bmHeight)
        || b.bmHeight % 2 != 0
        || b.bmWidthBytes < (b.bmWidth + 7) / 8
        || b.bmWidthBytes > 512
    {
        return None;
    }
    let len = b.bmWidthBytes * b.bmHeight;
    let mut bits = vec![0u8; len as usize];
    if GetBitmapBits(mask, len, bits.as_mut_ptr().cast()) != len {
        return None;
    }
    let (sw, sh) = (b.bmWidth, b.bmHeight / 2);
    let (dw, dh) = ((sw * w / src.w).max(1), (sh * h / src.h).max(1));
    let mut ops = vec![2; (dw * dh) as usize];
    for y in 0..sh {
        for x in 0..sw {
            let bit = |row| (bits[(row * b.bmWidthBytes + x / 8) as usize] >> (7 - x % 8)) & 1;
            let op = bit(y) * 2 + bit(y + sh);
            if op != 2 {
                ops[((y * dh / sh) * dw + x * dw / sw) as usize] = op;
            }
        }
    }
    Some(ops)
}

pub(crate) fn cursor_axis(at: i32, origin: i32, hotspot: i32, source: i32, dest: i32) -> i32 {
    ((at as i64 - origin as i64 - hotspot as i64) * dest as i64).div_euclid(source as i64) as i32
}

pub struct Surface {
    cursor: Option<CursorShape>,
    #[cfg(feature = "diagnostics")]
    layered: bool,
    cursor_stage: u8,
    pub dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    data: *mut u8,
    pub w: i32,
    pub h: i32,
}
impl Surface {
    pub unsafe fn new(w: i32, h: i32) -> Res<Self> {
        if w <= 0 || h <= 0 || w > 65535 || h > 65535 || w as i64 * h as i64 > 64000000 {
            return Err("GDI · size".into());
        }
        let mut info: BITMAPINFO = std::mem::zeroed();
        let head = &mut info.bmiHeader;
        head.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as _;
        head.biWidth = w;
        head.biHeight = -h;
        head.biPlanes = 1;
        head.biBitCount = 32;
        let dc = CreateCompatibleDC(0);
        if dc == 0 {
            return Err("GDI · DC".into());
        }
        let mut p = std::ptr::null_mut();
        let bmp = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut p, 0, 0);
        if bmp == 0 {
            DeleteDC(dc);
            return Err("GDI · DIB".into());
        }
        let old = SelectObject(dc, bmp);
        SetStretchBltMode(dc, HALFTONE);
        SetBrushOrgEx(dc, 0, 0, std::ptr::null_mut());
        if old == 0 || old == -1 || p.is_null() {
            DeleteDC(dc);
            DeleteObject(bmp);
            return Err("GDI · SelectObject".into());
        }
        Ok(Self {
            cursor: None,
            #[cfg(feature = "diagnostics")]
            layered: std::env::var_os("CASTIRON_LAYERED").is_some(),
            cursor_stage: if cfg!(feature = "diagnostics") {
                std::env::var("CASTIRON_CURSOR")
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(3)
            } else {
                3
            },
            dc,
            bmp,
            old,
            data: p.cast(),
            w,
            h,
        })
    }
    #[cfg(test)]
    pub unsafe fn test_pixels_mut(&mut self) -> &mut [u8] {
        GdiFlush();
        std::slice::from_raw_parts_mut(self.data, (self.w * self.h * 4) as _)
    }
    pub unsafe fn pixels(&self) -> &[u8] {
        GdiFlush();
        self.synced_pixels()
    }
    // Only for a DIB that has not been drawn into since its last GdiFlush.
    unsafe fn synced_pixels(&self) -> &[u8] {
        std::slice::from_raw_parts(self.data, (self.w * self.h * 4) as _)
    }
    // Extend only the captured pixels, after drawing the cursor. Never read outside r.
    pub(crate) unsafe fn pad_edges(&mut self, r: Rect) {
        if self.w <= r.w && self.h <= r.h {
            return;
        }
        debug_assert!((0..=1).contains(&(self.w - r.w)) && (0..=1).contains(&(self.h - r.h)));
        GdiFlush();
        let stride = self.w as usize * 4;
        let end = stride * r.h as usize;
        let pixels = std::slice::from_raw_parts_mut(self.data, stride * self.h as usize);
        if self.w > r.w {
            for row in pixels[..end].chunks_exact_mut(stride) {
                row.copy_within(stride - 8..stride - 4, stride - 4);
            }
        }
        if self.h > r.h {
            pixels.copy_within(end - stride..end, end);
        }
    }
    unsafe fn grab(&mut self, r: Rect) -> Res<()> {
        let src = GetDC(0);
        if src == 0 {
            return Err("GDI · GetDC".into());
        }
        let ok = self.copy_from_dc(src, r);
        ReleaseDC(0, src);
        if ok == 0 {
            return Err("GDI · BitBlt".into());
        }
        self.draw_cursor(r);
        Ok(())
    }
    pub unsafe fn copy_from_dc(&mut self, src: HDC, r: Rect) -> i32 {
        // CAPTUREBLT makes the physical pointer blink on some display drivers.
        // The regular executable never requests it, including for still images.
        let rop = SRCCOPY;
        #[cfg(feature = "diagnostics")]
        let rop = if self.layered { rop | CAPTUREBLT } else { rop };
        if (0..=1).contains(&(self.w - r.w)) && (0..=1).contains(&(self.h - r.h)) {
            BitBlt(self.dc, 0, 0, r.w, r.h, src, r.x, r.y, rop)
        } else {
            StretchBlt(self.dc, 0, 0, self.w, self.h, src, r.x, r.y, r.w, r.h, rop)
        }
    }
    unsafe fn draw_cursor(&mut self, r: Rect) {
        if self.cursor_stage == 0 {
            return;
        }
        let mut c: CURSORINFO = std::mem::zeroed();
        c.cbSize = std::mem::size_of_val(&c) as _;
        if GetCursorInfo(&mut c) == 0 || c.flags != CURSOR_SHOWING || self.cursor_stage == 1 {
            self.cursor = None;
            return;
        }
        self.overlay_cursor(r, c.hCursor, c.ptScreenPos);
    }
    unsafe fn overlay_cursor(&mut self, r: Rect, handle: HCURSOR, pos: POINT) {
        if self.cursor.as_ref().map(|v| v.handle) != Some(handle) {
            self.cursor = CursorShape::load(handle, r, self.w.min(r.w), self.h.min(r.h));
        }
        if let Some(icon) = &self.cursor {
            if self.cursor_stage == 2 {
                return;
            }
            let x = cursor_axis(pos.x, r.x, icon.hotspot.0, r.w, self.w.min(r.w));
            let y = cursor_axis(pos.y, r.y, icon.hotspot.1, r.h, self.h.min(r.h));
            let (width, height) = icon.size;
            if x < self.w && y < self.h && x > -width && y > -height {
                if let Some(ops) = &icon.mono {
                    GdiFlush();
                    let pixels =
                        std::slice::from_raw_parts_mut(self.data, (self.w * self.h * 4) as usize);
                    for row in (-y).max(0)..height.min(self.h - y) {
                        for col in (-x).max(0)..width.min(self.w - x) {
                            let off = (((row + y) * self.w + x + col) * 4) as usize;
                            let rgb = &mut pixels[off..off + 3];
                            match ops[(row * width + col) as usize] {
                                0 => rgb.fill(0),
                                1 => rgb.fill(255),
                                3 => rgb.iter_mut().for_each(|c| *c = !*c),
                                _ => {}
                            }
                        }
                    }
                    return;
                }
                DrawIconEx(self.dc, x, y, handle, width, height, 0, 0, DI_NORMAL);
            }
        }
    }
}
impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bmp);
            DeleteDC(self.dc);
        }
    }
}
pub fn create(dir: &std::path::Path, ext: &str) -> Res<(File, PathBuf)> {
    std::fs::create_dir_all(dir)?;
    let mut t = unsafe { std::mem::zeroed() };
    unsafe { GetLocalTime(&mut t) };
    let stem = format!(
        "Castiron_{:04}-{:02}-{:02}_{:02}-{:02}-{:02}_{:03}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds
    );
    for i in 0..1000 {
        let path = dir.join(if i == 0 {
            format!("{stem}.{ext}")
        } else {
            format!("{stem}_{i}.{ext}")
        });
        match File::options().write(true).create_new(true).open(&path) {
            Ok(f) => return Ok((f, path)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e.into()),
        }
    }
    Err("Castiron · filename".into())
}
pub unsafe fn image(s: &Surface, file: File, jpeg: bool) -> Res<()> {
    let mut f = std::io::BufWriter::new(file);
    if jpeg {
        jpeg_encoder::Encoder::new(&mut f, 92).encode(
            s.pixels(),
            s.w as _,
            s.h as _,
            jpeg_encoder::ColorType::Bgra,
        )?
    } else {
        let mut enc = png::Encoder::new(&mut f, s.w as _, s.h as _);
        enc.set_color(png::ColorType::Rgb);
        enc.set_compression(png::Compression::Fast);
        let mut writer = enc.write_header()?;
        let mut stream = writer.stream_writer_with_size(65536)?;
        let mut row = vec![0; s.w as usize * 3];
        for line in s.pixels().chunks_exact(s.w as usize * 4) {
            for (a, b) in row.chunks_exact_mut(3).zip(line.chunks_exact(4)) {
                a.copy_from_slice(&[b[2], b[1], b[0]])
            }
            stream.write_all(&row)?;
        }
        stream.finish()?;
        writer.finish()?;
    }
    f.flush()?;
    Ok(())
}
pub unsafe fn shot(cfg: &Settings, r: Rect) -> Res<PathBuf> {
    let mut s = Surface::new(r.w, r.h)?;
    #[cfg(feature = "diagnostics")]
    if std::env::var_os("CASTIRON_SYNTHETIC").is_some() {
        PatBlt(s.dc, 0, 0, s.w, s.h, WHITENESS);
        return save_photo(cfg, &s);
    }
    s.grab(r)?;
    save_photo(cfg, &s)
}
unsafe fn save_photo(cfg: &Settings, s: &Surface) -> Res<PathBuf> {
    let ext = if cfg.jpeg {
        "partial.jpg"
    } else {
        "partial.png"
    };
    let (f, path) = create(&cfg.dirs[1], ext)?;
    image(s, f, cfg.jpeg)
        .and_then(|_| publish(&path))
        .map_err(|e| {
            let partial = cfg.tr("Незавершённый файл", "Incomplete file");
            format!("{e}\n{partial} · {}", path.display()).into()
        })
}
enum Output {
    Mp4(mp4::Mp4),
    Avi(avi::Avi),
}
impl Output {
    unsafe fn open(c: &Settings, s: Spec) -> Res<(Self, PathBuf)> {
        let (f, path) = create(
            &c.dirs[0],
            if c.mp4 { "partial.mp4" } else { "partial.avi" },
        )?;
        let result = if c.mp4 {
            drop(f);
            mp4::Mp4::new(&path.to_string_lossy(), s).map(Self::Mp4)
        } else {
            avi::Avi::new(f, s).map(Self::Avi).map_err(Into::into)
        };
        result
            .map(|o| (o, path.clone()))
            .map_err(|e| format!("{e}\n{}", path.display()).into())
    }
    unsafe fn finish(self) -> Res<()> {
        match self {
            Self::Mp4(m) => m.finish(),
            Self::Avi(a) => Ok(a.finish()?),
        }
    }
}

/// Optional visual A/B check. Discards every frame, never opens an output or audio device.
#[cfg(feature = "diagnostics")]
pub unsafe fn cursor_test() -> Res<()> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE};
    let c = Settings::load();
    let monitor = screens()[0];
    let spec = c.spec(monitor);
    let title = wide("Castiron · Cursor");
    let help=c.tr(
        "Проверка займёт около 30 секунд. Подвигайте мышью и посмотрите, в каком режиме мигает указатель.\n\nПрограмма читает основной экран без сохранения. Звук выключен. Esc завершает проверку.\n\nЗапустить?",
        "Move the mouse and note which mode makes the pointer flicker. The check takes about 30 seconds.\n\nThe primary display is read in memory only. No files or audio. Press Esc to stop.\n\nStart?");
    if MessageBoxW(
        0,
        wide(help).as_ptr(),
        title.as_ptr(),
        MB_OKCANCEL | MB_ICONINFORMATION,
    ) != IDOK
    {
        return Ok(());
    }
    const SS_CENTER: u32 = 1;
    const SS_CENTERIMAGE: u32 = 512;
    let h = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
        wide("STATIC").as_ptr(),
        title.as_ptr(),
        WS_POPUP | WS_VISIBLE | SS_CENTER | SS_CENTERIMAGE,
        monitor.x + 16,
        monitor.y + 16,
        470.min(monitor.w - 16),
        58,
        0,
        0,
        0,
        std::ptr::null(),
    );
    if h == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    struct Banner(HWND);
    impl Drop for Banner {
        fn drop(&mut self) {
            unsafe {
                DestroyWindow(self.0);
            }
        }
    }
    let _banner = Banner(h);
    let modes = [
        (true, true, 3, c.tr("Захват как в 1.1", "1.1 capture")),
        (false, true, 3, c.tr("Захват 1.2", "1.2 capture")),
        (false, true, 0, c.tr("Только экран", "Display only")),
        (
            false,
            true,
            1,
            c.tr("Экран и позиция", "Display and position"),
        ),
        (false, true, 2, c.tr("Экран и форма", "Display and shape")),
        (
            true,
            false,
            0,
            c.tr("Исходный размер · CAPTUREBLT", "Native size · CAPTUREBLT"),
        ),
        (
            false,
            false,
            0,
            c.tr("Исходный размер · SRCCOPY", "Native size · SRCCOPY"),
        ),
    ];
    for (i, (layered, scaled, stage, label)) in modes.into_iter().enumerate() {
        let (w, hgt) = if scaled {
            (spec.w as i32, spec.h as i32)
        } else {
            (monitor.w, monitor.h)
        };
        let mut dst = Surface::new(w, hgt)?;
        dst.layered = layered;
        dst.cursor_stage = stage;
        let caption = format!(
            "{} / {}    {}    {} × {}    Esc",
            i + 1,
            modes.len(),
            label,
            w,
            hgt
        );
        SetWindowTextW(h, wide(&caption).as_ptr());
        UpdateWindow(h);
        let start = Instant::now();
        for frame in 1..=4 * spec.fps {
            let mut msg = std::mem::zeroed();
            while PeekMessageW(&mut msg, 0, 0, 0, PM_REMOVE) != 0 {
                DispatchMessageW(&msg);
            }
            if GetAsyncKeyState(VK_ESCAPE as i32) < 0 || IsWindow(h) == 0 {
                return Ok(());
            }
            if i == 0 {
                dst.cursor = None;
            }
            dst.grab(monitor)?;
            GdiFlush();
            std::thread::sleep(
                Duration::from_secs_f64(frame as f64 / spec.fps as f64)
                    .saturating_sub(start.elapsed()),
            );
            if start.elapsed().as_secs() >= 4 {
                break;
            }
        }
    }
    Ok(())
}

// Opt-in physical pointer check. Only the fixed test window's rectangle is
// read. It never opens a writer or audio device, even with saved preferences.
#[cfg(feature = "diagnostics")]
pub unsafe fn cursor_soak() -> Res<()> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE};
    let cfg = Settings::defaults();
    let title = wide("Castiron · 1.2");
    let description=cfg.tr(
        "Две проверки по 2 минуты. Двигайте стрелку над окном и текстом. Сравните режимы A и B.\n\nПрограмма читает область окна только в память. Не перекрывайте её другими окнами. Звук и запись в файл выключены. Esc завершает проверку.\n\nНачать?",
        "Two 2-minute passes. Move the pointer over the window and the text. Compare A and B.\n\nOnly the test rectangle is read into memory. Keep it unobstructed. No files or audio. Esc stops the test.\n\nStart?");
    if MessageBoxW(
        0,
        wide(description).as_ptr(),
        title.as_ptr(),
        MB_OKCANCEL | MB_ICONINFORMATION,
    ) != IDOK
    {
        return Ok(());
    }
    let (w, h) = (
        800.min(GetSystemMetrics(SM_CXSCREEN)),
        450.min(GetSystemMetrics(SM_CYSCREEN)),
    );
    if w < 320 || h < 240 {
        return Err("GDI · size".into());
    }
    let x = (GetSystemMetrics(SM_CXSCREEN) - w) / 2;
    let y = (GetSystemMetrics(SM_CYSCREEN) - h) / 2;
    let window = CreateWindowExW(
        WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
        wide("STATIC").as_ptr(),
        title.as_ptr(),
        WS_POPUP | WS_VISIBLE | 1 | 512,
        x,
        y,
        w,
        h,
        0,
        0,
        0,
        std::ptr::null(),
    );
    if window == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    struct Guard(HWND);
    impl Drop for Guard {
        fn drop(&mut self) {
            unsafe {
                DestroyWindow(self.0);
            }
        }
    }
    let _guard = Guard(window);
    let tip = wide(cfg.tr(
        "Проведите курсором по этой строке и верните его на фон",
        "Move the pointer over this text, then back to the background",
    ));
    let edit = CreateWindowExW(
        WS_EX_CLIENTEDGE,
        wide("EDIT").as_ptr(),
        tip.as_ptr(),
        WS_CHILD | WS_VISIBLE | ES_READONLY as u32 | ES_CENTER as u32,
        12,
        h * 3 / 4,
        w - 24,
        42,
        window,
        0,
        0,
        std::ptr::null(),
    );
    if edit == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let region = Rect { x, y, w, h };
    let start = Instant::now();
    for (i, (label, div, fps)) in [("A", 1, 15), ("B", 2, 30)].into_iter().enumerate() {
        let mut dst = Surface::new(w / div, h / div)?;
        dst.layered = false;
        dst.cursor_stage = 3;
        let end = Duration::from_secs(120 * (i + 1) as u64);
        let mut left = 0;
        while start.elapsed() < end {
            let tick = Instant::now();
            let mut msg = std::mem::zeroed();
            while PeekMessageW(&mut msg, 0, 0, 0, PM_REMOVE) != 0 {
                DispatchMessageW(&msg);
            }
            let mut bounds: RECT = std::mem::zeroed();
            if GetAsyncKeyState(VK_ESCAPE as i32) < 0
                || IsWindowVisible(window) == 0
                || GetWindowRect(window, &mut bounds) == 0
                || (bounds.left, bounds.top, bounds.right, bounds.bottom) != (x, y, x + w, y + h)
            {
                return Ok(());
            }
            let remaining = end
                .saturating_sub(start.elapsed())
                .as_millis()
                .div_ceil(1000);
            if left != remaining {
                left = remaining;
                let label = format!(
                    "{label}    {} × {}    {fps} fps    {left} s    Esc",
                    dst.w, dst.h
                );
                SetWindowTextW(window, wide(&label).as_ptr());
                UpdateWindow(window);
            }
            if start.elapsed() >= end {
                break;
            }
            dst.grab(region)?;
            GdiFlush();
            std::thread::sleep(
                Duration::from_micros(1_000_000 / fps).saturating_sub(tick.elapsed()),
            );
        }
    }
    Ok(())
}

pub struct Saved {
    pub path: PathBuf,
    pub parts: usize,
}
pub unsafe fn record(c: &Settings, r: Rect, stop: Receiver<()>, hwnd: isize) -> Res<Saved> {
    #[cfg(feature = "diagnostics")]
    if std::env::var_os("CASTIRON_SYNTHETIC").is_some() {
        return record_from(c, r, stop, hwnd, |s| {
            PatBlt(s.dc, 0, 0, s.w, s.h, WHITENESS);
            Ok(())
        });
    }
    record_from(c, r, stop, hwnd, |surface| surface.grab(r))
}
pub(crate) fn publish(path: &std::path::Path) -> Res<PathBuf> {
    use windows_sys::Win32::Storage::FileSystem::MoveFileW;
    let base = path.with_extension("");
    let stem = base.file_stem().ok_or("filename")?.to_string_lossy();
    let ext = path.extension().ok_or("extension")?.to_string_lossy();
    for i in 0..1000 {
        let name = if i == 0 {
            format!("{stem}.{ext}")
        } else {
            format!("{stem}_{i}.{ext}")
        };
        let dest = path.with_file_name(name);
        if unsafe {
            MoveFileW(
                wide(&path.to_string_lossy()).as_ptr(),
                wide(&dest.to_string_lossy()).as_ptr(),
            )
        } != 0
        {
            return Ok(dest);
        }
        let e = std::io::Error::last_os_error();
        if e.kind() != std::io::ErrorKind::AlreadyExists {
            return Err(e.into());
        }
    }
    Err("Castiron · filename".into())
}

struct Space {
    recent: [u64; 4],
    last: u64,
    count: usize,
    warned: bool,
}
impl Space {
    fn sample(&mut self, total: u64) -> u64 {
        self.recent[self.count % 4] = total.saturating_sub(self.last);
        self.last = total;
        self.count += 1;
        *self.recent.iter().max().unwrap()
    }
    // A sink can expose only a file header, then flush several seconds at once.
    // Keep its target until we have at least two substantive writes in the window.
    fn estimate(&self, target: u64) -> u64 {
        let n = self.count.min(self.recent.len());
        if n == 0 || (target != 0 && self.recent.iter().filter(|&&x| x > 4096).count() < 2) {
            return target;
        }
        self.recent.iter().sum::<u64>() / n as u64
    }
    fn check(&mut self, c: &Settings, hwnd: HWND, rate: u64) -> Res<()> {
        let mut available = 0;
        let ok = unsafe {
            windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
                wide(&c.dirs[0].to_string_lossy()).as_ptr(),
                &mut available,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        // Two check intervals plus slack for the AVI index and pending writes.
        let reserve = (64 * 1024 * 1024).max(rate * 2 + 8 * 1024 * 1024);
        if available <= reserve {
            return Err(c.tr("Недостаточно места на диске", "Low disk space").into());
        }
        if rate > 0 {
            let seconds = (available - reserve) / rate;
            if hwnd != 0 && (seconds <= 60 || self.warned) {
                unsafe {
                    PostMessageW(
                        hwnd,
                        WM_APP + 5,
                        seconds.min(61) as usize,
                        self.warned as isize,
                    );
                    self.warned = seconds <= 60;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
thread_local! {
    // Small synthetic segments exercise rollover without gigabytes of output.
    static SEGMENT:std::cell::Cell<(u64,bool)>=const{std::cell::Cell::new((0,false))};
    pub(crate) static SYNTHETIC_AUDIO:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};
    static FAIL_CLOSE:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};
}
struct Part {
    output: Output,
    path: PathBuf,
    frames: u64,
    failed: bool,
}
impl Part {
    unsafe fn open(c: &Settings, s: Spec) -> Res<Self> {
        let (output, path) = Output::open(c, s)?;
        Ok(Self {
            output,
            path,
            frames: 0,
            failed: false,
        })
    }
    unsafe fn frame(&mut self, px: &[u8], pcm: &[u8], repeat: bool) -> Res<()> {
        self.failed = true;
        match &mut self.output {
            Output::Mp4(m) => m.frame(px, pcm, repeat)?,
            Output::Avi(a) => a.frame(px, pcm, repeat)?,
        }
        self.frames += 1;
        self.failed = false;
        Ok(())
    }
    fn full(&self) -> bool {
        #[cfg(test)]
        if SEGMENT.with(|limit| limit.get().0 != 0 && self.frames >= limit.get().0) {
            return true;
        }
        matches!(&self.output,Output::Avi(a) if a.full())
    }
    unsafe fn close(self, c: &Settings) -> Res<PathBuf> {
        let _timer = metrics::timer(metrics::FINISH);
        let partial = c.tr("Незавершённый файл", "Incomplete file");
        let path = self.path;
        let closed = self.output.finish();
        #[cfg(test)]
        let closed = if FAIL_CLOSE.with(|flag| flag.get()) {
            Err("simulated finalize failure".into())
        } else {
            closed
        };
        if let Err(e) = closed {
            return Err(format!("{partial} · {}\n{e}", path.display()).into());
        }
        if self.failed || self.frames == 0 {
            return Err(format!("{partial} · {}", path.display()).into());
        }
        publish(&path).map_err(|e| format!("{e}\n{partial} · {}", path.display()).into())
    }
}
pub unsafe fn record_from(
    c: &Settings,
    r: Rect,
    stop: Receiver<()>,
    hwnd: isize,
    mut grab: impl FnMut(&mut Surface) -> Res<()>,
) -> Res<Saved> {
    use windows::Win32::System::Com::*;
    #[cfg(test)]
    let first = metrics::timer(metrics::FIRST);
    CoInitializeEx(None, COINIT_MULTITHREADED)?;
    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            unsafe { CoUninitialize() }
        }
    }
    let _guard = Guard;
    let s = c.spec(r);
    #[cfg(test)]
    let s = Spec {
        audio: s.audio || SYNTHETIC_AUDIO.with(|v| v.get()),
        ..s
    };
    if c.mp4 {
        mp4::libraries().map_err(|_| {
            c.tr(
                "Media Foundation недоступна. Выберите AVI",
                "Media Foundation unavailable. Select AVI",
            )
        })?;
    }
    let mut surface = Surface::new(s.w as _, s.h as _)?;
    let mut previous = Surface::new(s.w as _, s.h as _)?;
    let mut mixer = audio::Mixer::open(c.sound, c.mic)?;
    std::fs::create_dir_all(&c.dirs[0])?;
    let mut space = Space {
        recent: [0; 4],
        last: 0,
        count: 0,
        warned: false,
    };
    let target_rate = if c.mp4 {
        video::target_bytes(s.bitrate, s.audio)
    } else {
        0
    };
    space.check(c, hwnd, target_rate)?;
    let mut completed_bytes = 0;
    let mut late_count = 0;
    let mut part = Some(Part::open(c, s)?);
    let mut parts = 0;
    let mut last = None;
    let mut pcm = Vec::new();
    let fps = s.fps as u64;
    let result = (|| -> Res<()> {
        let mut capture = |dst: &mut Surface| -> Res<()> {
            let _timer = metrics::timer(metrics::GRAB);
            grab(dst)?;
            dst.pad_edges(r);
            Ok(())
        };
        capture(&mut surface)?;
        mixer.start()?;
        let start = Instant::now();
        // Allow the last audio packet for each interval to reach the mixer.
        let lead = Duration::from_millis(if s.audio { 40 } else { 0 });
        #[cfg(test)]
        drop(first);
        if hwnd != 0 {
            PostMessageW(hwnd, WM_APP + 4, 0, 0);
        }
        let mut n = 0u64;
        loop {
            let due = Duration::from_nanos((n + 1) * 1_000_000_000 / fps);
            let done = !matches!(
                stop.recv_timeout((due + lead).saturating_sub(start.elapsed())),
                Err(std::sync::mpsc::RecvTimeoutError::Timeout)
            );
            let elapsed = if done {
                start.elapsed()
            } else {
                start.elapsed().saturating_sub(lead)
            };
            let target = ((elapsed.as_nanos() * fps as u128 / 1_000_000_000) as u64).max(n + 1);
            if target - n > 5 * fps {
                return Err(c
                    .tr(
                        "Запись прервана после задержки",
                        "Recording interrupted after a long delay",
                    )
                    .into());
            }
            let px = surface.pixels();
            // The previous surface has already been flushed before the swap.
            let prior = (n > 0).then(|| previous.synced_pixels());
            let still = {
                let _timer = metrics::timer(metrics::COMPARE);
                prior == Some(px)
            };
            while n < target {
                if part.is_none() {
                    #[cfg(test)]
                    if SEGMENT.with(|limit| limit.get().1) {
                        return Err("simulated rollover failure".into());
                    }
                    part = Some(Part::open(c, s)?);
                }
                let p = part.as_mut().unwrap();
                mixer.read((48000 / s.fps) as _, &mut pcm)?;
                #[cfg(test)]
                if SYNTHETIC_AUDIO.with(|v| v.get()) {
                    // Click at every whole second. The synthetic source never starts WASAPI.
                    assert!(!c.sound && !c.mic);
                    pcm.resize((48000 / s.fps * 4) as usize, 0);
                    if n % fps == 0 {
                        for pair in pcm[..480 * 4].chunks_exact_mut(4) {
                            pair.copy_from_slice(&[0, 32, 0, 32]);
                        }
                    }
                }
                let late = n + 1 < target;
                let data = if late { prior.unwrap_or(px) } else { px };
                p.frame(data, &pcm, p.frames != 0 && (late || still))?;
                metrics::frame(late, !late && still);
                n += 1;
                late_count += isize::from(late && !done);
                if n % fps == 0 && !done {
                    let total = match &p.output {
                        Output::Avi(a) => completed_bytes + a.bytes(),
                        Output::Mp4(_) => p
                            .path
                            .metadata()
                            .map_or(space.last, |m| m.len().max(space.last)),
                    };
                    let peak = space.sample(total);
                    space.check(c, hwnd, peak.max(target_rate))?;
                    if hwnd != 0 {
                        let rate = video::mb_min(space.estimate(target_rate));
                        PostMessageW(hwnd, WM_APP + 6, rate as usize, late_count);
                    }
                    late_count = 0;
                }
                if p.full() && !(done && n == target) {
                    if let Output::Avi(a) = &p.output {
                        completed_bytes += a.bytes();
                    }
                    last = Some(part.take().unwrap().close(c)?);
                    parts += 1;
                }
            }
            if done {
                break;
            }
            std::mem::swap(&mut previous, &mut surface);
            capture(&mut surface)?;
        }
        Ok(())
    })();
    drop(mixer);
    let closed = part.map(|p| p.close(c)).transpose();
    let mut errors = Vec::new();
    if let Err(e) = result {
        errors.push(e.to_string());
    }
    match closed {
        Ok(Some(path)) => {
            last = Some(path);
            parts += 1;
        }
        Ok(None) => {}
        Err(e) => errors.push(e.to_string()),
    }
    if !errors.is_empty() {
        if let Some(path) = last {
            errors.push(format!(
                "{} ({parts}) · {}",
                c.tr("Сохранено", "Saved"),
                path.display()
            ));
        }
        return Err(errors.join("\n").into());
    }
    Ok(Saved {
        path: last.ok_or("Castiron · file")?,
        parts,
    })
}

#[cfg(test)]
mod fault_tests {
    use super::*;
    fn run(mp4: bool, split: u64, fail: bool) -> Res<Saved> {
        SEGMENT.with(|s| s.set((split, fail)));
        FAIL_CLOSE.with(|s| s.set(mp4));
        let mut c = Settings::defaults();
        c.mp4 = mp4;
        c.en = true;
        c.dirs[0] = std::env::current_dir()?.join("target/samples/faults");
        let (tx, rx) = std::sync::mpsc::channel();
        let mut n = 0;
        let result = unsafe {
            record_from(
                &c,
                Rect {
                    x: 0,
                    y: 0,
                    w: 320,
                    h: 240,
                },
                rx,
                0,
                |s| {
                    PatBlt(s.dc, 0, 0, 320, 240, WHITENESS);
                    n += 1;
                    if n == 4 {
                        tx.send(())?
                    }
                    Ok(())
                },
            )
        };
        SEGMENT.with(|s| s.set((0, false)));
        FAIL_CLOSE.with(|s| s.set(false));
        result
    }
    #[test]
    fn failed_finalize_retains_partial() {
        let e = run(true, 0, false).err().unwrap().to_string();
        assert!(
            e.contains("simulated finalize failure")
                && e.contains(".partial.mp4")
                && !e.contains("Saved")
        );
    }
    #[test]
    fn split_and_failed_rollover() {
        let saved = run(false, 2, false).unwrap();
        assert_eq!(saved.parts, 2);
        assert!(saved.path.is_file());
        let e = run(false, 2, true).err().unwrap().to_string();
        assert!(e.contains("Saved (1)") && e.contains("simulated rollover failure"));
    }
    #[test]
    fn disk_rate_keeps_recent_peak() {
        let mut s = Space {
            recent: [0; 4],
            last: 0,
            count: 0,
            warned: false,
        };
        for (total, peak) in [
            (20, 20),
            (80, 60),
            (90, 60),
            (100, 60),
            (110, 60),
            (120, 10),
        ] {
            assert_eq!(s.sample(total), peak);
        }
        assert_eq!(s.estimate(0), 10);
        assert_eq!(s.estimate(1_000_000), 1_000_000);
        s.sample(500_120);
        s.sample(1_000_120);
        assert_eq!(s.estimate(1_000_000), 250_005);
    }
}

// Draw standard system icons on a synthetic background. No desktop pixels
// or real cursor positions are acquired.
#[test]
fn cursor_frames() {
    unsafe {
        use windows::Win32::System::Com::*;
        CoInitializeEx(None, COINIT_MULTITHREADED).unwrap();
        let dir = std::env::current_dir()
            .unwrap()
            .join("target/samples/cursor");
        std::fs::create_dir_all(&dir).unwrap();
        let mut cfg = Settings::defaults();
        cfg.dirs[1] = dir.clone();
        let arrow = LoadCursorW(0, IDC_ARROW);
        let beam = LoadCursorW(0, IDC_IBEAM);
        assert_ne!(arrow, 0);
        assert_ne!(beam, 0);
        for scale in [1, 2] {
            let spec = Spec {
                w: 640,
                h: 360,
                fps: if scale == 1 { 15 } else { 30 },
                compression: video::Compression::full_color(90),
                bitrate: 4_000_000,
                audio: false,
            };
            let r = Rect {
                x: -1920,
                y: -240,
                w: 640 * scale,
                h: 360 * scale,
            };
            let mut output = Surface::new(640, 360).unwrap();
            let mut expected = Surface::new(640, 360).unwrap();
            let mut avi = avi::Avi::new(
                File::create(dir.join(format!("cursor-{scale}.avi"))).unwrap(),
                spec,
            )
            .unwrap();
            let mut mp4 = mp4::Mp4::new(
                dir.join(format!("cursor-{scale}.mp4")).to_str().unwrap(),
                spec,
            )
            .unwrap();
            for i in 0..30 {
                let icon = if (10..20).contains(&i) { beam } else { arrow };
                let shape = CursorShape::load(icon, r, r.w, r.h).unwrap();
                let x = if i == 29 { 640 } else { 32 + i * 18 };
                let y = 128;
                let pos = POINT {
                    x: r.x + x * scale + shape.hotspot.0,
                    y: r.y + y * scale + shape.hotspot.1,
                };
                output.test_pixels_mut().fill(112);
                expected.test_pixels_mut().fill(112);
                output.overlay_cursor(r, icon, pos);
                assert_ne!(
                    DrawIconEx(
                        expected.dc,
                        x,
                        y,
                        icon,
                        shape.size.0 / scale,
                        shape.size.1 / scale,
                        0,
                        0,
                        DI_NORMAL
                    ),
                    0
                );
                if scale == 1 || icon == arrow {
                    assert!(output.pixels() == expected.pixels());
                }
                assert_eq!(
                    output.pixels().chunks_exact(4).all(|p| p[..3] == [112; 3]),
                    i == 29
                );
                if i == 15 {
                    cfg.jpeg = scale == 2;
                    let path = save_photo(&cfg, &output).unwrap();
                    assert!(!path.to_string_lossy().contains(".partial."));
                    assert!(path.is_file());
                }
                avi.frame(output.pixels(), &[], false).unwrap();
                mp4.frame(output.pixels(), &[], false).unwrap();
            }
            avi.finish().unwrap();
            mp4.finish().unwrap();
        }
        CoUninitialize();
    }
}

#[test]
fn unavailable_mp4_does_not_affect_avi_or_png() {
    unsafe {
        let mut cfg = Settings::defaults();
        cfg.en = true;
        let dir = std::env::current_dir()
            .unwrap()
            .join("target/samples/no-mf")
            .join(std::process::id().to_string());
        cfg.dirs = [dir.clone(), dir.clone()];
        let count = || dir.read_dir().map(|files| files.count()).unwrap_or(0);
        let before = count();
        let r = Rect {
            x: 0,
            y: 0,
            w: 320,
            h: 240,
        };
        let record = |cfg: &Settings| {
            let (tx, rx) = std::sync::mpsc::channel();
            tx.send(()).unwrap();
            record_from(cfg, r, rx, 0, |s| {
                PatBlt(s.dc, 0, 0, s.w, s.h, WHITENESS);
                Ok(())
            })
        };
        mp4::SIMULATE_MISSING.with(|v| v.set(true));
        cfg.mp4 = true;
        assert!(record(&cfg)
            .err()
            .unwrap()
            .to_string()
            .contains("Media Foundation"));
        assert_eq!(count(), before);
        cfg.mp4 = false;
        assert!(record(&cfg).unwrap().path.is_file());
        let image = Surface::new(320, 240).unwrap();
        assert!(save_photo(&cfg, &image).unwrap().is_file());
        assert_eq!(count(), before + 2);
        mp4::SIMULATE_MISSING.with(|v| v.set(false));
    }
}
