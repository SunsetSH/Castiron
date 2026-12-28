use super::*;
use std::path::PathBuf;
use windows_sys::Win32::UI::Shell::*;
// IDs are persisted. The order in the menu is independent of the storage format.
pub const PROFILE_ORDER: [usize; 4] = [0, 3, 1, 2];
pub const PROFILES: [(&str, &str, i32, u32, u8, u32); 4] = [
    ("Экономный", "Economy", 1280, 15, 81, 4_000_000),
    ("Стандартный", "Standard", 1600, 24, 87, 9_000_000),
    ("Высокий", "High", 1920, 30, 93, 18_000_000),
    ("Текст", "Text", 1920, 15, 90, 9_000_000),
];
#[derive(Clone, Debug)]
pub struct Settings {
    pub en: bool,
    pub sound: bool,
    pub mic: bool,
    pub hide: bool,
    pub quality: usize,
    pub mp4: bool,
    pub jpeg: bool,
    pub keys: [u32; 2],
    pub dirs: [PathBuf; 2],
    pub screen: usize,
    pub region: Option<region::Selection>,
    pub last_region: Option<region::Selection>,
}
pub fn folder(csidl: u32) -> PathBuf {
    unsafe {
        let mut b = [0u16; 260];
        if SHGetFolderPathW(0, csidl as i32, 0, 0, b.as_mut_ptr()) == 0 {
            PathBuf::from(String::from_utf16_lossy(
                &b[..b.iter().position(|&x| x == 0).unwrap_or(260)],
            ))
        } else {
            PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join(match csidl {
                CSIDL_MYVIDEO => "Videos",
                CSIDL_MYPICTURES => "Pictures",
                _ => "AppData\\Local",
            })
        }
    }
}
fn config() -> PathBuf {
    folder(CSIDL_LOCAL_APPDATA)
        .join("Castiron")
        .join("settings.ini")
}
impl Settings {
    pub fn defaults() -> Self {
        Self {
            en: unsafe {
                windows_sys::Win32::Globalization::GetUserDefaultUILanguage() & 1023 != 25
            },
            sound: false,
            mic: false,
            hide: true,
            quality: 0,
            mp4: false,
            jpeg: false,
            keys: [119, 120],
            dirs: [
                folder(CSIDL_MYVIDEO).join("Castiron"),
                folder(CSIDL_MYPICTURES).join("Castiron"),
            ],
            screen: 0,
            region: None,
            last_region: None,
        }
    }
    pub fn load() -> Self {
        let mut c = Self::defaults();
        if let Ok(t) = std::fs::read_to_string(config()) {
            c.apply(&t)
        }
        c
    }
    pub fn apply(&mut self, t: &str) {
        for line in t.lines() {
            if let Some((k, v)) = line.split_once('=') {
                let b = v == "true";
                match k {
                    "en" => self.en = b,
                    "sound" => self.sound = b,
                    "mic" => self.mic = b,
                    "hide" => self.hide = b,
                    "quality" => {
                        self.quality = v
                            .parse::<usize>()
                            .ok()
                            .filter(|&i| i < PROFILES.len())
                            .unwrap_or(0)
                    }
                    "mp4" => self.mp4 = b,
                    "jpeg" => self.jpeg = b,
                    "last_region" => self.last_region = Some(region::Selection::parse(v)),
                    "region" => self.region = Some(region::Selection::parse(v)),
                    "monitor" => self.screen = v.parse().unwrap_or(0),
                    "video" | "photos" if std::path::Path::new(v).is_absolute() => {
                        self.dirs[(k == "photos") as usize] = v.into()
                    }
                    "record" | "shot" => {
                        let key = v.parse().unwrap_or(0);
                        if valid(key) {
                            self.keys[(k == "shot") as usize] = key
                        }
                    }
                    _ => {}
                }
            }
        }
        if self.keys[0] == self.keys[1] {
            self.keys = [119, 120]
        }
    }
    pub fn serialize(&self) -> String {
        let mut data=format!("en={}\nsound={}\nmic={}\nhide={}\nquality={}\nmp4={}\njpeg={}\nmonitor={}\nrecord={}\nshot={}\nvideo={}\nphotos={}\n",self.en,self.sound,self.mic,self.hide,self.quality,self.mp4,self.jpeg,self.screen,self.keys[0],self.keys[1],self.dirs[0].display(),self.dirs[1].display());
        if let Some(r) = &self.region {
            data.push_str(&format!("region={}\n", r.serialize()));
        }
        if self.region.is_none() {
            if let Some(r) = &self.last_region {
                data.push_str(&format!("last_region={}\n", r.serialize()));
            }
        }
        data
    }
    pub fn save(&self) -> Res<()> {
        let path = config();
        std::fs::create_dir_all(path.parent().unwrap())?;
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, self.serialize())?;
        std::fs::rename(tmp, path)?;
        Ok(())
    }
    pub fn tr<'a>(&self, ru: &'a str, en: &'a str) -> &'a str {
        if self.en {
            en
        } else {
            ru
        }
    }
    pub fn spec(&self, r: Rect) -> Spec {
        self.profile_spec(r, self.quality)
    }
    pub fn profile_spec(&self, r: Rect, id: usize) -> Spec {
        let (_, _, max, fps, q, bitrate) = PROFILES[id];
        let r = r.video();
        let scale = (max as f64 / r.w.max(r.h).max(2) as f64).min(1.);
        let even = |v: i32| ((v as f64 * scale) as u32 & !1).max(2);
        Spec {
            w: even(r.w),
            h: even(r.h),
            fps,
            q,
            bitrate,
            audio: self.sound || self.mic,
        }
    }
}
pub fn valid(key: u32) -> bool {
    let vk = key & 255;
    key < 2048
        && (matches!(vk,112..=122|124..=135|44|145|19)
            || key >= 256 && matches!(vk,48..=57|65..=90|96..=105))
}
pub fn key_label(key: u32) -> String {
    let mut s = String::new();
    for (m, t) in [(2, "Ctrl+"), (1, "Alt+"), (4, "Shift+")] {
        if key >> 8 & m != 0 {
            s.push_str(t)
        }
    }
    s + &match key & 255 {
        112..=135 => format!("F{}", (key & 255) - 111),
        44 => "PrtSc".into(),
        145 => "Scroll Lock".into(),
        19 => "Pause".into(),
        96..=105 => format!("Num {}", (key & 255) - 96),
        v => (v as u8 as char).to_string(),
    }
}
