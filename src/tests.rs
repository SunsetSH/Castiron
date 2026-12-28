use super::*;
#[test]
fn formats() {
    unsafe {
        use windows::Win32::System::Com::*;
        CoInitializeEx(None, COINIT_MULTITHREADED).unwrap();
        std::fs::create_dir_all("target/samples").unwrap();
        for audio in [false, true] {
            let s = Spec {
                w: 640,
                h: 360,
                fps: 15,
                compression: video::Compression::full_color(70),
                bitrate: 1000000,
                audio,
            };
            let path = format!("target/samples/test-{audio}");
            let mut avi =
                avi::Avi::new(std::fs::File::create(format!("{path}.avi")).unwrap(), s).unwrap();
            let mut mp = mp4::Mp4::new(
                &format!(
                    "{}.mp4",
                    std::env::current_dir().unwrap().join(&path).display()
                ),
                s,
            )
            .unwrap();
            let mut px = vec![0u8; 640 * 360 * 4];
            let mut pcm = vec![0u8; 3200 * 4];
            for i in 0..30 {
                for (j, p) in px.chunks_exact_mut(4).enumerate() {
                    p[2] = if (j % 640) / 20 == i { 255 } else { 30 };
                    p[1] = (j / 640) as u8;
                }
                for (j, p) in pcm.chunks_exact_mut(4).enumerate() {
                    let v = (((i * 3200 + j) as f32 * 0.057596).sin() * 8000.) as i16;
                    p[..2].copy_from_slice(&v.to_le_bytes());
                    p[2..].copy_from_slice(&v.to_le_bytes());
                }
                avi.frame(&px, &pcm, false).unwrap();
                mp.frame(&px, &pcm, false).unwrap();
            }
            avi.finish().unwrap();
            mp.finish().unwrap();
        }
        CoUninitialize();
    }
}
#[test]
fn previews() {
    unsafe {
        std::fs::create_dir_all("target/samples").unwrap();
        let mut v = View::new(
            Settings::defaults(),
            vec![Rect {
                x: 0,
                y: 0,
                w: 1920,
                h: 1080,
            }],
        );
        v.c.dirs = [
            "C:\\Videos\\Castiron".into(),
            "D:\\Pictures\\Castiron".into(),
        ];
        v.c.sound = true;
        for i in 0..11 {
            v.settings = i % 2 == 1;
            v.c.en = i > 1;
            v.active = i == 2;
            v.mb_min = if v.active { 640 } else { 0 };
            v.elapsed = std::time::Duration::from_secs(if v.active { 123 } else { 0 });
            if i >= 4 {
                v.c.en = false;
                v.c.keys = [(7 << 8) | 145, (7 << 8) | 120];
                v.c.dirs[0]="C:\\Очень длинное название папки\\Подпапка\\Ещё одна длинная папка для записей\\Записи".into();
                v.focus = if i == 4 { 16 } else { 10 };
                v.tip = i == 5;
                v.hover = v.focus;
            }
            if i >= 6 {
                v.settings = false;
                v.c.short_side = if i == 6 || i == 9 { 0 } else { 900 };
                v.c.en = i >= 8;
                v.c.keys = [119, 120];
                v.tip = false;
                v.focus = 18;
                v.hover = 18;
                v.last = Some("Castiron_2026-12-28_18-12-12_230.mp4".into());
                v.status =
                    v.c.tr(
                        "Сохранено · 2026-12-28_18-12-12_230.mp4",
                        "Saved · 2026-12-28_18-12-12_230.mp4",
                    )
                    .into();
            }
            if i == 10 {
                v.status.clear();
                v.last = None;
                v.c.en = false;
                v.c.mp4 = true;
                v.c.short_side = 0;
                v.c.fps = 60;
                v.focus = 20;
            }
            let scale = if (4..=5).contains(&i) { 150 } else { 100 };
            let s = Surface::new(W * scale / 100, H * scale / 100).unwrap();
            draw(&s, &v);
            image(
                &s,
                std::fs::File::create(format!("target/samples/view{i}.png")).unwrap(),
                false,
            )
            .unwrap();
        }
    }
}
#[test]
fn settings_and_keys() {
    let mut c = Settings::defaults();
    c.apply("monitor=999\nquality=-1\nvideo=C:\\Видео=архив\nrecord=119\nshot=119\nmic=true\nphotos=relative");
    assert_eq!(c.keys, [119, 120]);
    assert_eq!((c.short_side, c.fps), (0, 30));
    assert!(c.mic);
    assert!(c.dirs[1].is_absolute());
    assert!(c.dirs[0].ends_with("Видео=архив"));
    assert!(!valid(123));
    assert!(!valid(65));
    assert!(!valid(0));
    assert!(valid(577));
    assert_eq!(key_label(577), "Ctrl+A");
    let v = View::new(
        c,
        vec![Rect {
            x: 0,
            y: 0,
            w: 800,
            h: 600,
        }],
    );
    assert_eq!(v.c.screen, 0);
}
#[test]
fn geometry_and_navigation() {
    for (w, h) in [(1, 1), (801, 601), (1080, 1920), (7680, 2160), (1920, 1080)] {
        let r = Rect { x: -w, y: 0, w, h };
        let mut c = Settings::defaults();
        for fps in video::FPS {
            c.fps = fps;
            let s = c.spec(r);
            assert_eq!((s.w, s.h), (w as u32, h as u32));
            assert_eq!(48000 % s.fps, 0);
        }
        let mut v = View::new(c, vec![r]);
        for page in [true, false] {
            v.settings = page;
            let items: Vec<_> = v.items().collect();
            v.focus = NONE;
            for b in &items {
                v.focus = v.next_focus(false);
                assert_eq!(v.focus, b.id);
            }
            assert_eq!(v.next_focus(false), items[0].id);
            v.focus = items[0].id;
            assert_eq!(v.next_focus(true), items.last().unwrap().id);
            for item in &items {
                assert!(item.x >= 0 && item.y >= 0 && item.x + item.w <= W && item.y + item.h <= H);
                assert_eq!(
                    items
                        .iter()
                        .filter(|b| b.hit(item.x + item.w / 2, item.y + item.h / 2))
                        .count(),
                    1
                );
            }
            v.active = true;
            assert!(!v.enabled(7));
            assert!(v.enabled(16) && v.enabled(17));
            v.active = false;
        }
    }
}
#[test]
fn files_and_screenshot() {
    unsafe {
        let dir = std::env::current_dir()
            .unwrap()
            .join("target/samples/тест=снимки");
        let mut names = std::collections::HashSet::new();
        for _ in 0..20 {
            let (f, p) = create(&dir, "tmp").unwrap();
            drop(f);
            assert!(names.insert(p));
        }
        for p in names {
            assert!(p.is_file())
        }
        let s = Surface::new(321, 207).unwrap();
        let brush = CreateSolidBrush(0x003366cc);
        FillRect(
            s.dc,
            &RECT {
                left: 0,
                top: 0,
                right: 321,
                bottom: 207,
            },
            brush,
        );
        DeleteObject(brush);
        for jpg in [false, true] {
            let (f, path) = create(&dir, if jpg { "jpg" } else { "png" }).unwrap();
            image(&s, f, jpg).unwrap();
            assert!(create(&path, "tmp").is_err());
            if !jpg {
                let mut decoder = png::Decoder::new(std::fs::File::open(path).unwrap())
                    .read_info()
                    .unwrap();
                let mut bytes = vec![0; decoder.output_buffer_size()];
                decoder.next_frame(&mut bytes).unwrap();
                assert_eq!(&bytes[..3], &[204, 102, 51]);
            }
        }
        assert!(Surface::new(65536, 2).is_err());
    }
}
#[test]
fn recording_lifecycle() {
    unsafe {
        let mut c = Settings::defaults();
        c.dirs[0] = std::env::current_dir()
            .unwrap()
            .join("target/samples/lifecycle");
        for mp in [false, true] {
            c.mp4 = mp;
            for early in [true, false] {
                let (tx, rx) = std::sync::mpsc::channel();
                if early {
                    tx.send(()).unwrap()
                }
                let mut grabs = 0;
                let path = record_from(
                    &c,
                    Rect {
                        x: 0,
                        y: 0,
                        w: 960,
                        h: 540,
                    },
                    rx,
                    0,
                    |s| {
                        grabs += 1;
                        PatBlt(
                            s.dc,
                            0,
                            0,
                            s.w,
                            s.h,
                            if grabs < 4 { BLACKNESS } else { WHITENESS },
                        );
                        if grabs == 8 {
                            tx.send(()).unwrap()
                        }
                        Ok(())
                    },
                )
                .unwrap();
                assert!(path.path.metadata().unwrap().len() > 500);
                assert_eq!(grabs, if early { 1 } else { 8 });
            }
        }
    }
}
#[test]
fn economy_throughput() {
    let s = Settings {
        fps: 15,
        short_side: 720,
        ..Settings::defaults()
    }
    .spec(Rect {
        x: 0,
        y: 0,
        w: 1920,
        h: 1080,
    });
    let mut px = vec![0u8; (s.w * s.h * 4) as usize];
    for (i, p) in px.chunks_exact_mut(4).enumerate() {
        p[0] = (i / 23) as u8;
        p[1] = (i / 537) as u8;
        p[2] = (i / 17) as u8;
    }
    let (file, path) = create(std::path::Path::new("target/samples"), "avi").unwrap();
    let mut a = avi::Avi::new(file, s).unwrap();
    let start = std::time::Instant::now();
    for _ in 0..60 {
        a.frame(&px, &[], false).unwrap();
    }
    a.finish().unwrap();
    eprintln!(
        "1280x720 MJPEG: {:.2} ms/frame, {} bytes/60 frames",
        start.elapsed().as_secs_f64() * 1000. / 60.,
        path.metadata().unwrap().len()
    );
    assert!(path.is_file());
}
#[test]
fn gdi_capture_and_scaling() {
    unsafe {
        let source = Surface::new(1920, 1080).unwrap();
        let brush = CreateSolidBrush(0x003366cc);
        FillRect(
            source.dc,
            &RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            },
            brush,
        );
        DeleteObject(brush);
        PatBlt(source.dc, 960, 0, 960, 1080, WHITENESS);
        for w in [1920, 1280, 960] {
            let mut dest = Surface::new(w, w * 9 / 16).unwrap();
            assert_ne!(
                dest.copy_from_dc(
                    source.dc,
                    Rect {
                        x: 0,
                        y: 0,
                        w: 1920,
                        h: 1080
                    }
                ),
                0
            );
            let px = dest.pixels();
            assert_eq!(&px[..3], &[51, 102, 204]);
            assert_eq!(&px[px.len() - 4..px.len() - 1], &[255; 3]);
        }
    }
}

