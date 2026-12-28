use super::*;
use std::{
    cell::RefCell,
    collections::VecDeque,
    mem::{size_of, zeroed},
    path::PathBuf,
    ptr::null,
    sync::mpsc::{self, Sender},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    System::{LibraryLoader::GetModuleHandleW, Threading::CreateMutexW},
    UI::{Input::KeyboardAndMouse::*, Shell::*},
};
const TRAY: u32 = WM_APP + 1;
const FINISHED: u32 = WM_APP + 2;
const EXIT: u32 = WM_APP + 3;
const LOW_SPACE: u32 = WM_APP + 5;
const STARTED: u32 = WM_APP + 4;
const LEAVE: u32 = 0x2a3;
type Job = JoinHandle<Result<Saved, String>>;
thread_local! {
 static EVENTS:RefCell<VecDeque<(u32,usize,isize)>>=const{RefCell::new(VecDeque::new())};
 static CANVAS:RefCell<Option<Surface>>=const{RefCell::new(None)};
 static TRAY_RESET:std::cell::Cell<u32>=const{std::cell::Cell::new(0)};
}
const WINDOW_STYLE: u32 = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;

fn client_size(dpi: i32, work: RECT, border: (i32, i32)) -> (i32, i32) {
    let available_w = (work.right - work.left - border.0 - 8).max(1);
    let available_h = (work.bottom - work.top - border.1 - 8).max(1);
    let scale = dpi
        .max(64)
        .min(available_w * 96 / W)
        .min(available_h * 96 / H)
        .max(1);
    (W * scale / 96, H * scale / 96)
}

unsafe fn window_size(dpi: i32, work: RECT) -> (i32, i32, i32, i32) {
    use windows_sys::Win32::System::LibraryLoader::GetProcAddress;
    let mut bounds: RECT = zeroed();
    let user = GetModuleHandleW(wide("user32.dll").as_ptr());
    let adjusted =
        GetProcAddress(user, b"AdjustWindowRectExForDpi\0".as_ptr()).is_some_and(|addr| {
            let adjust: unsafe extern "system" fn(*mut RECT, u32, i32, u32, u32) -> i32 =
                std::mem::transmute(addr);
            adjust(&mut bounds, WINDOW_STYLE, 0, 0, dpi as u32) != 0
        });
    if !adjusted {
        bounds = zeroed();
        AdjustWindowRect(&mut bounds, WINDOW_STYLE, 0);
    }
    let border = (bounds.right - bounds.left, bounds.bottom - bounds.top);
    let (w, h) = client_size(dpi, work, border);
    (w, h, w + border.0, h + border.1)
}

