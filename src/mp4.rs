use super::{wide, Res, Spec};
use std::{ffi::c_void, mem::transmute, ptr::null_mut};
use windows::{
    core::{Interface, HRESULT},
    Win32::Media::MediaFoundation::*,
};
use windows_sys::Win32::System::LibraryLoader::*;
const AAC_LEAD: i64 = 1024;
type Out = *mut *mut c_void;
type Create = unsafe extern "system" fn(Out) -> HRESULT;
type Buffer = unsafe extern "system" fn(u32, Out) -> HRESULT;
type Sink = unsafe extern "system" fn(*const u16, *mut c_void, *mut c_void, Out) -> HRESULT;
type Attributes = unsafe extern "system" fn(Out, u32) -> HRESULT;
type Start = unsafe extern "system" fn(u32, u32) -> HRESULT;
type Stop = unsafe extern "system" fn() -> HRESULT;

// Resolve MF on demand so the standalone AVI and screenshot paths also work on N editions.
struct Mf {
    sample: Create,
    buffer: Buffer,
    stop: Stop,
}
impl Drop for Mf {
    fn drop(&mut self) {
        unsafe {
            let _ = (self.stop)();
        }
    }
}
#[cfg(test)]
thread_local! {
    pub(crate) static SIMULATE_MISSING:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};
}