// Separate process per profile so peak working sets are independent.
// Uses a generated desktop-like pattern, never the interactive desktop.
#[test]
#[ignore]
fn profile_recording() {
    unsafe {
        #[link(name = "psapi")]
        extern "system" {
            fn GetProcessMemoryInfo(process: isize, info: *mut u32, len: u32) -> i32;
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn GetProcessTimes(
                h: isize,
                creation: *mut u64,
                exit: *mut u64,
                kernel: *mut u64,
                user: *mut u64,
            ) -> i32;
        }
        #[link(name = "user32")]
        extern "system" {
            fn GetGuiResources(h: isize, flags: u32) -> u32;
        }
        let cpu = || {
            let (mut a, mut b, mut k, mut u) = (0, 0, 0, 0);
            assert_ne!(GetProcessTimes(-1, &mut a, &mut b, &mut k, &mut u), 0);
            (k + u) / 10000
        };
        let memory = || {
            #[repr(C)]
            struct Counters {
                size: u32,
                faults: u32,
                fields: [usize; 9],
            }
            let size = std::mem::size_of::<Counters>() as u32;
            let mut info = Counters {
                size,
                faults: 0,
                fields: [0; 9],
            };
            assert_ne!(GetProcessMemoryInfo(-1, &mut info.size, size), 0);
            (
                info.fields[0] / 1024,
                info.fields[1] / 1024,
                info.fields[8] / 1024,
                GetGuiResources(-1, 0),
            )
        };
        let mode = std::env::var("PROFILE_CASE").unwrap();
        #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
        eprintln!(
            "avx2={} threads={} arch={}",
            std::is_x86_feature_detected!("avx2"),
            std::thread::available_parallelism().map_or(0, usize::from),
            std::env::consts::ARCH
        );
        let mut c = Settings::defaults();
        let simulated = std::env::var("PROFILE_AUDIO").as_deref() == Ok("click");
        SYNTHETIC_AUDIO.with(|v| v.set(simulated));
        c.mp4 = mode.ends_with(".mp4");
        if let Ok(value) = std::env::var("PROFILE_QUALITY") {
            c.apply(&format!("video_quality={value}"));
        }
        let fps = std::env::var("PROFILE_FPS").unwrap_or_else(|_| "30".into());
        let limit = std::env::var("PROFILE_SIZE").unwrap_or_else(|_| "0".into());
        c.apply(&format!("fps={fps}\nshort_side={limit}"));
        c.dirs[0] = std::env::current_dir().unwrap().join("target/profile");
        let r = Rect {
            x: 0,
            y: 0,
            w: std::env::var("PROFILE_W")
                .ok()
                .and_then(|n| n.parse().ok())
                .unwrap_or(1920),
            h: std::env::var("PROFILE_H")
                .ok()
                .and_then(|n| n.parse().ok())
                .unwrap_or(1080),
        };
        let spec = c.spec(r);
        let scene = std::env::var("PROFILE_SCENE").unwrap_or_else(|_| "stripe".into());
        let mut source = Surface::new(r.w, r.h).unwrap();
        let ptr = source.test_pixels_mut().as_mut_ptr();
        for y in 0..r.h as usize {
            for x in 0..r.w as usize {
                let v = ((x * 19 + y * 13) ^ ((x / 27 + y / 16) * 81)) as u8;
                let p = ptr.add((y * r.w as usize + x) * 4);
                *p = v / 3 + 70;
                *p.add(1) = v / 4 + 100;
                *p.add(2) = v / 5 + 120;
            }
        }
        SetBkMode(source.dc, TRANSPARENT as _);
        SetTextColor(source.dc, 0xFFFFFF);
        for y in (0..r.h).step_by(23) {
            for x in (0..r.w).step_by(300) {
                TextOutW(
                    source.dc,
                    x,
                    y,
                    wide("Castiron   0123456789   ABCD").as_ptr(),
                    26,
                );
            }
        }
        GdiFlush();
        std::fs::create_dir_all(&c.dirs[0]).unwrap();
        image(
            &source,
            std::fs::File::create(c.dirs[0].join("reference.png")).unwrap(),
            false,
        )
        .unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let mut n = 0;
        let seconds = std::env::var("PROFILE_SECONDS")
            .ok()
            .and_then(|v| v.parse::<i32>().ok())
            .unwrap_or(3);
        let base = memory();
        let started = std::time::Instant::now();
        let cpu0 = cpu();
        let mut first = None;
        let mut next = 1;
        let mut last_flash = None;
        let stall = std::env::var_os("PROFILE_STALL").is_some();
        let mut peak_private = base.2;
        metrics::STATS.with(|stats| *stats.borrow_mut() = metrics::Stats::default());
        let file = record_from(&c, r, rx, 0, |s| {
            let elapsed = first.get_or_insert_with(std::time::Instant::now).elapsed();
            if scene == "scroll" && n > 0 {
                let dy = 5;
                BitBlt(source.dc, 0, 0, r.w, r.h - dy, source.dc, 0, dy, SRCCOPY);
                BitBlt(source.dc, 0, r.h - dy, r.w, dy, source.dc, 0, 0, SRCCOPY);
            }
            assert_ne!(s.copy_from_dc(source.dc, r), 0);
            if n > 0 {
                match scene.as_str() {
                    "static" | "scroll" => {}
                    "motion" if n % 2 == 1 => {
                        PatBlt(s.dc, 0, 0, s.w, s.h, DSTINVERT);
                    }
                    "motion" => {}
                    _ => {
                        PatBlt(s.dc, ((n * 19) % s.w) - 100, 0, 100, s.h, DSTINVERT);
                    }
                }
            }
            if stall && n == 6 {
                std::thread::sleep(std::time::Duration::from_millis(155));
            }
            if simulated && last_flash != Some(elapsed.as_secs()) {
                last_flash = Some(elapsed.as_secs());
                PatBlt(s.dc, s.w - 60, 0, 60, 60, WHITENESS);
            }
            n += 1;
            if elapsed.as_secs() >= next {
                let info = memory();
                peak_private = peak_private.max(info.2);
                eprintln!("second {} {:?}", next, info);
                next += 1;
            }
            // The current captured image covers the next frame interval.
            if elapsed.as_secs_f64() + 1. / spec.fps as f64 >= seconds as f64 {
                tx.send(()).unwrap()
            }
            Ok(())
        })
        .unwrap();
        eprintln!(
            "{mode} {}x{} peak/resident/private KiB baseline {:?}, end {:?}",
            spec.w,
            spec.h,
            base,
            memory()
        );
        SYNTHETIC_AUDIO.with(|v| v.set(false));
        let actual = started.elapsed();
        let used = cpu() - cpu0;
        metrics::STATS.with(|stats|{
            let mut st=stats.borrow_mut();
            eprintln!("scene={scene} wall_ms={} cpu_ms={used} captures={n} frames={} late={} static={} file_ms={} peak_private_KiB={peak_private} bytes={} parts={}",actual.as_millis(),st.frames,st.late,st.unchanged,st.frames*1000/spec.fps as u64,file.path.metadata().unwrap().len(),file.parts);
            eprintln!("late_percent={:.3} economy_limit={}",st.late as f64*100.0/st.frames.max(1) as f64,
                if st.late*100<=st.frames{"PASS"}else{"FAIL"});
            for (label,v) in ["startup","grab","convert","write","finish","compare"].iter().zip(st.timings.iter_mut()){
                if v.is_empty(){continue}
                v.sort_unstable();
                eprintln!("{label} median/p95 us {} {}",v[v.len()/2],v[(v.len()*95).div_ceil(100)-1]);
            }
        });
        assert_eq!(
            std::path::Path::new(&mode).file_name().unwrap(),
            mode.as_str()
        );
        let dest = c.dirs[0].join(mode);
        if !dest.exists() {
            std::fs::rename(file.path, dest).unwrap()
        } else {
            eprintln!("Saved {:?}", file.path);
        }
    }
}