unsafe extern "system" fn proc(h: HWND, msg: u32, w: usize, l: isize) -> isize {
    match msg {
        WM_PAINT => {
            let mut ps = zeroed();
            let dc = BeginPaint(h, &mut ps);
            CANVAS.with(|slot| {
                if let Some(s) = slot.borrow().as_ref() {
                    BitBlt(dc, 0, 0, s.w, s.h, s.dc, 0, 0, SRCCOPY);
                }
            });
            EndPaint(h, &ps);
            0
        }
        WM_ERASEBKGND => 1,
        WM_DPICHANGED if l != 0 => {
            // lParam is owned by Windows and expires when this callback returns.
            let proposed = *(l as *const RECT);
            let mut info: MONITORINFO = zeroed();
            info.cbSize = size_of::<MONITORINFO>() as u32;
            if GetMonitorInfoW(
                MonitorFromRect(&proposed, MONITOR_DEFAULTTONEAREST),
                &mut info,
            ) != 0
            {
                let work = info.rcWork;
                let (_, _, ww, hh) = window_size((w & 65535) as i32, work);
                let x = proposed
                    .left
                    .clamp(work.left, (work.right - ww).max(work.left));
                let y = proposed
                    .top
                    .clamp(work.top, (work.bottom - hh).max(work.top));
                SetWindowPos(h, 0, x, y, ww, hh, SWP_NOACTIVATE | SWP_NOZORDER);
            }
            0
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        WM_CLOSE => {
            PostMessageW(h, EXIT, 0, 0);
            0
        }
        WM_SIZE | WM_MOUSEMOVE | LEAVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_KEYDOWN
        | WM_SYSKEYDOWN | WM_HOTKEY | WM_TIMER | WM_KILLFOCUS | WM_DISPLAYCHANGE | TRAY
        | FINISHED | STARTED | EXIT | LOW_SPACE => {
            if msg == WM_SYSKEYDOWN && w == VK_F4 as usize {
                return DefWindowProcW(h, msg, w, l);
            }
            EVENTS.with(|q| q.borrow_mut().push_back((msg, w, l)));
            0
        }
        _ if msg != 0 && TRAY_RESET.with(|c| c.get() == msg) => {
            EVENTS.with(|q| q.borrow_mut().push_back((msg, w, l)));
            0
        }
        _ => DefWindowProcW(h, msg, w, l),
    }
}
unsafe fn pick(h: HWND, current: &std::path::Path) -> Res<Option<PathBuf>> {
    use windows::Win32::{
        System::Com::*,
        UI::Shell::{
            FileOpenDialog, IFileOpenDialog, IShellItem, SHCreateItemFromParsingName,
            FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, SIGDN_FILESYSPATH,
        },
    };
    let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
    dialog.SetOptions(dialog.GetOptions()? | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)?;
    let path = wide(&current.to_string_lossy());
    if let Ok(folder) =
        SHCreateItemFromParsingName::<_, _, IShellItem>(windows::core::PCWSTR(path.as_ptr()), None)
    {
        let _ = dialog.SetFolder(&folder);
    }
    if let Err(e) = dialog.Show(windows::Win32::Foundation::HWND(h)) {
        if e.code().0 as u32 == 0x800704c7 {
            return Ok(None);
        }
        return Err(e.into());
    }
    let p = dialog.GetResult()?.GetDisplayName(SIGDN_FILESYSPATH)?;
    let path = p.to_string();
    CoTaskMemFree(Some(p.0.cast()));
    Ok(Some(path?.into()))
}
unsafe fn register(h: HWND, i: usize, k: u32) -> bool {
    RegisterHotKey(h, 1 + i as i32, (k >> 8) | MOD_NOREPEAT, k & 255) != 0
}
unsafe fn down(k: u16) -> bool {
    GetKeyState(k as i32) < 0
}
unsafe fn tray(h: HWND, op: u32, en: bool) -> bool {
    let mut d: NOTIFYICONDATAW = zeroed();
    d.cbSize = size_of::<NOTIFYICONDATAW>() as _;
    d.hWnd = h;
    d.uID = 1;
    d.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    d.uCallbackMessage = TRAY;
    d.hIcon = LoadIconW(GetModuleHandleW(null()), 1 as _);
    let mut tip = [0u16; 128];
    for (v, t) in tip.iter_mut().zip(
        if en {
            "Castiron · Stop recording"
        } else {
            "Castiron · Остановить запись"
        }
        .encode_utf16(),
    ) {
        *v = t
    }
    d.szTip = tip;
    Shell_NotifyIconW(op, &d) != 0
}
unsafe fn notify(h: HWND, message: &str) {
    let mut d: NOTIFYICONDATAW = zeroed();
    d.cbSize = size_of::<NOTIFYICONDATAW>() as _;
    d.hWnd = h;
    d.uID = 1;
    d.uFlags = NIF_INFO;
    d.dwInfoFlags = NIIF_WARNING;
    let mut title = [0u16; 64];
    title[..8].copy_from_slice(&wide("Castiron")[..8]);
    d.szInfoTitle = title;
    let mut info = [0u16; 256];
    for (dst, unit) in info[..255].iter_mut().zip(message.encode_utf16()) {
        *dst = unit;
    }
    d.szInfo = info;
    Shell_NotifyIconW(NIM_MODIFY, &d);
}
struct App {
    display_changed: bool,
    h: HWND,
    v: View,
    w: i32,
    height: i32,
    pressed: usize,
    video: Option<Job>,
    photo: Option<Job>,
    stop: Option<Sender<()>>,
    started: Option<Instant>,
    hidden: bool,
    exit: bool,
    photo_error: Option<String>,
}
impl App {
    unsafe fn paint(&self) {
        CANVAS.with(|slot| {
            if let Some(s) = slot.borrow().as_ref() {
                draw(s, &self.v)
            }
        });
        if self.h != 0 {
            InvalidateRect(self.h, null(), 0);
        }
    }
    unsafe fn status(&mut self, s: String) {
        self.v.status = s;
        SetTimer(self.h, 3, 5500, None);
    }
    unsafe fn restore(&mut self) {
        if self.hidden && !self.v.active && !self.v.shooting {
            ShowWindow(self.h, SW_SHOWNOACTIVATE);
            self.hidden = false
        }
    }
    unsafe fn start(&mut self, video: bool) -> Res<()> {
        if video && self.v.active {
            self.stop();
            return Ok(());
        }
        let c = self.v.c.clone();
        let h = self.h;
        let current = screens();
        let r = if let Some(sel) = &c.region {
            sel.resolve(&current)
        } else {
            current
                .get(c.screen)
                .copied()
                .filter(|r| Some(r) == self.v.monitors.get(c.screen))
        }
        .ok_or(c.tr(
            "Выберите экран или область заново",
            "Select the display or area again",
        ))?;
        if video {
            self.display_changed = false;
        }
        self.v.last = None;
        if r.w < 2 || r.h < 2 {
            return Err(c
                .tr("Выберите экран заново", "Select the display again")
                .into());
        }
        if video && !tray(h, NIM_ADD, c.en) && c.hide && !self.v.registered[0] {
            return Err(c
                .tr("Назначьте клавишу остановки", "Assign a stop key")
                .into());
        }
        let hide = c.hide && !self.hidden && IsWindowVisible(h) != 0 && IsIconic(h) == 0;
        if hide {
            ShowWindow(h, SW_HIDE);
            self.hidden = true
        }
        KillTimer(h, 3);
        self.v.status.clear();
        self.v.hover = NONE;
        self.v.tip = false;
        let (tx, rx) = mpsc::channel();
        let work = thread::Builder::new().spawn(move || {
            if hide {
                thread::sleep(Duration::from_millis(170))
            }
            let result = if video {
                record(&c, r, rx, h)
            } else {
                shot(&c, r).map(|path| Saved { path, parts: 1 })
            }
            .map_err(|e| e.to_string());
            PostMessageW(h, FINISHED, video as _, 0);
            result
        });
        let job = match work {
            Ok(j) => j,
            Err(e) => {
                if video {
                    tray(h, NIM_DELETE, false);
                }
                self.restore();
                return Err(e.into());
            }
        };
        if video {
            self.photo_error = None;
            self.v.active = true;
            self.video = Some(job);
            self.stop = Some(tx);
            self.v.elapsed = Duration::ZERO
        } else {
            self.v.shooting = true;
            self.photo = Some(job)
        }
        Ok(())
    }
    fn stop(&mut self) {
        if let Some(tx) = self.stop.take() {
            let _ = tx.send(());
            self.v.closing = true;
        }
    }
    unsafe fn finished(&mut self, video: bool) {
        let job = if video {
            tray(self.h, NIM_DELETE, false);
            KillTimer(self.h, 1);
            if let Some(t) = self.started {
                self.v.elapsed = t.elapsed();
            }
            self.v.active = false;
            self.v.closing = false;
            self.stop = None;
            self.started = None;
            self.video.take()
        } else {
            self.v.shooting = false;
            self.photo.take()
        };
        self.restore();
        if let Some(j) = job {
            match j.join().unwrap_or_else(|_| Err("Castiron".into())) {
                // A concurrent screenshot may finish after the video. Keep
                // "Show file" and the completion status on the recording.
                Ok(_) if !video && !self.v.active && self.v.last.is_some() => {}
                Ok(saved) => {
                    let c = &self.v.c;
                    let name = saved.path.file_name().unwrap_or_default().to_string_lossy();
                    let name = name.strip_prefix("Castiron_").unwrap_or(&name);
                    let message = if video && self.display_changed {
                        c.tr(
                            "Экран изменился. Запись сохранена",
                            "Display changed. Recording stopped and saved",
                        )
                        .to_owned()
                    } else if saved.parts > 1 {
                        format!(
                            "{} · {} · {}",
                            c.tr("Сохранено частей", "Parts saved"),
                            saved.parts,
                            name
                        )
                    } else {
                        format!("{}  ·  {}", c.tr("Сохранено", "Saved"), name)
                    };
                    self.v.last = Some(saved.path);
                    if video {
                        if let Some(e) = self.photo_error.take() {
                            MessageBoxW(
                                self.h,
                                wide(&e).as_ptr(),
                                wide("Castiron").as_ptr(),
                                MB_ICONERROR,
                            );
                        }
                    }
                    self.status(message)
                }
                Err(e) => {
                    let c = &self.v.c;
                    let label = if e.contains("WASAPI (1)") {
                        c.tr(
                            "Проверьте устройство воспроизведения",
                            "Check playback device",
                        )
                    } else if e.contains("WASAPI (2)") {
                        c.tr("Проверьте микрофон", "Check microphone")
                    } else if video && c.mp4 {
                        c.tr(
                            "Ошибка MP4. Проверьте папку или выберите AVI",
                            "MP4 failed. Check the folder or select AVI",
                        )
                    } else {
                        c.tr(
                            "Ошибка захвата. Проверьте экран и папку",
                            "Capture failed. Check display and folder",
                        )
                    };
                    if self.hidden && self.v.active {
                        self.photo_error = Some(format!("{label} · {e}"))
                    } else {
                        MessageBoxW(
                            self.h,
                            wide(&format!("{label}\n\n{e}")).as_ptr(),
                            wide("Castiron").as_ptr(),
                            MB_ICONERROR,
                        );
                    }
                }
            }
        }
        if self.exit && !self.v.active && !self.v.shooting {
            DestroyWindow(self.h);
        }
    }
    unsafe fn activate(&mut self, id: usize) -> Res<()> {
        if !self.v.enabled(id) {
            return Ok(());
        }
        self.v.edit = NONE;
        self.v.tip = false;
        KillTimer(self.h, 2);
        match id {
            0 | 1 => {
                self.v.settings = id == 1;
                return Ok(());
            }
            2 => self.v.c.en = !self.v.c.en,
            3..=6 => {
                let b = self.v.items().find(|b| b.id == id).unwrap();
                let menu = CreatePopupMenu();
                let n = self.v.choice(id) as u32;
                let options = self.v.options(id);
                for (i, t) in options.iter().enumerate() {
                    AppendMenuW(menu, MF_STRING, i + 1, wide(t).as_ptr());
                }
                CheckMenuRadioItem(menu, 1, options.len() as _, n + 1, MF_BYCOMMAND);
                let mut pos = POINT {
                    x: b.x * self.w / W,
                    y: (b.y + b.h) * self.height / H,
                };
                ClientToScreen(self.h, &mut pos);
                let a = TrackPopupMenu(
                    menu,
                    TPM_RETURNCMD | TPM_NONOTIFY,
                    pos.x,
                    pos.y,
                    0,
                    self.h,
                    null(),
                );
                DestroyMenu(menu);
                if a == 0 {
                    return Ok(());
                }
                let index = (a - 1) as usize;
                match id {
                    3 => {
                        if index < self.v.monitors.len() {
                            self.v.c.screen = index;
                            if let Some(old) = self.v.c.region.take() {
                                self.v.c.last_region = Some(old);
                            }
                            self.v.region_available = false;
                        } else {
                            let screen =
                                if self.v.c.screen < region::physical_count(&self.v.monitors) {
                                    self.v.c.screen
                                } else {
                                    0
                                };
                            if let Some(sel) =
                                region::pick(self.h, &self.v.c, self.v.monitors[screen])?
                            {
                                self.v.c.screen = screen;
                                self.v.c.region = Some(sel);
                                self.v.region_available = true;
                            } else {
                                return Ok(());
                            }
                        }
                    }
                    4 => self.v.c.quality = PROFILE_ORDER[index],
                    5 => self.v.c.mp4 = index == 1,
                    _ => self.v.c.jpeg = index == 1,
                }
            }
            7 => self.v.c.sound ^= true,
            8 => self.v.c.mic ^= true,
            9 => self.v.c.hide ^= true,
            10 | 12 => {
                let dir = &mut self.v.c.dirs[(id - 10) / 2];
                if let Some(path) = pick(self.h, dir)? {
                    *dir = path
                }
            }
            11 | 13 => {
                let dir = &self.v.c.dirs[(id - 11) / 2];
                std::fs::create_dir_all(dir)?;
                if ShellExecuteW(
                    self.h,
                    wide("open").as_ptr(),
                    wide(&dir.to_string_lossy()).as_ptr(),
                    null(),
                    null(),
                    SW_SHOW,
                ) <= 32
                {
                    return Err(self
                        .v
                        .c
                        .tr("Не удалось открыть папку", "Cannot open folder")
                        .into());
                }
                return Ok(());
            }
            14 | 15 => {
                self.v.edit = id;
                self.v.focus = id;
                return Ok(());
            }
            18 => {
                if let Some(path) = &self.v.last {
                    use std::ffi::c_void;
                    #[link(name = "shell32")]
                    extern "system" {
                        fn SHParseDisplayName(
                            name: *const u16,
                            ctx: *mut c_void,
                            pidl: *mut *mut c_void,
                            flags: u32,
                            out: *mut u32,
                        ) -> i32;
                        fn SHOpenFolderAndSelectItems(
                            pidl: *const c_void,
                            count: u32,
                            items: *const *const c_void,
                            flags: u32,
                        ) -> i32;
                    }
                    let mut pidl = std::ptr::null_mut();
                    let hr = SHParseDisplayName(
                        wide(&path.to_string_lossy()).as_ptr(),
                        std::ptr::null_mut(),
                        &mut pidl,
                        0,
                        std::ptr::null_mut(),
                    );
                    if hr < 0 {
                        return Err(std::io::Error::from_raw_os_error(hr).into());
                    }
                    let result = SHOpenFolderAndSelectItems(pidl, 0, null(), 0);
                    windows::Win32::System::Com::CoTaskMemFree(Some(pidl.cast()));
                    if result < 0 {
                        return Err(std::io::Error::from_raw_os_error(result).into());
                    }
                }
                return Ok(());
            }
            16 | 17 => return self.start(id == 16),
            _ => return Ok(()),
        }
        self.v.c.save()
    }
    unsafe fn key(&mut self, k: u32) -> Res<()> {
        if k == 27 {
            self.v.edit = NONE;
            self.v.focus = NONE;
            return Ok(());
        }
        if k == 9 {
            self.v.focus = self.v.next_focus(down(VK_SHIFT));
            self.v.edit = NONE;
            return Ok(());
        }
        if self.v.edit != NONE {
            if matches!(k, 16..=18 | 91 | 92) {
                return Ok(());
            }
            let i = self.v.edit - 14;
            let key = k
                | (((down(VK_CONTROL) as u32) * 2
                    + down(VK_MENU) as u32
                    + (down(VK_SHIFT) as u32) * 4)
                    << 8);
            if !valid(key) {
                self.status(
                    self.v
                        .c
                        .tr(
                            "Используйте F1–F11 или Ctrl, Alt, Shift + клавиша",
                            "Use F1–F11 or Ctrl, Alt, Shift + key",
                        )
                        .into(),
                );
                return Ok(());
            }
            let old = self.v.c.keys[i];
            UnregisterHotKey(self.h, i as i32 + 1);
            if key != self.v.c.keys[1 - i] && register(self.h, i, key) {
                self.v.registered[i] = true;
                self.v.c.keys[i] = key;
                self.v.edit = NONE;
                self.v.status.clear();
                self.v.c.save()?;
            } else {
                self.v.registered[i] = register(self.h, i, old);
                self.status(
                    self.v
                        .c
                        .tr("Комбинация занята", "Shortcut already in use")
                        .into(),
                )
            }
        } else if matches!(k, 13 | 32) && self.v.focus != NONE {
            self.activate(self.v.focus)?
        }
        Ok(())
    }
    unsafe fn event(&mut self, msg: u32, w: usize, l: isize) -> Res<()> {
        let x = (l as i16 as i32) * W / self.w;
        let y = ((l >> 16) as i16 as i32) * H / self.height;
        let hit = || self.v.items().find(|b| b.hit(x, y)).map_or(NONE, |b| b.id);
        match msg {
            WM_SIZE if w != SIZE_MINIMIZED as usize => {
                let (width, height) = (l as u16 as i32, (l >> 16) as u16 as i32);
                if width == 0 || height == 0 || (self.w, self.height) == (width, height) {
                    return Ok(());
                }
                let canvas = Surface::new(width, height)?;
                CANVAS.with(|slot| slot.replace(Some(canvas)));
                self.w = width;
                self.height = height;
            }
            WM_MOUSEMOVE | LEAVE => {
                let id = if msg == LEAVE { NONE } else { hit() };
                if id == self.v.hover {
                    return Ok(());
                }
                self.v.hover = id;
                self.v.tip = false;
                KillTimer(self.h, 2);
                if id != NONE {
                    let mut t = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as _,
                        dwFlags: TME_LEAVE,
                        hwndTrack: self.h,
                        dwHoverTime: 0,
                    };
                    TrackMouseEvent(&mut t);
                    if !self.v.hint().is_empty() {
                        SetTimer(self.h, 2, 650, None);
                    }
                }
            }
            WM_LBUTTONDOWN => {
                self.pressed = hit();
                self.v.focus = NONE;
                self.v.edit = NONE;
                SetCapture(self.h);
            }
            WM_LBUTTONUP => {
                ReleaseCapture();
                let id = hit();
                let old = std::mem::replace(&mut self.pressed, NONE);
                if id == old && id != NONE {
                    self.activate(id)?
                }
            }
            WM_KEYDOWN | WM_SYSKEYDOWN if l & (1 << 30) == 0 => self.key(w as _)?,
            WM_KILLFOCUS => {
                self.v.edit = NONE;
                self.v.tip = false;
                self.pressed = NONE
            }
            WM_HOTKEY if w == 1 || w == 2 => {
                if self.v.edit != NONE {
                    if self.v.edit == 13 + w {
                        self.v.edit = NONE
                    } else {
                        self.status(
                            self.v
                                .c
                                .tr("Комбинация занята", "Shortcut already in use")
                                .into(),
                        )
                    }
                } else if w == 1 && self.v.active {
                    self.stop()
                } else {
                    self.activate(15 + w)?
                }
            }
            WM_TIMER if w == 1 => {
                if let Some(t) = self.started {
                    self.v.elapsed = t.elapsed();
                }
            }
            WM_TIMER if w == 2 => {
                KillTimer(self.h, 2);
                self.v.tip = true
            }
            WM_TIMER if w == 3 => {
                KillTimer(self.h, 3);
                self.v.status.clear()
            }
            TRAY if l as u32 == WM_LBUTTONUP || l as u32 == WM_RBUTTONUP => self.stop(),
            STARTED => {
                self.started = Some(Instant::now());
                if !self.hidden {
                    SetTimer(self.h, 1, 1000, None);
                }
            }
            FINISHED => self.finished(w != 0),
            LOW_SPACE => {
                let label = self.v.c.tr(
                    "Мало места. До остановки примерно",
                    "Low disk space. Stopping in about",
                );
                let msg = format!("{label} {w} {}", self.v.c.tr("с", "s"));
                notify(self.h, &msg);
                self.status(msg);
            }
            WM_DISPLAYCHANGE => {
                if self.v.active {
                    self.display_changed = true;
                }
                self.stop();
                self.v.monitors = screens();
                self.v.region_available = self
                    .v
                    .c
                    .region
                    .as_ref()
                    .and_then(|r| r.resolve(&self.v.monitors))
                    .is_some();
                if self.v.c.screen >= self.v.monitors.len() {
                    self.v.c.screen = 0;
                }
            }
            EXIT => {
                if self.v.active || self.v.shooting {
                    self.exit = true;
                    self.stop()
                } else {
                    DestroyWindow(self.h);
                }
            }
            _ if TRAY_RESET.with(|r| r.get() == msg) && self.v.active => {
                if !tray(self.h, NIM_ADD, self.v.c.en) && !self.v.registered[0] {
                    self.stop()
                }
            }
            _ => return Ok(()),
        }
        self.paint();
        Ok(())
    }
}
pub unsafe fn run() -> Res<()> {
    // Per-monitor physical coordinates when available, no new static Win7 imports.
    let user = GetModuleHandleW(wide("user32.dll").as_ptr());
    let aware = windows_sys::Win32::System::LibraryLoader::GetProcAddress(
        user,
        b"SetProcessDpiAwarenessContext\0".as_ptr(),
    );
    if let Some(f) = aware {
        let set: unsafe extern "system" fn(isize) -> i32 = std::mem::transmute(f);
        if set(-4) == 0 && set(-3) == 0 {
            SetProcessDPIAware();
        }
    } else {
        // Windows 8.1 supports per-monitor awareness via shcore.
        use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
        let mut ok = false;
        if let Ok(root) = std::env::var("SystemRoot") {
            let module = LoadLibraryW(wide(&(root + "\\System32\\shcore.dll")).as_ptr());
            if module != 0 {
                if let Some(f) = GetProcAddress(module, b"SetProcessDpiAwareness\0".as_ptr()) {
                    let set: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(f);
                    ok = set(2) >= 0;
                }
                FreeLibrary(module);
            }
        }
        if !ok {
            SetProcessDPIAware();
        }
    }
    #[cfg(feature = "diagnostics")]
    if std::env::args_os().any(|s| s == "--cursor-soak") {
        return capture::cursor_soak();
    }
    #[cfg(feature = "diagnostics")]
    if std::env::args_os().any(|s| s == "--cursor-test")
        || std::env::current_exe()
            .ok()
            .and_then(|p| p.file_stem().map(|s| s == "Castiron-Cursor"))
            .unwrap_or(false)
    {
        return capture::cursor_test();
    }
    let _mutex = CreateMutexW(null(), 0, wide("Local\\CastironScreenRecorder_1").as_ptr());
    if _mutex != 0 && GetLastError() == ERROR_ALREADY_EXISTS {
        return Ok(());
    }
    use windows::Win32::System::Com::*;
    CoInitializeEx(None, COINIT_APARTMENTTHREADED)?;
    let name = wide("Castiron");
    let inst = GetModuleHandleW(null());
    TRAY_RESET.with(|c| c.set(RegisterWindowMessageW(wide("TaskbarCreated").as_ptr())));
    let class = WNDCLASSW {
        lpfnWndProc: Some(proc),
        hInstance: inst,
        hIcon: LoadIconW(inst, 1 as _),
        hCursor: LoadCursorW(0, IDC_ARROW),
        lpszClassName: name.as_ptr(),
        ..zeroed()
    };
    if RegisterClassW(&class) == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let style = WINDOW_STYLE;
    let dc = GetDC(0);
    let dpi = GetDeviceCaps(dc, LOGPIXELSX as _);
    ReleaseDC(0, dc);
    let mut area = RECT {
        left: 0,
        top: 0,
        right: GetSystemMetrics(SM_CXSCREEN),
        bottom: GetSystemMetrics(SM_CYSCREEN),
    };
    SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut area as *mut RECT).cast(), 0);
    let (w, height, ww, hh) = window_size(dpi, area);
    let h = CreateWindowExW(
        0,
        name.as_ptr(),
        name.as_ptr(),
        style,
        (area.left + area.right - ww) / 2,
        (area.top + area.bottom - hh) / 2,
        ww,
        hh,
        0,
        0,
        inst,
        null(),
    );
    if h == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let mut v = View::new(Settings::load(), screens());
    for i in 0..2 {
        v.registered[i] = register(h, i, v.c.keys[i]);
        if !v.registered[i] {
            v.status = format!(
                "{} · {}",
                key_label(v.c.keys[i]),
                v.c.tr(
                    "Клавиша занята. Измените в настройках",
                    "Key in use. Change in Settings"
                )
            )
        }
    }
    let canvas = Surface::new(w, height)?;
    CANVAS.with(|c| c.replace(Some(canvas)));
    let mut app = App {
        display_changed: false,
        h,
        v,
        w,
        height,
        pressed: NONE,
        video: None,
        photo: None,
        stop: None,
        started: None,
        hidden: false,
        exit: false,
        photo_error: None,
    };
    app.paint();
    ShowWindow(h, SW_SHOW);
    let mut msg = zeroed();
    while GetMessageW(&mut msg, 0, 0, 0) > 0 {
        DispatchMessageW(&msg);
        while let Some((m, w, l)) = EVENTS.with(|q| q.borrow_mut().pop_front()) {
            if let Err(e) = app.event(m, w, l) {
                app.status(e.to_string());
                app.paint()
            }
        }
    }
    CoUninitialize();
    Ok(())
}