// Hold one reference to each DLL until process exit. Probe before opening
// the audio devices or reserving a filename; never load these DLLs for AVI.
pub(crate) unsafe fn libraries() -> Res<(isize, isize)> {
    use std::sync::OnceLock;
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    #[cfg(test)]
    if SIMULATE_MISSING.with(|v| v.get()) {
        return Err("Media Foundation".into());
    }
    static DLLS: OnceLock<Option<(isize, isize)>> = OnceLock::new();
    DLLS.get_or_init(|| {
        let mut root = [0u16; 260];
        let n = GetSystemDirectoryW(root.as_mut_ptr(), root.len() as u32) as usize;
        if n == 0 || n >= root.len() {
            return None;
        }
        let load = |name: &str| {
            let mut path = root[..n].to_vec();
            path.extend(wide(name));
            LoadLibraryW(path.as_ptr())
        };
        let platform = load("\\mfplat.dll");
        if platform == 0 {
            return None;
        }
        let writer = load("\\mfreadwrite.dll");
        if writer == 0 {
            windows_sys::Win32::Foundation::FreeLibrary(platform);
            return None;
        }
        Some((platform, writer))
    })
    .ok_or_else(|| "Media Foundation".into())
}
pub struct Mp4 {
    writer: IMFSinkWriter,
    video: u32,
    audio: Option<u32>,
    s: Spec,
    n: i64,
    yuv: Option<IMFMediaBuffer>,
    // MFShutdown runs after writer and cached buffer are released.
    mf: Mf,
}
impl Mp4 {
    pub unsafe fn new(path: &str, s: Spec) -> Res<Self> {
        let (plat, rw) = libraries()?;
        macro_rules! procaddr {
            ($h:expr,$name:literal,$ty:ty) => {
                transmute::<unsafe extern "system" fn() -> isize, $ty>(
                    GetProcAddress($h, concat!($name, "\0").as_ptr()).ok_or($name)?,
                )
            };
        }
        let start = procaddr!(plat, "MFStartup", Start);
        let stop = procaddr!(plat, "MFShutdown", Stop);
        let create = procaddr!(plat, "MFCreateMediaType", Create);
        let sample = procaddr!(plat, "MFCreateSample", Create);
        let buffer = procaddr!(plat, "MFCreateMemoryBuffer", Buffer);
        let sink = procaddr!(rw, "MFCreateSinkWriterFromURL", Sink);
        start(0x20070, 0).ok()?;
        let mf = Mf {
            sample,
            buffer,
            stop,
        };
        let mut raw = null_mut();
        let alloc = procaddr!(plat, "MFCreateAttributes", Attributes);
        let attributes = || -> Res<IMFAttributes> {
            let mut p = null_mut();
            alloc(&mut p, 2).ok()?;
            Ok(IMFAttributes::from_raw(p))
        };
        let opts = attributes()?;
        opts.SetUINT32(&MF_LOW_LATENCY, 1)?;
        #[cfg(test)]
        if std::env::var("PROFILE_HW").as_deref() == Ok("1") {
            opts.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
        }
        sink(wide(path).as_ptr(), null_mut(), opts.as_raw(), &mut raw).ok()?;
        let writer = IMFSinkWriter::from_raw(raw);
        let media = |sound: bool, out: bool| -> Res<IMFMediaType> {
            let mut p = null_mut();
            create(&mut p).ok()?;
            let t = IMFMediaType::from_raw(p);
            if sound {
                t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                t.SetGUID(
                    &MF_MT_SUBTYPE,
                    if out {
                        &MFAudioFormat_AAC
                    } else {
                        &MFAudioFormat_PCM
                    },
                )?;
                t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
                t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, 48000)?;
                t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
                t.SetUINT32(
                    &MF_MT_AUDIO_AVG_BYTES_PER_SECOND,
                    if out { 16000 } else { 192000 },
                )?;
                t.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, if out { 1 } else { 4 })?;
            } else {
                t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                t.SetGUID(
                    &MF_MT_SUBTYPE,
                    if out {
                        &MFVideoFormat_H264
                    } else {
                        &MFVideoFormat_NV12
                    },
                )?;
                t.SetUINT64(&MF_MT_FRAME_SIZE, ((s.w as u64) << 32) | s.h as u64)?;
                t.SetUINT64(&MF_MT_FRAME_RATE, ((s.fps as u64) << 32) | 1)?;
                t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, 0x100000001)?;
                t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as _)?;
                // Match the limited-range BT.601 coefficients used by nv12().
                t.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT601.0 as _)?;
                t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as _)?;
                if out {
                    t.SetUINT32(&MF_MT_AVG_BITRATE, s.bitrate)?
                } else {
                    t.SetUINT32(&MF_MT_DEFAULT_STRIDE, s.w)?
                }
            }
            Ok(t)
        };
        let video = writer.AddStream(&media(false, true)?)?;
        let audio = if s.audio {
            Some(writer.AddStream(&media(true, true)?)?)
        } else {
            None
        };
        let settings = attributes()?;
        settings.SetUINT32(&CODECAPI_AVEncNumWorkerThreads, 2)?;
        settings.SetUINT32(&CODECAPI_AVLowLatencyMode, 1)?;
        // At low target rates, large initial keyframes can dominate short clips.
        // Limit their precision only for Economy. Keep the target on older codecs.
        if let Some(min_qp) = s.compression.min_qp {
            settings.SetUINT32(&CODECAPI_AVEncVideoMinQP, min_qp)?;
        }
        // Some older Media Foundation builds do not accept codec options.
        let input = media(false, false)?;
        if writer.SetInputMediaType(video, &input, &settings).is_err() {
            writer.SetInputMediaType(video, &input, None)?;
        }
        if let Some(a) = audio {
            writer.SetInputMediaType(a, &media(true, false)?, None)?;
        }
        writer.BeginWriting()?;
        Ok(Self {
            writer,
            mf,
            video,
            audio,
            s,
            n: 0,
            yuv: None,
        })
    }
    unsafe fn buffer(&self, len: usize, fill: impl FnOnce(&mut [u8])) -> Res<IMFMediaBuffer> {
        let mut p = null_mut();
        (self.mf.buffer)(len as _, &mut p).ok()?;
        let b = IMFMediaBuffer::from_raw(p);
        let mut dst = null_mut();
        b.Lock(&mut dst, None, None)?;
        fill(std::slice::from_raw_parts_mut(dst, len));
        b.Unlock()?;
        b.SetCurrentLength(len as _)?;
        Ok(b)
    }
    unsafe fn write(&self, id: u32, b: &IMFMediaBuffer) -> Res<()> {
        let mut p = null_mut();
        (self.mf.sample)(&mut p).ok()?;
        let sample = IMFSample::from_raw(p);
        sample.AddBuffer(b)?;
        // Warm up the AAC encoder with one silent packet. Extend only the first
        // video frame by the same amount to keep subsequent timestamps aligned.
        let time = |n: i64| {
            n * 10_000_000 / self.s.fps as i64
                + if n > 0 && self.audio.is_some() {
                    AAC_LEAD * 10_000_000 / 48000
                } else {
                    0
                }
        };
        sample.SetSampleTime(time(self.n))?;
        sample.SetSampleDuration(time(self.n + 1) - time(self.n))?;
        self.writer.WriteSample(id, &sample)?;
        Ok(())
    }
    pub unsafe fn frame(&mut self, px: &[u8], pcm: &[u8], repeat: bool) -> Res<()> {
        // Each changed frame gets fresh storage. Never modify a submitted buffer.
        if !repeat || self.yuv.is_none() {
            let _timer = crate::metrics::timer(crate::metrics::CONVERT);
            // Drop our previous reference before allocating the next frame.
            // Samples still queued in MF hold their own references.
            self.yuv = None;
            self.yuv = Some(self.buffer((self.s.w * self.s.h * 3 / 2) as usize, |dst| {
                nv12(px, dst, self.s.w as usize)
            })?);
        }
        let _timer = crate::metrics::timer(crate::metrics::WRITE);
        self.write(self.video, self.yuv.as_ref().unwrap())?;
        if let Some(a) = self.audio {
            let prefix = if self.n == 0 {
                AAC_LEAD as usize * 4
            } else {
                0
            };
            let b = self.buffer(pcm.len() + prefix, |dst| {
                dst[..prefix].fill(0);
                dst[prefix..].copy_from_slice(pcm);
            })?;
            self.write(a, &b)?;
        }
        self.n += 1;
        Ok(())
    }
    pub unsafe fn finish(self) -> Res<()> {
        self.writer.Finalize()?;
        Ok(())
    }
}
fn nv12(px: &[u8], out: &mut [u8], w: usize) {
    let (y, uv) = out.split_at_mut(px.len() / 4);
    // Adjacent scanlines stay in cache while both luma and chroma are computed.
    for ((bgra, luma), chroma) in px
        .chunks_exact(w * 8)
        .zip(y.chunks_exact_mut(w * 2))
        .zip(uv.chunks_exact_mut(w))
    {
        // The largest weighted sum, including rounding, fits in 16 bits.
        for (v, c) in luma.iter_mut().zip(bgra.chunks_exact(4)) {
            *v = 16 + ((25 * c[0] as u16 + 129 * c[1] as u16 + 66 * c[2] as u16 + 128) >> 8) as u8;
        }
        let (top, bottom) = bgra.split_at(w * 4);
        for ((a, b), pair) in top
            .chunks_exact(8)
            .zip(bottom.chunks_exact(8))
            .zip(chroma.chunks_exact_mut(2))
        {
            let avg =
                |k: usize| (a[k] as i32 + a[4 + k] as i32 + b[k] as i32 + b[4 + k] as i32) >> 2;
            let (b, g, r) = (avg(0), avg(1), avg(2));
            pair[0] = (128 + ((112 * b - 74 * g - 38 * r + 128) >> 8)) as u8;
            pair[1] = (128 + ((112 * r - 94 * g - 18 * b + 128) >> 8)) as u8;
        }
    }
}

#[test]
fn nv12_range_and_chroma() {
    for (pixel, y, u, v) in [
        ([0, 0, 0, 255], 16, 128, 128),
        ([255, 255, 255, 0], 235, 128, 128),
        ([0, 0, 255, 255], 82, 90, 240),
        ([255, 0, 0, 0], 41, 240, 110),
    ] {
        let mut dest = [0u8; 6];
        nv12(&pixel.repeat(4), &mut dest, 2);
        assert_eq!(dest, [y, y, y, y, u, v]);
    }
}