#[test]
fn profile_compatibility() {
    let r = Rect {
        x: -2560,
        y: 0,
        w: 2560,
        h: 1440,
    };
    for id in 0..4 {
        let mut c = Settings::defaults();
        c.apply(&format!(
            "quality={id}\nmp4=true\nindicator=false\nmic=true\nen=false"
        ));
        assert_eq!((c.short_side, c.fps), (0, 30));
        assert!(c.mp4 && c.mic && !c.indicator);
        assert_eq!(c.quality, video::Quality::Balanced);
        c.apply("short_side=1080\nfps=60\nquality=0");
        let mut loaded = Settings::defaults();
        loaded.apply(&c.serialize());
        let mut v = View::new(loaded, vec![r]);
        assert_eq!(v.options(4)[v.choice(4)], "1920 × 1080");
        assert_eq!(v.options(20)[v.choice(20)], "60");
        assert_eq!(v.options(20), ["15", "20", "24", "30", "60"]);
        for fps in [15, 60, 30] {
            v.c.fps = fps;
            for mp4 in [true, false] {
                v.c.mp4 = mp4;
                let spec = v.c.spec(r);
                assert_eq!(
                    (spec.w, spec.h, spec.fps, spec.compression.jpeg),
                    (1920, 1080, fps, 85)
                );
            }
        }
        v.c.apply("fps=10\nshort_side=9999");
        assert_eq!((v.c.short_side, v.c.fps), (0, 30));
        v.active = true;
        assert!(
            !v.enabled(4) && !v.enabled(20) && !v.enabled(21) && v.enabled(16) && v.enabled(17)
        );
    }
}
#[test]
fn selected_area_limits() {
    let m = Rect {
        x: -1920,
        y: -120,
        w: 1920,
        h: 1080,
    };
    let mut c = Settings::defaults();
    c.apply("region=DISPLAY2|-1920,-120,1920,1080|-1810,-91,1281,721");
    let sel = c.region.as_ref().unwrap();
    assert!(sel.valid(m, "DISPLAY2"));
    assert!(!sel.valid(m, "DISPLAY1"));
    assert_eq!(sel, &region::Selection::parse(&sel.serialize()));
    assert!(!region::Selection::parse("broken").valid(m, "DISPLAY2"));
    assert!(
        !region::Selection::parse("DISPLAY2|-1920,-120,1920,1080|-1,0,2147483647,720")
            .valid(m, "DISPLAY2")
    );
    let a = sel.area;
    assert_eq!((c.spec(a).w, c.spec(a).h), (1281, 721));
    assert_eq!((a.w, a.h), (1281, 721));
    assert_eq!(cursor_axis(-1710, a.x, 4, a.w, a.w), 96);
    assert_eq!(cursor_axis(-1710, a.x, 4, a.w, 640), 47);
    assert_eq!(cursor_axis(-1811, a.x, 0, a.w, 640), -1);
    let local = Rect {
        x: 0,
        y: 0,
        w: 50,
        h: 60,
    };
    assert_eq!(region::adjust(local, m, -1, 0, false), local);
    assert_eq!(region::adjust(local, m, 3000, 0, true).w, m.w);
}
#[test]
fn stop_during_photo() {
    let mut v = View::new(
        Settings::defaults(),
        vec![Rect {
            x: 0,
            y: 0,
            w: 800,
            h: 600,
        }],
    );
    v.shooting = true;
    assert!(!v.enabled(16));
    v.active = true;
    assert!(v.enabled(16) && !v.enabled(17));
    v.closing = true;
    assert!(!v.enabled(16));
}
#[test]
fn no_overwrite() {
    let dir = std::env::current_dir()
        .unwrap()
        .join("target/samples/collision");
    let (f, p) = create(&dir, "partial.avi").unwrap();
    drop(f);
    let dest = p.with_extension("").with_extension("avi");
    let original = std::fs::File::options()
        .create_new(true)
        .write(true)
        .open(&dest)
        .unwrap();
    drop(original);
    let actual = publish(&p).unwrap();
    assert_ne!(actual, dest);
    assert!(actual.exists() && dest.exists());
}
#[test]
fn capture_failure_closes_valid_prefix() {
    unsafe {
        let mut c = Settings::defaults();
        c.dirs[0] = std::env::current_dir()
            .unwrap()
            .join("target/samples/interrupted");
        for mp4 in [false, true] {
            c.mp4 = mp4;
            let (_tx, rx) = std::sync::mpsc::channel();
            let mut n = 0;
            let err = record_from(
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
                    n += 1;
                    if n == 3 {
                        return Err("simulated capture failure".into());
                    }
                    PatBlt(s.dc, 0, 0, s.w, s.h, WHITENESS);
                    Ok(())
                },
            )
            .err()
            .unwrap()
            .to_string();
            assert!(err.contains("simulated capture failure"));
            let path = std::path::Path::new(err.rsplit(" · ").next().unwrap());
            assert!(
                path.is_file() && !path.to_string_lossy().contains(".partial."),
                "{err}"
            );
        }
    }
}
#[test]
fn recording_counts_stalls() {
    unsafe {
        let mut c = Settings::defaults();
        c.dirs[0] = std::env::current_dir()
            .unwrap()
            .join("target/samples/stalls");
        let (tx, rx) = std::sync::mpsc::channel();
        let mut n = 0;
        metrics::STATS.with(|s| *s.borrow_mut() = Default::default());
        let saved = record_from(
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
                n += 1;
                PatBlt(s.dc, 0, 0, s.w, s.h, WHITENESS);
                if n == 2 {
                    std::thread::sleep(std::time::Duration::from_millis(230))
                }
                if n == 4 {
                    tx.send(()).unwrap()
                }
                Ok(())
            },
        )
        .unwrap();
        assert!(saved.path.exists());
        metrics::STATS.with(|s| {
            let s = s.borrow();
            assert!(s.late > 0 && s.unchanged >= 2);
            assert_eq!(s.frames, s.late + 4);
        });
    }
}

