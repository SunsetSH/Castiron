pub const FPS: [u32; 5] = [15, 20, 24, 30, 60];
pub const LIMITS: [u32; 8] = [2160, 1440, 1080, 900, 768, 720, 480, 360];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Quality {
    Economy,
    #[default]
    Balanced,
    Excellent,
}
impl Quality {
    pub const ALL: [Self; 3] = [Self::Economy, Self::Balanced, Self::Excellent];
    pub fn key(self) -> &'static str {
        match self {
            Self::Economy => "economy",
            Self::Balanced => "balanced",
            Self::Excellent => "excellent",
        }
    }
    pub fn compression(self) -> Compression {
        match self {
            Self::Economy => Compression {
                jpeg: 67,
                subsample: true,
                min_qp: Some(38),
            },
            Self::Balanced => Compression::full_color(85),
            Self::Excellent => Compression::full_color(96),
        }
    }
    pub fn bitrate(self, w: u32, h: u32, fps: u32) -> u32 {
        let full = bitrate(w, h, fps);
        match self {
            Self::Economy => (full / 6).max(250_000),
            Self::Balanced => (full * 3 / 8).max(500_000),
            Self::Excellent => full,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Compression {
    pub jpeg: u8,
    pub subsample: bool,
    pub min_qp: Option<u32>,
}
impl Compression {
    pub fn full_color(jpeg: u8) -> Self {
        Self {
            jpeg,
            subsample: false,
            min_qp: None,
        }
    }
}

pub fn sizes(w: u32, h: u32) -> impl Iterator<Item = u32> {
    std::iter::once(0).chain(LIMITS.into_iter().filter(move |&v| v < w.min(h)))
}

// Only downsample. A native odd edge is padded separately for NV12.
pub fn dimensions(w: u32, h: u32, limit: u32) -> (u32, u32) {
    let short = w.min(h);
    if limit == 0 || limit >= short {
        return (w, h);
    }
    let scale = |x: u32| {
        let rounded = (u64::from(x) * u64::from(limit) + u64::from(short)) / (2 * u64::from(short));
        ((rounded * 2) as u32).min(x & !1)
    };
    (scale(w), scale(h))
}

fn bitrate(w: u32, h: u32, fps: u32) -> u32 {
    // Piecewise linear in area and frame rate. Values in Mbps at 15/30/60 fps.
    const POINTS: [(u64, [u32; 3]); 5] = [
        (0, [0, 0, 0]),
        (1280 * 720, [4, 7, 12]),
        (1920 * 1080, [12, 18, 30]),
        (2560 * 1440, [20, 32, 50]),
        (3840 * 2160, [40, 60, 90]),
    ];
    let area = (u64::from(w) * u64::from(h)).min(3840 * 2160);
    let i = POINTS.iter().position(|p| area <= p.0).unwrap().max(1);
    let (a, low) = POINTS[i - 1];
    let (b, high) = POINTS[i];
    let blend = |[x, y, z]: [u32; 3]| {
        let (lo, hi, start) = if fps <= 30 { (x, y, 15) } else { (y, z, 30) };
        f64::from(lo) + f64::from(hi - lo) * f64::from(fps - start) / f64::from(start)
    };
    let mbps = blend(low) + (blend(high) - blend(low)) * (area - a) as f64 / (b - a) as f64;
    (mbps.max(1.) * 1_000_000.).round() as u32
}

pub fn target_bytes(bitrate: u32, audio: bool) -> u64 {
    u64::from(bitrate) / 8 + if audio { 16_000 } else { 0 }
}

pub fn mb_min(bytes_sec: u64) -> u64 {
    ((bytes_sec.saturating_mul(60).saturating_add(500_000)) / 1_000_000).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn source_sizes() {
        let list = |w, h| sizes(w, h).map(|v| dimensions(w, h, v)).collect::<Vec<_>>();
        assert_eq!(
            list(1366, 768),
            [(1366, 768), (1280, 720), (854, 480), (640, 360)]
        );
        assert_eq!(list(501, 301), [(501, 301)]);
        assert_eq!(list(600, 800), [(600, 800), (480, 640), (360, 480)]);
        assert_eq!(list(3840, 2160)[1], (2560, 1440));
        assert_eq!(list(2560, 1440)[1], (1920, 1080));
        assert_eq!(list(961, 541)[1], (852, 480));
    }
    #[test]
    fn auto_rate() {
        for (w, h, rates) in [
            (1280, 720, [4, 7, 12]),
            (1920, 1080, [12, 18, 30]),
            (2560, 1440, [20, 32, 50]),
            (3840, 2160, [40, 60, 90]),
        ] {
            for (fps, rate) in [15, 30, 60].into_iter().zip(rates) {
                assert_eq!(bitrate(h, w, fps), rate * 1_000_000);
            }
        }
        assert_eq!(bitrate(1920, 1080, 20), 14_000_000);
        assert_eq!(bitrate(1920, 1080, 24), 15_600_000);
        assert_eq!(mb_min(target_bytes(18_000_000, false)), 135);
        assert_eq!(mb_min(target_bytes(18_000_000, true)), 136);
        for f in FPS {
            assert_eq!(48000 % f, 0);
        }
    }
}
