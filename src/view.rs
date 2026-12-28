use super::*;
use std::time::Duration;
const BG: u32 = 0x1c1b1a;
const INK: u32 = 0xf9f3ea;
const DIM: u32 = 0xc6bdb4;
const RUST: u32 = 0xf39364;
const FIELD: u32 = 0x302e2c;
const LINE: u32 = 0x49443f;
pub const W: i32 = 520;
pub const H: i32 = 458;
pub const NONE: usize = 99;
#[derive(Clone, Copy)]
pub struct Item {
    pub id: usize,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}
impl Item {
    pub fn hit(&self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }
    fn inset(self, n: i32) -> Self {
        Self {
            x: self.x + n,
            y: self.y + n,
            w: self.w - 2 * n,
            h: self.h - 2 * n,
            ..self
        }
    }
}
fn rect(x: i32, y: i32, w: i32, h: i32) -> Item {
    Item {
        id: NONE,
        x,
        y,
        w,
        h,
    }
}
pub struct View {
    pub c: Settings,
    pub settings: bool,
    pub monitors: Vec<Rect>,
    pub active: bool,
    pub closing: bool,
    pub shooting: bool,
    pub elapsed: Duration,
    pub hover: usize,
    pub focus: usize,
    pub edit: usize,
    pub tip: bool,
    pub registered: [bool; 2],
    pub region_available: bool,
    pub status: String,
    pub last: Option<std::path::PathBuf>,
}
impl View {
    pub fn new(mut c: Settings, monitors: Vec<Rect>) -> Self {
        if c.screen >= monitors.len() {
            c.screen = 0
        }
        let region_available = c
            .region
            .as_ref()
            .and_then(|r| r.resolve(&monitors))
            .is_some();
        Self {
            region_available,
            c,
            settings: false,
            monitors,
            active: false,
            closing: false,
            shooting: false,
            elapsed: Duration::ZERO,
            hover: NONE,
            focus: NONE,
            edit: NONE,
            tip: false,
            registered: [true, true],
            status: String::new(),
            last: None,
        }
    }
    pub fn options(&self, id: usize) -> Vec<String> {
        let c = &self.c;
        match id {
            3 => {
                let mut items: Vec<_> = self
                    .monitors
                    .iter()
                    .enumerate()
                    .map(|(i, r)| {
                        let name = if i == 0 {
                            c.tr("Основной", "Primary").into()
                        } else if i + 1 == self.monitors.len() {
                            c.tr("Все", "All").into()
                        } else {
                            format!("{} {}", c.tr("Экран", "Display"), i + 1)
                        };
                        format!("{name}  ·  {} × {}", r.w, r.h)
                    })
                    .collect();
                items.push(c.tr("Выбрать область…", "Select area…").into());
                if let Some(sel) = &c.region {
                    items.push(if self.region_available {
                        format!(
                            "{}  ·  {} × {}",
                            c.tr("Область", "Area"),
                            sel.area.w,
                            sel.area.h
                        )
                    } else {
                        c.tr("Выберите область заново", "Select area again").into()
                    });
                }
                items
            }
            4 => PROFILE_ORDER
                .iter()
                .map(|&i| {
                    let p = PROFILES[i];
                    let r = c
                        .region
                        .as_ref()
                        .map_or(self.monitors[c.screen], |r| r.area);
                    let s = c.profile_spec(r, i);
                    format!(
                        "{} · {} × {} · {} {}",
                        c.tr(p.0, p.1),
                        s.w,
                        s.h,
                        s.fps,
                        c.tr("к/с", "FPS")
                    )
                })
                .collect(),
            5 => vec!["AVI".into(), "MP4".into()],
            _ => vec!["PNG".into(), "JPG".into()],
        }
    }
    pub fn choice(&self, id: usize) -> usize {
        match id {
            3 => {
                if self.c.region.is_some() {
                    self.monitors.len() + 1
                } else {
                    self.c.screen
                }
            }
            4 => PROFILE_ORDER
                .iter()
                .position(|&v| v == self.c.quality)
                .unwrap_or(0),
            5 => self.c.mp4 as _,
            _ => self.c.jpeg as _,
        }
    }
    // Hit-testing is performed on every mouse move. Keep both layouts static
    // and share their order with painting and keyboard navigation.
    pub fn items(&self) -> impl DoubleEndedIterator<Item = Item> + Clone {
        const fn item(id: usize, x: i32, y: i32, w: i32, h: i32) -> Item {
            Item { id, x, y, w, h }
        }
        const TABS: &[Item] = &[
            item(0, 24, 64, 78, 40),
            item(1, 116, 64, 110, 40),
            item(2, 440, 66, 56, 30),
        ];
        const SETTINGS: &[Item] = &[
            item(10, 137, 124, 309, 38),
            item(11, 456, 124, 40, 38),
            item(14, 260, 252, 236, 38),
            item(12, 137, 178, 309, 38),
            item(13, 456, 178, 40, 38),
            item(15, 260, 304, 236, 38),
        ];
        const CAPTURE: &[Item] = &[
            item(3, 180, 120, 316, 37),
            item(4, 180, 168, 316, 37),
            item(5, 112, 216, 114, 37),
            item(6, 382, 216, 114, 37),
            item(7, 24, 274, 233, 38),
            item(8, 270, 274, 226, 38),
            item(9, 24, 314, 472, 38),
        ];
        const ACTIONS: &[Item] = &[item(16, 24, 382, 233, 53), item(17, 270, 382, 226, 53)];
        let page = if self.settings { SETTINGS } else { CAPTURE };
        TABS.iter()
            .chain(page)
            .copied()
            .chain(self.enabled(18).then_some(item(18, 351, 351, 145, 27)))
            .chain(ACTIONS.iter().copied())
    }
    pub fn next_focus(&self, reverse: bool) -> usize {
        fn advance(mut ids: impl Iterator<Item = usize> + Clone, current: usize) -> usize {
            let first = ids.clone().next().unwrap_or(NONE);
            ids.find(|&id| id == current);
            ids.next().unwrap_or(first)
        }
        let ids = self.items().filter(|b| self.enabled(b.id)).map(|b| b.id);
        if reverse {
            advance(ids.rev(), self.focus)
        } else {
            advance(ids, self.focus)
        }
    }
    pub fn enabled(&self, id: usize) -> bool {
        if id == 18 {
            return self.last.is_some() && !self.active && !self.shooting;
        }
        if id == 3 && self.shooting {
            return false;
        }
        if id == 17 {
            return !self.shooting && !self.closing;
        }
        if id == 16 {
            return !self.closing && (self.active || !self.shooting);
        }
        !self.active || matches!(id, 0..=2 | 11 | 13)
    }
    pub fn hint(&self) -> String {
        let c = &self.c;
        match self.hover {
            4 => {
                let s = c.spec(
                    c.region
                        .as_ref()
                        .map_or(self.monitors[c.screen], |r| r.area),
                );
                format!("{} × {}  ·  {} FPS", s.w, s.h, s.fps)
            }
            5 => c
                .tr(
                    "AVI занимает больше места. MP4 сильнее нагружает процессор.",
                    "AVI uses more disk space. MP4 uses more CPU.",
                )
                .into(),
            7 | 8 => c
                .tr(
                    "Используется устройство Windows по умолчанию.",
                    "Uses the default Windows device.",
                )
                .into(),
            9 => c
                .tr(
                    "Чтобы остановить запись, нажмите значок в трее.",
                    "Click the tray icon to stop recording.",
                )
                .into(),
            18 => self
                .last
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            10 | 12 => c.dirs[(self.hover - 10) / 2].display().to_string(),
            11 | 13 => c.tr("Открыть папку", "Open folder").into(),
            14 | 15 => c
                .tr(
                    "F1–F11 или сочетание с Ctrl, Alt, Shift. Esc для отмены.",
                    "F1–F11 or a shortcut with Ctrl, Alt, Shift. Esc to cancel.",
                )
                .into(),
            _ => String::new(),
        }
    }
}
fn rgb(v: u32) -> u32 {
    v.swap_bytes() >> 8
}
struct Pen(HDC);
impl Pen {
    unsafe fn fill(&self, b: Item, col: u32) {
        let brush = CreateSolidBrush(rgb(col));
        FillRect(
            self.0,
            &RECT {
                left: b.x,
                top: b.y,
                right: b.x + b.w,
                bottom: b.y + b.h,
            },
            brush,
        );
        DeleteObject(brush);
    }
    unsafe fn text(&self, b: Item, s: &str, size: i32, color: u32, bold: bool, flags: u32) {
        let face = if size == 26 {
            "Consolas"
        } else if size == 24 {
            "Arial"
        } else {
            "Segoe UI"
        };
        let font = CreateFontW(
            -size,
            0,
            0,
            0,
            if bold { 700 } else { 400 },
            0,
            0,
            0,
            1,
            0,
            0,
            5,
            0,
            wide(face).as_ptr(),
        );
        let old = SelectObject(self.0, font);
        SetTextColor(self.0, rgb(color));
        let mut r = RECT {
            left: b.x,
            top: b.y,
            right: b.x + b.w,
            bottom: b.y + b.h,
        };
        let mut t = wide(s);
        DrawTextW(
            self.0,
            t.as_mut_ptr(),
            -1,
            &mut r,
            flags | DT_NOPREFIX | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
        );
        SelectObject(self.0, old);
        DeleteObject(font);
    }
    unsafe fn label(&self, x: i32, y: i32, w: i32, t: &str) {
        self.text(rect(x, y, w, 37), t, 16, DIM, false, 0)
    }
    unsafe fn circle(&self, x: i32, y: i32, r: i32, col: u32) {
        let b = CreateSolidBrush(rgb(col));
        let old = SelectObject(self.0, b);
        let pen = SelectObject(self.0, GetStockObject(NULL_PEN));
        Ellipse(self.0, x - r, y - r, x + r, y + r);
        SelectObject(self.0, pen);
        SelectObject(self.0, old);
        DeleteObject(b);
    }
    unsafe fn line(&self, x: i32, y: i32, dx: i32, dy: i32, c: u32) {
        let pen = CreatePen(PS_SOLID, 2, rgb(c));
        let old = SelectObject(self.0, pen);
        MoveToEx(self.0, x, y, std::ptr::null_mut());
        LineTo(self.0, x + dx, y + dy);
        SelectObject(self.0, old);
        DeleteObject(pen);
    }
}
pub unsafe fn draw(s: &Surface, v: &View) {
    let dc = s.dc;
    let state = SaveDC(dc);
    SetMapMode(dc, MM_ANISOTROPIC);
    SetWindowExtEx(dc, W, H, std::ptr::null_mut());
    SetViewportExtEx(dc, s.w, s.h, std::ptr::null_mut());
    SetBkMode(dc, TRANSPARENT as _);
    let p = Pen(dc);
    let c = &v.c;
    p.fill(rect(0, 0, W, H), BG);
    p.fill(rect(24, 18, 32, 32), RUST);
    p.fill(rect(31, 25, 26, 18), BG);
    p.fill(rect(37, 30, 9, 8), RUST);
    for i in 0..44 {
        let x = (i * 17 + i * i) % 31;
        let y = (i * 7 + i / 4) % 31;
        if x < 7 || !(7..=25).contains(&y) {
            p.fill(rect(24 + x, 18 + y, 2, 1), 0xa85432)
        }
    }
    p.text(rect(68, 13, 220, 42), "CASTIRON", 24, INK, true, 0);
    let sec = v.elapsed.as_secs();
    p.circle(352, 34, 6, if v.active { RUST } else { 0x756960 });
    p.text(
        rect(367, 12, 129, 44),
        &format!("{:02}:{:02}:{:02}", sec / 3600, sec / 60 % 60, sec % 60),
        26,
        if v.active { RUST } else { INK },
        false,
        DT_RIGHT,
    );
    p.fill(rect(24, 104, 472, 1), LINE);
    if v.settings {
        p.label(24, 124, 111, c.tr("Видео", "Videos"));
        p.label(24, 178, 111, c.tr("Снимки", "Screenshots"));
        p.fill(rect(24, 233, 472, 1), LINE);
        p.label(24, 252, 226, c.tr("Запись / стоп", "Record / stop"));
        p.label(24, 304, 226, c.tr("Снимок", "Screenshot"));
    } else {
        p.label(24, 120, 150, c.tr("Экран", "Display"));
        p.label(24, 168, 150, c.tr("Качество", "Quality"));
        p.label(24, 216, 84, c.tr("Видео", "Video"));
        p.label(270, 216, 110, c.tr("Снимок", "Screenshot"));
        p.fill(rect(24, 267, 472, 1), LINE);
    }
    for b in v.items() {
        let id = b.id;
        let on = v.enabled(id);
        let hot = v.hover == id && on;
        let field = if hot { 0x463d37 } else { FIELD };
        let ink = if on { INK } else { 0xaba098 };
        if v.focus == id && on {
            p.fill(b.inset(-2), RUST);
            p.fill(b.inset(-1), BG)
        }
        match id {
            0 | 1 => {
                let selected = v.settings == (id == 1);
                p.text(
                    b,
                    if id == 0 {
                        c.tr("Захват", "Capture")
                    } else {
                        c.tr("Настройки", "Settings")
                    },
                    17,
                    if selected || hot { INK } else { DIM },
                    true,
                    0,
                );
                if selected {
                    p.fill(
                        rect(
                            b.x,
                            102,
                            if id == 0 {
                                68
                            } else if c.en {
                                72
                            } else {
                                99
                            },
                            3,
                        ),
                        RUST,
                    )
                }
            }
            2 => {
                p.fill(b, field);
                p.text(b, if c.en { "EN" } else { "RU" }, 14, INK, true, DT_CENTER)
            }
            3..=6 => {
                p.fill(b, field);
                p.text(
                    rect(b.x + 12, b.y, b.w - 46, b.h),
                    &v.options(id)[v.choice(id)],
                    16,
                    ink,
                    false,
                    0,
                );
                let x = b.x + b.w - 23;
                p.line(x, b.y + 17, 5, 5, DIM);
                p.line(x + 5, b.y + 22, 5, -5, DIM)
            }
            7..=9 => {
                let val = [c.sound, c.mic, c.hide][id - 7];
                let sq = rect(b.x, b.y + 10, 19, 19);
                p.fill(sq, if val || hot { RUST } else { DIM });
                if val {
                    p.line(b.x + 4, b.y + 19, 4, 4, BG);
                    p.line(b.x + 8, b.y + 23, 7, -8, BG)
                } else {
                    p.fill(sq.inset(2), BG)
                }
                p.text(
                    rect(b.x + 30, b.y, b.w - 30, b.h),
                    [
                        c.tr("Звук с экрана", "System audio"),
                        c.tr("Микрофон", "Microphone"),
                        c.tr("Скрывать окно при захвате", "Hide window during capture"),
                    ][id - 7],
                    16,
                    if hot { RUST } else { ink },
                    false,
                    0,
                );
            }
            10 | 12 => {
                p.fill(b, field);
                p.text(
                    rect(b.x + 10, b.y, b.w - 50, b.h),
                    &c.dirs[(id - 10) / 2].to_string_lossy(),
                    15,
                    ink,
                    false,
                    DT_PATH_ELLIPSIS,
                );
                p.text(
                    rect(b.x + b.w - 40, b.y, 40, b.h),
                    "…",
                    20,
                    DIM,
                    true,
                    DT_CENTER,
                )
            }
            11 | 13 => {
                p.fill(b, field);
                let x = b.x + 12;
                let y = b.y + 12;
                p.line(x, y + 14, 14, -14, INK);
                p.line(x + 4, y, 11, 0, INK);
                p.line(x + 14, y, 0, 11, INK)
            }
            14 | 15 => {
                p.fill(b, field);
                let key = key_label(c.keys[id - 14]);
                p.text(
                    b,
                    if v.edit == id {
                        c.tr("Нажмите клавиши…", "Press keys…")
                    } else {
                        &key
                    },
                    16,
                    if v.edit == id || !v.registered[id - 14] {
                        RUST
                    } else {
                        ink
                    },
                    true,
                    DT_CENTER,
                )
            }
            18 => p.text(
                b,
                c.tr("Показать файл", "Show file"),
                14,
                if hot { INK } else { RUST },
                true,
                DT_RIGHT,
            ),
            _ => {
                let primary = id == 16;
                let fg = if primary { BG } else { ink };
                p.fill(
                    b,
                    if primary {
                        if !on {
                            0xae785c
                        } else if hot {
                            0xffac7c
                        } else {
                            RUST
                        }
                    } else {
                        field
                    },
                );
                let x = b.x + 22;
                let y = b.y + 26;
                if primary {
                    if v.active {
                        p.fill(rect(x - 7, y - 7, 14, 14), fg)
                    } else {
                        p.circle(x, y, 8, fg)
                    }
                } else {
                    p.fill(rect(x - 10, y - 6, 21, 14), fg);
                    p.fill(rect(x - 5, y - 9, 11, 4), fg);
                    p.circle(x, y + 1, 5, field)
                }
                let title = if primary {
                    if v.closing {
                        "…"
                    } else if v.active {
                        c.tr("Стоп", "Stop")
                    } else {
                        c.tr("Запись", "Record")
                    }
                } else if v.shooting {
                    "…"
                } else {
                    c.tr("Снимок", "Screenshot")
                };
                let key = key_label(c.keys[id - 16]);
                let long = key.len() > 5;
                p.text(
                    rect(b.x + 42, b.y, b.w - 47, if long { 32 } else { b.h }),
                    title,
                    18,
                    fg,
                    true,
                    0,
                );
                if v.registered[id - 16] {
                    p.text(
                        if long {
                            rect(b.x + 42, b.y + 28, b.w - 50, 21)
                        } else {
                            rect(b.x + b.w - 67, b.y, 54, b.h)
                        },
                        &key,
                        14,
                        if primary { 0x512916 } else { DIM },
                        true,
                        if long { 0 } else { DT_RIGHT },
                    )
                }
            }
        }
    }
    p.text(
        rect(24, 351, if v.enabled(18) { 318 } else { 472 }, 27),
        &v.status,
        14,
        RUST,
        false,
        0,
    );
    if v.tip {
        let msg = v.hint();
        if !msg.is_empty() {
            let y = if v.hover <= 6 || matches!(v.hover, 10..=13) {
                265
            } else {
                116
            };
            let mut r = RECT {
                left: 36,
                top: y + 9,
                right: 484,
                bottom: y + 9,
            };
            let font = CreateFontW(
                -15,
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                1,
                0,
                0,
                5,
                0,
                wide("Segoe UI").as_ptr(),
            );
            let old = SelectObject(dc, font);
            let mut t = wide(&msg);
            let flags = DT_WORDBREAK | DT_NOPREFIX | DT_EDITCONTROL;
            DrawTextW(dc, t.as_mut_ptr(), -1, &mut r, flags | DT_CALCRECT);
            r.right = 484;
            r.bottom = r.bottom.min(y + 115);
            p.fill(rect(24, y, 472, r.bottom - y + 10), INK);
            SetTextColor(dc, rgb(BG));
            DrawTextW(dc, t.as_mut_ptr(), -1, &mut r, flags | DT_END_ELLIPSIS);
            SelectObject(dc, old);
            DeleteObject(font);
        }
    }
    RestoreDC(dc, state);
}
