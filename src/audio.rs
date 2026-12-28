use super::Res;
use std::collections::VecDeque;
use std::{
    sync::{mpsc, Arc, Mutex},
    thread::{self, JoinHandle},
    time::Duration,
};
use windows::Win32::{Media::Audio::*, System::Com::*};
type Stereo = [f32; 2];
const RATE: u32 = 48000;
const LIMIT: usize = RATE as usize / 4;

#[derive(Default)]
struct Resampler {
    phase: u32,
    previous: Option<Stereo>,
    sum: Stereo,
}
impl Resampler {
    fn push(&mut self, rate: u32, value: Stereo, out: &mut Vec<Stereo>) {
        if rate == RATE {
            out.push(value);
            return;
        }
        if rate < RATE {
            let prev = self.previous.replace(value).unwrap_or(value);
            self.phase += RATE;
            while self.phase >= rate {
                self.phase -= rate;
                let t = 1. - self.phase as f32 / RATE as f32;
                out.push([
                    prev[0] + (value[0] - prev[0]) * t,
                    prev[1] + (value[1] - prev[1]) * t,
                ]);
            }
        } else {
            // Integrate over each output interval, including fractional edges.
            let mut left = RATE;
            while left > 0 {
                let take = left.min(rate - self.phase);
                for (dst, v) in self.sum.iter_mut().zip(value) {
                    *dst += v * take as f32;
                }
                self.phase += take;
                left -= take;
                if self.phase == rate {
                    out.push([self.sum[0] / rate as f32, self.sum[1] / rate as f32]);
                    self.sum = [0.; 2];
                    self.phase = 0;
                }
            }
        }
    }
}