#[test]
fn stop_events_are_idempotent() {
    unsafe {
        let mut app = test_app();
        app.v.active = true;
        app.v.shooting = true;
        for (message, w, l) in [
            (WM_HOTKEY, 1, 0),
            (TRAY, 0, WM_LBUTTONUP as isize),
            (EXIT, 0, 0),
        ] {
            let (tx, rx) = mpsc::channel();
            app.stop = Some(tx);
            app.v.closing = false;
            app.event(message, w, l).unwrap();
            app.event(message, w, l).unwrap();
            assert!(app.v.closing);
            assert_eq!(rx.try_iter().count(), 1);
        }
        assert!(app.exit);
    }
}

#[cfg(test)]
fn test_app() -> App {
    App {
        display_changed: false,
        h: 0,
        v: View::new(
            Settings::defaults(),
            vec![Rect {
                x: 0,
                y: 0,
                w: 800,
                h: 600,
            }],
        ),
        w: W,
        height: H,
        pressed: NONE,
        video: None,
        photo: None,
        stop: None,
        started: None,
        hidden: true,
        exit: false,
        photo_error: None,
    }
}

#[test]
fn dpi_and_navigation() {
    unsafe {
        let mut a = test_app();
        let area = RECT {
            left: -800,
            top: 0,
            right: 0,
            bottom: 560,
        };
        for en in [true, false] {
            a.v.c.en = en;
            for dpi in [96, 144, 192] {
                let (w, h, ww, hh) = window_size(dpi, area);
                assert!(ww <= 800 && hh <= 560);
                for (width, height) in [(w, h), (W * dpi / 96, H * dpi / 96)] {
                    let dims = width as isize | ((height as isize) << 16);
                    a.event(WM_SIZE, 0, dims).unwrap();
                    assert_eq!((a.w, a.height), (width, height));
                    a.event(WM_SIZE, SIZE_MINIMIZED as usize, 0).unwrap();
                    assert_eq!((a.w, a.height), (width, height));
                    for tab in [1, 0] {
                        let button = a.v.items().find(|b| b.id == tab).unwrap();
                        let x = (button.x + button.w / 2) * width / W;
                        let y = (button.y + button.h / 2) * height / H;
                        let pt = x as isize | ((y as isize) << 16);
                        a.event(WM_MOUSEMOVE, 0, pt).unwrap();
                        assert_eq!(a.v.hover, tab);
                        a.v.focus = tab;
                        a.event(WM_KEYDOWN, VK_RETURN as usize, 0).unwrap();
                        assert_eq!(a.v.settings, tab == 1);
                    }
                }
            }
        }
        CANVAS.with(|slot| slot.replace(None));
    }
}