#[test]
fn russian_labels_and_legacy_settings() {
    let mut c = Settings::defaults();
    c.en = false;
    c.apply("quality=1\nmonitor=0\nmp4=true");
    let v = View::new(
        c,
        vec![Rect {
            x: 0,
            y: 0,
            w: 1920,
            h: 1080,
        }],
    );
    let opt = v.options(4);
    assert_eq!(opt[0], "Исходное · 1920 × 1080");
    assert_eq!(opt[1], "1600 × 900");
    assert_eq!(v.info(), "≈ 51 МБ/мин");
    assert_eq!(v.options(3)[1], "Выбрать область…");
    assert!(v.options(3)[0].starts_with("Основной"));
}

#[test]
fn native_crop_excludes_outer_pixels() {
    unsafe {
        let src = Surface::new(1390, 830).unwrap();
        PatBlt(src.dc, 0, 0, src.w, src.h, WHITENESS);
        let r = Rect {
            x: 38,
            y: 31,
            w: 1281,
            h: 721,
        };
        PatBlt(src.dc, r.x, r.y, r.w, r.h, BLACKNESS);
        SetPixel(src.dc, r.x + r.w - 1, r.y + r.h - 1, 0x00123456);
        for mp4 in [false, true] {
            let c = Settings {
                mp4,
                ..Settings::defaults()
            };
            let spec = c.spec(r);
            assert_eq!(
                (spec.w, spec.h),
                if mp4 { (1282, 722) } else { (1281, 721) }
            );
            let mut video = Surface::new(spec.w as _, spec.h as _).unwrap();
            assert_ne!(video.copy_from_dc(src.dc, r), 0);
            video.pad_edges(r);
            for (i, pixel) in video.pixels().chunks_exact(4).enumerate() {
                let corner = i % spec.w as usize >= 1280 && i / spec.w as usize >= 720;
                assert_eq!(pixel[..3], if corner { [0x12, 0x34, 0x56] } else { [0; 3] });
            }
        }
        let mut still = Surface::new(r.w, r.h).unwrap();
        assert_ne!(still.copy_from_dc(src.dc, r), 0);
        let p = still.pixels();
        assert_eq!(p[..3], [0; 3]);
        assert_eq!(p[p.len() - 4..p.len() - 1], [0x12, 0x34, 0x56]);
    }
}
#[test]
fn repeated_surface_lifecycle() {
    #[link(name = "user32")]
    extern "system" {
        fn GetGuiResources(h: isize, flags: u32) -> u32;
    }
    unsafe {
        let before = GetGuiResources(-1, 0);
        for _ in 0..50 {
            let a = Surface::new(1280, 720).unwrap();
            let mut b = Surface::new(1280, 720).unwrap();
            assert_ne!(
                b.copy_from_dc(
                    a.dc,
                    Rect {
                        x: 0,
                        y: 0,
                        w: 1280,
                        h: 720
                    }
                ),
                0
            );
        }
        GdiFlush();
        let after = GetGuiResources(-1, 0);
        eprintln!("GDI {before} -> {after}");
        // Other tests can be running at the same time.
        assert!(after <= before + 32);
    }
}

