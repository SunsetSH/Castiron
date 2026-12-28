use super::*;
use std::path::PathBuf;
use windows_sys::Win32::UI::Shell::*;
#[derive(Clone, Debug)]
pub struct Settings {
    pub en: bool,
    pub sound: bool,
    pub mic: bool,
    pub hide: bool,
    pub indicator: bool,
    pub short_side: u32,
    pub fps: u32,
    pub quality: video::Quality,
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
            indicator: true,
            short_side: 0,
            fps: 30,
            quality: video::Quality::default(),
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
                    "indicator" => self.indicator = b,
                    "short_side" => {
                        self.short_side = v
                            .parse()
                            .ok()
                            .filter(|n| video::LIMITS.contains(n))
                            .unwrap_or(0)
                    }
                    "fps" => {
                        self.fps = v
                            .parse()
                            .ok()
                            .filter(|n| video::FPS.contains(n))
                            .unwrap_or(30)
                    }
                    // Legacy "quality" was a combined size/FPS profile, not a compression level.
                    "video_quality" => {
                        self.quality = video::Quality::ALL
                            .into_iter()
                            .find(|q| q.key() == v)
                            .unwrap_or_default()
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
        let mut data = format!(
            concat!(
                "en={}\nsound={}\nmic={}\nhide={}\nindicator={}\n",
                "short_side={}\nfps={}\nvideo_quality={}\nmp4={}\njpeg={}\nmonitor={}\n",
                "record={}\nshot={}\nvideo={}\nphotos={}\n"
            ),
            self.en,
            self.sound,
            self.mic,
            self.hide,
            self.indicator,
            self.short_side,
            self.fps,
            self.quality.key(),
            self.mp4,
            self.jpeg,
            self.screen,
            self.keys[0],
            self.keys[1],
            self.dirs[0].display(),
            self.dirs[1].display()
        );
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
        self.spec_at(r, self.short_side)
    }
    pub fn spec_at(&self, r: Rect, limit: u32) -> Spec {
        self.video_spec(r, limit, self.quality, self.mp4)
    }
    pub fn video_spec(&self, r: Rect, limit: u32, quality: video::Quality, mp4: bool) -> Spec {
        let (mut w, mut h) = video::dimensions(r.w.max(0) as u32, r.h.max(0) as u32, limit);
        if mp4 {
            w += w & 1;
            h += h & 1;
        }
        Spec {
            w,
            h,
            fps: self.fps,
            compression: quality.compression(),
            bitrate: quality.bitrate(w, h, self.fps),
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