struct Timeline {
    samples: VecDeque<Stereo>,
    front: i64,
    breaks: u64,
    dropped: u64,
    missing: u64,
    #[cfg(test)]
    packets: u64,
    #[cfg(test)]
    timed: u64,
    #[cfg(test)]
    last_delay: i64,
}
impl Timeline {
    fn new() -> Self {
        Self {
            samples: VecDeque::with_capacity(LIMIT),
            front: 0,
            breaks: 0,
            dropped: 0,
            missing: 0,
            #[cfg(test)]
            packets: 0,
            #[cfg(test)]
            timed: 0,
            #[cfg(test)]
            last_delay: 0,
        }
    }
    fn append(&mut self, at: i64, broken: bool, data: &[Stereo]) {
        if broken {
            self.breaks += 1
        }
        let end = self.front + self.samples.len() as i64;
        let gap = at - end;
        let mut skip = 0;
        if self.samples.is_empty() || gap >= LIMIT as i64 {
            self.dropped += self.samples.len() as u64;
            self.samples.clear();
            self.front = at;
        } else if broken || gap.abs() > 48 {
            if gap > 0 {
                for _ in 0..gap {
                    self.push([0.; 2])
                }
            } else {
                skip = (-gap) as usize;
            }
        }
        for &v in data.iter().skip(skip) {
            self.push(v)
        }
    }
    fn push(&mut self, v: Stereo) {
        if self.samples.len() == LIMIT {
            self.samples.pop_front();
            self.front += 1;
            self.dropped += 1;
        }
        self.samples.push_back(v)
    }
    fn take(&mut self, at: i64) -> Option<Stereo> {
        while self.front < at && !self.samples.is_empty() {
            self.samples.pop_front();
            self.front += 1;
            self.dropped += 1;
        }
        if self.front == at && !self.samples.is_empty() {
            self.front += 1;
            return self.samples.pop_front();
        }
        self.missing += 1;
        None
    }
}
struct Shared {
    inputs: Vec<Timeline>,
    error: Option<String>,
}
#[link(name = "kernel32")]
extern "system" {
    fn QueryPerformanceCounter(counter: *mut i64) -> i32;
    fn QueryPerformanceFrequency(frequency: *mut i64) -> i32;
}
fn clock() -> i64 {
    let (mut t, mut f) = (0, 0);
    unsafe {
        QueryPerformanceCounter(&mut t);
        QueryPerformanceFrequency(&mut f);
    }
    (t as i128 * 10_000_000 / f.max(1) as i128) as i64
}
fn to_samples(t: i64) -> i64 {
    (t as i128 * RATE as i128 / 10_000_000) as i64
}
fn downmix(mask: u32, channels: usize, get: impl Fn(usize) -> f32) -> Stereo {
    if channels <= 2 {
        return [get(0), get(channels - 1)];
    }
    let mut pair = [0.; 2];
    let mut bits = if mask == 0 { u32::MAX } else { mask };
    for i in 0..channels.min(32) {
        let bit = bits.trailing_zeros();
        if bit == 32 {
            break;
        }
        bits &= bits - 1;
        let v = get(i);
        match bit {
            0 => pair[0] += v,
            1 => pair[1] += v,
            2 => {
                pair[0] += 0.707 * v;
                pair[1] += 0.707 * v;
            }
            4 | 6 | 9 => pair[0] += 0.5 * v,
            5 | 7 | 10 => pair[1] += 0.5 * v,
            8 => {
                pair[0] += 0.35 * v;
                pair[1] += 0.35 * v;
            }
            _ => {}
        }
    }
    [pair[0] * 0.4, pair[1] * 0.4]
}
fn mix_samples(inputs: impl Iterator<Item = [f32; 2]>, gain: f32) -> [u8; 4] {
    let mut mix = [0f32; 2];
    for [l, r] in inputs {
        mix[0] += l;
        mix[1] += r;
    }
    let [a, b] = ((mix[0] * gain) as i16).to_le_bytes();
    let [c, d] = ((mix[1] * gain) as i16).to_le_bytes();
    [a, b, c, d]
}
struct Input {
    client: IAudioClient,
    cap: IAudioCaptureClient,
    rate: u32,
    channels: usize,
    bytes: usize,
    float: bool,
    mask: u32,
    resampler: Resampler,
    packet: Vec<Stereo>,
    next_position: Option<u64>,
    next_time: Option<i64>,
}
impl Drop for Input {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}
impl Input {
    unsafe fn open(loopback: bool) -> Res<Self> {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device =
            devices.GetDefaultAudioEndpoint(if loopback { eRender } else { eCapture }, eConsole)?;
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        let p = client.GetMixFormat()?;
        let f = *p;
        let tag = if f.wFormatTag == 65534 && f.cbSize >= 22 {
            (*(p as *const WAVEFORMATEXTENSIBLE)).SubFormat.data1
        } else {
            f.wFormatTag as u32
        };
        let mask = if f.wFormatTag == 65534 && f.cbSize >= 22 {
            (*(p as *const WAVEFORMATEXTENSIBLE)).dwChannelMask
        } else {
            0
        };
        let init = client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            if loopback {
                AUDCLNT_STREAMFLAGS_LOOPBACK
            } else {
                0
            },
            2_500_000,
            0,
            p,
            None,
        );
        CoTaskMemFree(Some(p.cast()));
        init?;
        let bytes = f.wBitsPerSample as usize / 8;
        let channels = f.nChannels as usize;
        if !matches!((tag, bytes), (1, 2..=4) | (3, 4))
            || channels == 0
            || f.nSamplesPerSec < 8000
            || bytes * channels != f.nBlockAlign as usize
        {
            return Err("WASAPI format".into());
        }
        let cap = client.GetService()?;
        Ok(Self {
            client,
            cap,
            rate: f.nSamplesPerSec,
            channels,
            bytes,
            float: tag == 3,
            mask,
            resampler: Resampler::default(),
            packet: Vec::with_capacity(2048),
            next_position: None,
            next_time: None,
        })
    }
    unsafe fn poll(&mut self, epoch: i64, shared: &Mutex<Shared>, idx: usize) -> Res<()> {
        for _ in 0..64 {
            if self.cap.GetNextPacketSize()? == 0 {
                break;
            }
            let (mut p, mut count, mut flags, mut position, mut stamp) =
                (std::ptr::null_mut(), 0, 0, 0, 0);
            self.cap.GetBuffer(
                &mut p,
                &mut count,
                &mut flags,
                Some(&mut position),
                Some(&mut stamp),
            )?;
            let broken = flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0
                || self.next_position.is_some_and(|n| n != position);
            if broken {
                self.resampler = Resampler::default();
            }
            self.next_position = Some(position + count as u64);
            let valid = flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 == 0 && stamp != 0;
            let at = if valid {
                to_samples(stamp as i64 - epoch)
            } else {
                self.next_time.filter(|_| !broken).unwrap_or_else(|| {
                    to_samples(clock() - epoch) - count as i64 * RATE as i64 / self.rate as i64
                })
            };
            self.packet.clear();
            for i in 0..count as usize {
                let get = |ch: usize| -> f32 {
                    if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || p.is_null() {
                        return 0.;
                    }
                    let ptr = p.add((i * self.channels + ch.min(self.channels - 1)) * self.bytes);
                    match (self.float, self.bytes) {
                        (true, _) => ptr.cast::<f32>().read_unaligned(),
                        (_, 2) => ptr.cast::<i16>().read_unaligned() as f32 / 32768.,
                        (_, 3) => {
                            i32::from_le_bytes([0, *ptr, *ptr.add(1), *ptr.add(2)]) as f32
                                / 2147483648.
                        }
                        _ => ptr.cast::<i32>().read_unaligned() as f32 / 2147483648.,
                    }
                };
                let pair = downmix(self.mask, self.channels, get);
                self.resampler.push(self.rate, pair, &mut self.packet);
            }
            self.cap.ReleaseBuffer(count)?;
            self.next_time = Some(at + self.packet.len() as i64);
            let mut state = shared.lock().unwrap();
            let q = &mut state.inputs[idx];
            #[cfg(test)]
            {
                q.packets += 1;
                if valid {
                    q.timed += 1;
                    q.last_delay = to_samples(clock() - epoch) - at - self.packet.len() as i64;
                }
            }
            q.append(at, broken, &self.packet);
        }
        Ok(())
    }
}