#[test]
fn ten_capture_cycles_with_early_stop() {
    unsafe {
        let mut c = Settings::defaults();
        c.dirs[0] = std::env::current_dir()
            .unwrap()
            .join("target/samples/cycles");
        let mut paths = std::collections::HashSet::new();
        for i in 0..10 {
            c.mp4 = i % 2 != 0;
            let (tx, rx) = std::sync::mpsc::channel();
            let mut n = 0;
            let saved = record_from(
                &c,
                Rect {
                    x: 0,
                    y: 0,
                    w: 640,
                    h: 360,
                },
                rx,
                0,
                |s| {
                    PatBlt(
                        s.dc,
                        0,
                        0,
                        s.w,
                        s.h,
                        if n == 0 { WHITENESS } else { BLACKNESS },
                    );
                    n += 1;
                    if n == 3 {
                        tx.send(())?
                    }
                    Ok(())
                },
            )
            .unwrap();
            assert_eq!(n, 3);
            assert!(saved.path.is_file());
            assert!(paths.insert(saved.path));
        }
    }
}

// No desktop input. Compare decoded frames with reference.png shifted up
// by 5 * max(0, frame_index - 14) pixels. First 15 frames are static, then scroll.
#[test]
#[ignore = "writes full-HD comparison clips"]
fn quality_chart() {
    unsafe {
        use windows::Win32::System::Com::*;
        CoInitializeEx(None, COINIT_MULTITHREADED).unwrap();
        let dir = std::env::current_dir().unwrap().join("target/quality");
        std::fs::create_dir_all(&dir).unwrap();
        let mut chart = Surface::new(1920, 1160).unwrap();
        for (i, p) in chart.test_pixels_mut().chunks_exact_mut(4).enumerate() {
            let (x, y) = (i % 1920, i / 1920);
            let rgb = match y {
                0..=839 if x % 240 == 0 || y % 20 == 0 => [164; 3],
                0..=839 => [255; 3],
                840..=919 if x % 4 == 0 => [[255, 0, 0], [0, 255, 0], [0, 0, 255]][x / 640],
                840..=919 => [255; 3],
                920..=999 => [(x / 120 * 17) as u8; 3],
                _ => [
                    [255, 0, 0],
                    [0, 255, 0],
                    [0, 0, 255],
                    [0, 255, 255],
                    [255, 0, 255],
                    [255, 255, 0],
                ][x / 320],
            };
            p.copy_from_slice(&[rgb[2], rgb[1], rgb[0], 255]);
        }
        SetBkMode(chart.dc, TRANSPARENT as _);
        let label = wide("Запись  012345  AaBb  15 fps");
        for (i, px) in [11, 13, 16].into_iter().enumerate() {
            let font = CreateFontW(
                -px,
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
                4,
                0,
                wide("Segoe UI").as_ptr(),
            );
            assert_ne!(font, 0);
            let old = SelectObject(chart.dc, font);
            for row in (i..42).step_by(3) {
                for col in 0..8 {
                    SetTextColor(
                        chart.dc,
                        if col < 4 {
                            0
                        } else {
                            [0xff0000, 0x0000ff, 0x008800, 0x990099][col - 4]
                        },
                    );
                    assert_ne!(
                        TextOutW(
                            chart.dc,
                            col as i32 * 240 + 6,
                            row as i32 * 20 + 1,
                            label.as_ptr(),
                            label.len() as i32 - 1
                        ),
                        0
                    );
                }
            }
            SelectObject(chart.dc, old);
            DeleteObject(font);
        }
        image(
            &chart,
            std::fs::File::create(dir.join("reference.png")).unwrap(),
            false,
        )
        .unwrap();
        let frame = Surface::new(1920, 1080).unwrap();
        for q in [87, 90, 0] {
            let spec = Spec {
                w: 1920,
                h: 1080,
                fps: 15,
                compression: video::Compression::full_color(q),
                bitrate: 9_000_000,
                audio: false,
            };
            let mut avi = (q != 0).then(|| {
                avi::Avi::new(
                    std::fs::File::create(dir.join(format!("q{q}.avi"))).unwrap(),
                    spec,
                )
                .unwrap()
            });
            let mut mp4 = (q == 0)
                .then(|| mp4::Mp4::new(dir.join("text.mp4").to_str().unwrap(), spec).unwrap());
            for i in 0..30 {
                let offset = (i - 14).max(0) * 5;
                assert_ne!(
                    BitBlt(frame.dc, 0, 0, 1920, 1080, chart.dc, 0, offset, SRCCOPY),
                    0
                );
                let repeat = (1..15).contains(&i);
                if let Some(a) = &mut avi {
                    a.frame(frame.pixels(), &[], repeat).unwrap();
                }
                if let Some(m) = &mut mp4 {
                    m.frame(frame.pixels(), &[], repeat).unwrap();
                }
            }
            if let Some(a) = avi {
                a.finish().unwrap();
            }
            if let Some(m) = mp4 {
                m.finish().unwrap();
            }
        }
        CoUninitialize();
    }
}

