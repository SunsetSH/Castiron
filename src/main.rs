#![cfg_attr(not(test), windows_subsystem = "windows")]
#![allow(non_snake_case)]
mod audio;
mod avi;
mod indicator;
mod metrics;
mod mp4;
mod region;
type Res<T> = Result<T, Box<dyn std::error::Error>>;
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
#[derive(Copy, Clone, PartialEq, Eq)]
struct Spec {
    w: u32,
    h: u32,
    fps: u32,
    compression: video::Compression,
    bitrate: u32,
    audio: bool,
}
use windows_sys::Win32::{Foundation::*, Graphics::Gdi::*, UI::WindowsAndMessaging::*};
mod config;
use config::*;
mod capture;
use capture::*;
mod app;
fn main() {
    unsafe {
        if let Err(e) = app::run() {
            MessageBoxW(
                0,
                wide(&e.to_string()).as_ptr(),
                wide("Castiron").as_ptr(),
                MB_ICONERROR,
            );
        }
    }
}
#[cfg(test)]
mod tests;
mod video;
mod view;
use view::*;