#[test]
fn late_screenshot_keeps_video_action() {
    unsafe {
        let mut app = test_app();
        app.hidden = false;
        app.v.shooting = true;
        app.v.last = Some("video.mp4".into());
        app.v.status = "video.mp4".into();
        app.photo = Some(thread::spawn(|| {
            Ok(Saved {
                path: "shot.png".into(),
                parts: 1,
            })
        }));
        app.finished(false);
        assert!(!app.v.shooting);
        assert_eq!(app.v.last, Some("video.mp4".into()));
        assert_eq!(app.v.status, "video.mp4");
    }
}

// Run in a separate process. Windows dispatches real worker notifications to
// an invisible window. Neither global input nor the desktop is sampled.
#[cfg(all(test, feature = "diagnostics"))]
#[test]
#[ignore = "temporarily registers F8 and a tray icon; synthetic media only"]
fn synthetic_shell_session() {
    unsafe {
        assert_eq!(std::env::var("CASTIRON_SYNTHETIC").as_deref(), Ok("1"));
        let root = std::env::current_dir().unwrap().join("target/shell-test");
        for mode in 0..4 {
            let mut a = test_app();
            a.hidden = false;
            a.v.monitors = screens();
            a.v.c.mp4 = mode % 2 == 1;
            a.v.c.en = mode >= 2;
            a.v.c.dirs = [root.clone(), root.clone()];
            assert!(!a.v.c.mic && !a.v.c.sound);
            let h = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                wide("STATIC").as_ptr(),
                null(),
                WS_POPUP,
                0,
                0,
                W,
                H,
                0,
                0,
                0,
                null(),
            );
            assert_ne!(h, 0);
            a.h = h;
            let occupied = RegisterHotKey(h, 3, MOD_NOREPEAT, VK_F8 as u32) != 0;
            let conflict = !register(h, 0, VK_F8 as u32);
            if occupied {
                UnregisterHotKey(h, 3);
            }
            if !conflict {
                UnregisterHotKey(h, 1);
            }
            assert!(conflict);
            a.v.registered[0] = false;
            a.event(WM_HOTKEY, 1, 0).unwrap();
            assert!(a.v.active && tray(h, NIM_MODIFY, a.v.c.en));
            if mode > 0 {
                a.event(WM_HOTKEY, 2, 0).unwrap();
                assert!(a.v.shooting);
            }
            match mode {
                0 => a.event(WM_HOTKEY, 1, 0),
                1 => a.event(TRAY, 0, WM_LBUTTONUP as isize),
                2 => a.event(EXIT, 0, 0),
                _ => a.event(WM_DISPLAYCHANGE, 0, 0),
            }
            .unwrap();
            assert!(a.v.closing);
            let deadline = Instant::now() + Duration::from_secs(15);
            while a.v.active || a.v.shooting {
                assert!(Instant::now() < deadline);
                let mut msg = zeroed();
                if PeekMessageW(&mut msg, h, WM_APP, WM_APP + 5, PM_REMOVE) != 0 {
                    a.event(msg.message, msg.wParam, msg.lParam).unwrap();
                } else {
                    thread::sleep(Duration::from_millis(5));
                }
            }
            assert_eq!(a.exit, mode == 2);
            assert_eq!(a.display_changed, mode == 3);
            let path = a.v.last.unwrap();
            assert!(path.is_file());
            assert_eq!(
                path.extension().unwrap(),
                if a.v.c.mp4 { "mp4" } else { "avi" }
            );
            if a.exit {
                assert_eq!(IsWindow(h), 0);
            } else {
                DestroyWindow(h);
            }
        }
    }
}