#[test]
#[ignore = "short QHD video comparison using only the simulated UI"]
fn qhd_text() {
    unsafe {
        use windows::Win32::System::Com::*;
        CoInitializeEx(None, COINIT_MULTITHREADED).unwrap();
        let dir = std::env::current_dir().unwrap().join("target/qhd-test");
        std::fs::create_dir_all(&dir).unwrap();
        let r = Rect {
            x: 0,
            y: 0,
            w: 2560,
            h: 1440,
        };
        let mut c = Settings::defaults();
        c.fps = 15;
        c.quality = video::Quality::Excellent;
        c.en = false;
        c.mic = false;
        c.sound = false;
        let panel = Surface::new(W, H).unwrap();
        let source = Surface::new(r.w, r.h).unwrap();
        draw(&panel, &View::new(c.clone(), vec![r]));
        PatBlt(source.dc, 0, 0, r.w, r.h, BLACKNESS);
        for x in [38, 694, 1350, 2006] {
            for y in [20, 492, 964] {
                BitBlt(source.dc, x, y, W, H, panel.dc, 0, 0, SRCCOPY);
            }
        }
        image(
            &source,
            std::fs::File::create(dir.join("original.png")).unwrap(),
            false,
        )
        .unwrap();
        let now = c.spec(r);
        let old = Spec {
            w: 1920,
            h: 1080,
            compression: video::Compression::full_color(90),
            ..now
        };
        for (name, s) in [("before.avi", old), ("after.avi", now)] {
            let mut frame = Surface::new(s.w as i32, s.h as i32).unwrap();
            assert_ne!(frame.copy_from_dc(source.dc, r), 0);
            let mut avi = avi::Avi::new(std::fs::File::create(dir.join(name)).unwrap(), s).unwrap();
            for i in 0..3 {
                avi.frame(frame.pixels(), &[], i > 0).unwrap();
            }
            avi.finish().unwrap();
        }
        let mut mp = mp4::Mp4::new(dir.join("after.mp4").to_str().unwrap(), now).unwrap();
        for i in 0..3 {
            mp.frame(source.pixels(), &[], i > 0).unwrap();
        }
        mp.finish().unwrap();
        CoUninitialize();
    }
}