struct Worker {
    shared: Arc<Mutex<Shared>>,
    command: mpsc::Sender<bool>,
    ready: mpsc::Receiver<Result<(), String>>,
    join: Option<JoinHandle<()>>,
}
impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.command.send(false);
        if let Some(t) = self.join.take() {
            let _ = t.join();
        }
    }
}

unsafe fn collect(
    sound: bool,
    mic: bool,
    shared: &Mutex<Shared>,
    cmd: mpsc::Receiver<bool>,
    ready: &mpsc::Sender<Result<(), String>>,
) -> Res<()> {
    CoInitializeEx(None, COINIT_MULTITHREADED)?;
    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            unsafe { CoUninitialize() }
        }
    }
    let _guard = Guard;
    let mut inputs = Vec::new();
    for (i, enabled) in [sound, mic].into_iter().enumerate() {
        if enabled {
            let input = Input::open(i == 0).map_err(|e| format!("WASAPI ({}) · {e}", i + 1))?;
            inputs.push((i + 1, input));
        }
    }
    ready.send(Ok(()))?;
    if !cmd.recv()? {
        return Ok(());
    }
    let epoch = clock();
    for (id, input) in &inputs {
        input
            .client
            .Start()
            .map_err(|e| format!("WASAPI ({id}) · {e}"))?;
    }
    ready.send(Ok(()))?;
    loop {
        for (idx, (id, input)) in inputs.iter_mut().enumerate() {
            input
                .poll(epoch, shared, idx)
                .map_err(|e| format!("WASAPI ({id}) · {e}"))?;
        }
        if !matches!(
            cmd.recv_timeout(Duration::from_millis(5)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ) {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
thread_local! {
    static TEST_INPUT:std::cell::RefCell<Option<Arc<Mutex<Shared>>>>=const{std::cell::RefCell::new(None)};
}

pub struct Mixer {
    worker: Option<Worker>,
    at: i64,
}
impl Mixer {
    pub fn open(sound: bool, mic: bool) -> Res<Self> {
        #[cfg(test)]
        if let Some(shared) = TEST_INPUT.with(|slot| slot.borrow().clone()) {
            let (command, rx) = mpsc::channel();
            let (tx, ready) = mpsc::channel();
            let join = thread::spawn(move || {
                if rx.recv() == Ok(true) {
                    let _ = tx.send(Ok(()));
                    let _ = rx.recv();
                }
            });
            return Ok(Self {
                worker: Some(Worker {
                    shared,
                    command,
                    ready,
                    join: Some(join),
                }),
                at: 0,
            });
        }
        if !sound && !mic {
            return Ok(Self {
                worker: None,
                at: 0,
            });
        }
        let shared = Arc::new(Mutex::new(Shared {
            error: None,
            inputs: (0..(sound as usize + mic as usize))
                .map(|_| Timeline::new())
                .collect(),
        }));
        let audio = Arc::clone(&shared);
        let (command, rx) = mpsc::channel();
        let (tx, ready) = mpsc::channel();
        let join = thread::Builder::new()
            .name("WASAPI".into())
            .spawn(move || {
                if let Err(e) = unsafe { collect(sound, mic, &audio, rx, &tx) } {
                    let err = e.to_string();
                    audio.lock().unwrap().error = Some(err.clone());
                    let _ = tx.send(Err(err));
                }
            })?;
        let worker = Worker {
            shared,
            command,
            ready,
            join: Some(join),
        };
        worker.ready.recv()??;
        Ok(Self {
            worker: Some(worker),
            at: 0,
        })
    }
    pub fn start(&self) -> Res<()> {
        if let Some(w) = &self.worker {
            w.command.send(true)?;
            w.ready.recv()??;
        }
        Ok(())
    }
    pub fn read(&mut self, count: usize, pcm: &mut Vec<u8>) -> Res<()> {
        pcm.clear();
        let Some(w) = &self.worker else { return Ok(()) };
        let mut state = w.shared.lock().unwrap();
        if let Some(e) = &state.error {
            return Err(e.clone().into());
        }
        let gain = 32767. / state.inputs.len() as f32;
        pcm.reserve(count * 4);
        for _ in 0..count {
            pcm.extend_from_slice(&mix_samples(
                state.inputs.iter_mut().filter_map(|q| q.take(self.at)),
                gain,
            ));
            self.at += 1;
        }
        Ok(())
    }
}
#[test]
fn resampling_and_mix() {
    for rate in [8000, 16000, 44100, 48000, 96000, 192000] {
        let mut q = Vec::new();
        let mut resampler = Resampler::default();
        for _ in 0..rate {
            resampler.push(rate, [1., -1.], &mut q);
        }
        assert_eq!(q.len(), 48000);
        assert_eq!(resampler.phase, 0);
    }
    assert_eq!(mix_samples(std::iter::empty(), 32767.), [0; 4]);
    assert_eq!(
        mix_samples([[1., -1.], [1., -1.]].into_iter(), 21000.),
        [255, 127, 0, 128]
    );
    assert_eq!(
        mix_samples([[1., -1.], [-1., 1.]].into_iter(), 21000.),
        [0; 4]
    );
}

#[test]
fn bounded_timeline_and_breaks() {
    let mut q = Timeline::new();
    q.append(0, false, &vec![[0.25; 2]; LIMIT + 8]);
    assert_eq!((q.samples.len(), q.dropped), (LIMIT, 8));
    assert_eq!(q.take(0), None);
    assert_eq!(q.take(8), Some([0.25; 2]));
    q.append(48000, true, &[[1.; 2]]);
    assert_eq!(q.take(47999), None);
    assert_eq!(q.take(48000), Some([1.; 2]));
    assert_eq!(q.breaks, 1);
    assert_eq!(to_samples(10_000_000), 48000);
}
#[test]
fn audio_fidelity() {
    let mut r = Resampler::default();
    let mut out = vec![];
    r.push(96000, [1.; 2], &mut out);
    r.push(96000, [-1.; 2], &mut out);
    assert_eq!(out, vec![[0.; 2]]);
    let center = downmix(63, 6, |i| if i == 2 { 1. } else { 0. });
    assert!(center[0] > 0. && center[0] == center[1]);
    assert_eq!(
        mix_samples([[1.; 2], [1.; 2]].into_iter(), 32767. / 2.),
        [255, 127, 255, 127]
    );
    assert!(Mixer::open(false, false).unwrap().worker.is_none());
}

// Explicit opt-in only. No COM sink, no file output, no desktop reads.
#[test]
#[ignore]
fn audio_clock_probe() {
    if std::env::var("CASTIRON_AUDIO_CHECK").as_deref() != Ok("1") {
        return;
    }
    let mut mixer = Mixer::open(true, true).unwrap();
    let stats = Arc::clone(&mixer.worker.as_ref().unwrap().shared);
    let mut pcm = Vec::new();
    let start = std::time::Instant::now();
    mixer.start().unwrap();
    for i in 1..=148 {
        let due = Duration::from_micros(i * 1_000_000 / 15 + 40_000);
        if start.elapsed() >= Duration::from_millis(9940) {
            break;
        }
        thread::sleep(due.saturating_sub(start.elapsed()));
        mixer.read(3200, &mut pcm).unwrap();
        pcm.fill(0);
    }
    drop(mixer);
    let elapsed = start.elapsed();
    let mut s = stats.lock().unwrap();
    for (i, q) in s.inputs.iter_mut().enumerate() {
        eprintln!("source={} duration_ms={} packets={} with_clock={} breaks={} missing_frames={} dropped_frames={} queued_frames={} last_packet_age_ms={:.1}",
            i,elapsed.as_millis(),q.packets,q.timed,q.breaks,q.missing,q.dropped,q.samples.len(),q.last_delay as f64/48.);
        q.samples.clear();
    }
    assert!(s.error.is_none());
}

#[test]
fn staggered_start_and_clock_drift() {
    let mut mic = Timeline::new();
    let mut speakers = Timeline::new();
    let packet = [[1.; 2]; 480];
    // Simulate opposite clock errors of 100 ppm for a full hour, plus a
    // 49 ms playback offset. The capture consumer trails the input by 40 ms.
    let mut worst = 0i64;
    let mut next = [0i64; 2];
    for n in 0..360_000i64 {
        let start = n * 480;
        for (i, q) in [&mut mic, &mut speakers].into_iter().enumerate() {
            loop {
                let sample = next[i];
                let wall = if i == 0 {
                    sample - sample / 10000
                } else {
                    sample + sample / 10000
                };
                if wall > start {
                    break;
                }
                let stamp = wall + if i == 1 { 2352 } else { 0 };
                q.append(stamp, false, &packet);
                assert!(q.samples.len() <= LIMIT);
                worst = worst.max((q.front + q.samples.len() as i64 - stamp - 480).abs());
                next[i] += 480;
            }
        }
        if n >= 4 {
            for t in start - 1920..start - 1440 {
                let m = mic.take(t);
                let s = speakers.take(t);
                if t < 2352 {
                    assert!(s.is_none());
                }
                if t == 0 {
                    assert_eq!(m, Some([1.; 2]));
                }
            }
        }
    }
    assert!(worst <= 48, "timing error {worst} samples");
}

// Inject a device invalidation into the same queue the WASAPI worker uses.
// No device is opened or reconfigured. The recording must retain its prefix.
#[test]
fn lost_device_finalizes_both_containers() {
    use crate::{
        capture::{record_from, Rect},
        Settings,
    };
    let dir = std::env::current_dir()
        .unwrap()
        .join("target/samples/audio-loss");
    let r = Rect {
        x: 0,
        y: 0,
        w: 320,
        h: 240,
    };
    for id in [1, 2] {
        for mp4 in [false, true] {
            let mut cfg = Settings::defaults();
            cfg.fps = 15;
            cfg.sound = true;
            cfg.mic = true;
            cfg.en = true;
            cfg.mp4 = mp4;
            cfg.dirs[0] = dir.clone();
            let shared = Arc::new(Mutex::new(Shared {
                inputs: vec![Timeline::new(), Timeline::new()],
                error: None,
            }));
            TEST_INPUT.with(|slot| slot.replace(Some(Arc::clone(&shared))));
            let (stop, rx) = mpsc::channel();
            let mut n = 0;
            let result = unsafe {
                record_from(&cfg, r, rx, 0, |surface| {
                    surface.test_pixels_mut().fill(64 + n * 16);
                    let mut state = shared.lock().unwrap();
                    if n == 3 {
                        state.error = Some(format!("WASAPI ({id}) · device invalidated"));
                        stop.send(())?;
                    } else {
                        for (i, q) in state.inputs.iter_mut().enumerate() {
                            let mut pcm = vec![[0.; 2]; 3200];
                            pcm[..480].fill(if i == 0 { [0.5, 0.] } else { [0., 0.5] });
                            q.append(n as i64 * 3200, false, &pcm);
                        }
                    }
                    n += 1;
                    Ok(())
                })
            };
            TEST_INPUT.with(|slot| slot.replace(None));
            let err = result.err().unwrap().to_string();
            let label = format!("WASAPI ({id})");
            assert!(
                err.contains(&label) && err.contains("Saved (1)") && !err.contains(".partial."),
                "{err}"
            );
            let path = std::path::Path::new(err.rsplit_once(" · ").unwrap().1);
            assert!(path.is_file());
            assert_eq!(path.extension().unwrap(), if mp4 { "mp4" } else { "avi" });
        }
    }
}