#[test]
fn recording_estimate_priority() {
    let mut v = View::new(
        Settings::defaults(),
        vec![Rect {
            x: 0,
            y: 0,
            w: 1920,
            h: 1080,
        }],
    );
    v.c.en = false;
    assert!(v.info().contains("выберите MP4"));
    v.update_rate(320, 0);
    assert_eq!(v.info(), "≈ 320 МБ/мин");
    v.c.fps = 60;
    assert!(!v.info().contains("320"));
    v.c.fps = 30;
    v.c.mp4 = true;
    for (sound, mic) in [(false, true), (true, true), (true, false)] {
        v.c.sound = sound;
        v.c.mic = mic;
        assert_eq!(v.info(), "≈ 52 МБ/мин");
    }
    v.active = true;
    v.mb_min = 98;
    assert_eq!(v.info(), "≈ 98 МБ/мин");
    v.delayed = true;
    assert!(v.info().contains("частоту"));
    v.status = "test".into();
    v.low_space = Some(5);
    assert!(v.info().contains("Мало места"));
}

#[test]
#[ignore = "microbenchmark for exact frame comparison"]
fn compare_frames() {
    use std::hint::black_box;
    let a = vec![42u8; 1920 * 1080 * 4];
    let mut b = a.clone();
    for pos in [None, Some(a.len() - 1), Some(7)] {
        if let Some(i) = pos {
            b[i] = 43;
        }
        for block in [a.len(), 65536, 4096] {
            let mut samples = Vec::new();
            for _ in 0..31 {
                let now = std::time::Instant::now();
                let (x, y) = (black_box(&a), black_box(&b));
                let same = if block == a.len() {
                    x == y
                } else {
                    x.chunks(block).eq(y.chunks(block))
                };
                assert_eq!(same, pos.is_none());
                samples.push(now.elapsed().as_nanos());
            }
            samples.sort_unstable();
            eprintln!("{pos:?} block={block} median={}ns", samples[15]);
        }
        if let Some(i) = pos {
            b[i] = 42;
        }
    }
}

#[test]
fn switching_sources_preserves_frequency() {
    let r = Rect {
        x: 0,
        y: 0,
        w: 1920,
        h: 1080,
    };
    let mut v = View::new(
        Settings {
            fps: 24,
            short_side: 720,
            ..Settings::defaults()
        },
        vec![
            r,
            Rect {
                x: -1366,
                w: 1366,
                h: 768,
                ..r
            },
            Rect {
                x: -1366,
                w: 3286,
                ..r
            },
        ],
    );
    v.select_source(0, None);
    assert_eq!(v.c.short_side, 720);
    for index in [1, 2, 0] {
        v.c.short_side = 480;
        v.select_source(index, None);
        assert_eq!((v.c.fps, v.c.short_side), (24, 0));
    }
    v.c.short_side = 480;
    v.select_source(
        0,
        Some(region::Selection::parse(
            "DISPLAY1|0,0,1920,1080|100,100,501,301",
        )),
    );
    assert_eq!((v.c.fps, v.c.short_side), (24, 0));
    assert_eq!(v.options(4).len(), 1);
    assert!(v.options(4)[0].contains("501 × 301"));
    v.c.mp4 = true;
    assert!(v.options(4)[0].contains("502 × 302"));
    v.select_source(0, None);
    assert!(v.c.last_region.is_some() && v.c.region.is_none());
}

#[test]
fn quality_is_independent_and_persisted() {
    use video::Quality::*;
    let r = Rect {
        x: 0,
        y: 0,
        w: 2560,
        h: 1440,
    };
    let mut v = View::new(Settings::defaults(), vec![r]);
    v.c.en = false;
    v.c.jpeg = true;
    let field = |id| v.items().find(|b| b.id == id).unwrap();
    for id in [4, 5, 21] {
        assert_eq!(field(id).x, field(3).x);
    }
    for id in [4, 20, 6] {
        assert_eq!(field(id).x + field(id).w, field(3).x + field(3).w);
    }
    assert_eq!(field(6).x, field(20).x);
    assert_eq!(field(5).w, field(21).w);
    assert_eq!(v.options(21), ["Экономное", "Сбалансированное", "Отличное"]);
    v.update_rate(913, 0);
    for (mode, q, mb) in [(Economy, 67, 40), (Balanced, 85, 90), (Excellent, 96, 240)] {
        v.c.quality = mode;
        assert_eq!(video::Quality::ALL[v.choice(21)], mode);
        assert_eq!(v.info().contains("913"), mode == Balanced);
        let mut saved = Settings::defaults();
        saved.apply(&v.c.serialize());
        let spec = saved.spec(r);
        assert_eq!(
            (spec.w, spec.h, spec.fps, spec.compression.jpeg),
            (2560, 1440, 30, q)
        );
        assert!(saved.jpeg && !saved.mp4 && saved.quality == mode);
        v.c.mp4 = true;
        assert_eq!(v.info(), format!("≈ {mb} МБ/мин"));
        assert!(v.options(21)[v.choice(21)].ends_with(&v.info()));
        assert!(v.options(5)[1].ends_with(&v.info()));
        v.c.mp4 = false;
    }
    v.c.apply("video_quality=invalid");
    assert_eq!(v.c.quality, Balanced);
    for fps in video::FPS {
        for (w, h) in [(501, 301), (1366, 768), (1920, 1080), (3840, 2160)] {
            let b = video::Quality::ALL.map(|q| q.bitrate(w, h, fps));
            assert!(b[0] < b[1] && b[1] < b[2]);
        }
    }
}

#[test]
#[ignore = "one second of simulated QHD scrolling per quality and format"]
fn compression_levels() {
    unsafe {
        use windows::Win32::System::Com::*;
        CoInitializeEx(None, COINIT_MULTITHREADED).unwrap();
        let dir = std::env::current_dir().unwrap().join("target/levels");
        std::fs::create_dir_all(&dir).unwrap();
        let r = Rect {
            x: 0,
            y: 0,
            w: 2560,
            h: 1440,
        };
        let mut c = Settings {
            en: false,
            ..Settings::defaults()
        };
        let panel = Surface::new(W, H).unwrap();
        draw(&panel, &View::new(c.clone(), vec![r]));
        let src = Surface::new(r.w, r.h + 180).unwrap();
        PatBlt(src.dc, 0, 0, src.w, src.h, BLACKNESS);
        for x in [38, 694, 1350, 2006] {
            for y in [20, 492, 964, 1436] {
                BitBlt(src.dc, x, y, W, H, panel.dc, 0, 0, SRCCOPY);
            }
        }
        let frame = Surface::new(r.w, r.h).unwrap();
        for level in video::Quality::ALL {
            c.quality = level;
            let spec = c.spec(r);
            let path = dir.join(level.key());
            let mut avi = avi::Avi::new(
                std::fs::File::create(path.with_extension("avi")).unwrap(),
                spec,
            )
            .unwrap();
            let mut mp4 =
                mp4::Mp4::new(path.with_extension("mp4").to_str().unwrap(), spec).unwrap();
            for n in 0..30 {
                assert_ne!(
                    BitBlt(frame.dc, 0, 0, r.w, r.h, src.dc, 0, 6 * n, SRCCOPY),
                    0
                );
                if n == 0 && level == video::Quality::Balanced {
                    image(
                        &frame,
                        std::fs::File::create(dir.join("source.png")).unwrap(),
                        false,
                    )
                    .unwrap();
                }
                let px = frame.pixels();
                avi.frame(px, &[], false).unwrap();
                mp4.frame(px, &[], false).unwrap();
            }
            avi.finish().unwrap();
            mp4.finish().unwrap();
        }
        CoUninitialize();
    }
}
