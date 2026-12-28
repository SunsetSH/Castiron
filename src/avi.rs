use super::Spec;
use std::{
    fs::File,
    io::{self, BufWriter, Seek, SeekFrom, Write},
};

// RIFF sizes exclude the id and size fields. idx1 offsets start at the movi tag.
fn header(s: Spec, n: u32, len: u32, size: u32) -> Vec<u8> {
    let mut b = Vec::new();
    macro_rules! tag {
        ($v:expr) => {
            b.extend_from_slice($v)
        };
    }
    macro_rules! nums {($($v:expr),*)=>{$(b.extend_from_slice(&($v as u32).to_le_bytes());)*}}
    let Spec {
        w, h, fps, audio, ..
    } = s;
    tag!(b"RIFF");
    nums!(size);
    tag!(b"AVI LIST");
    nums!(192 + if audio { 100 } else { 0 });
    tag!(b"hdrlavih");
    nums!(
        56,
        1000000 / fps,
        0,
        0,
        16,
        n,
        0,
        1 + audio as u32,
        w * h * 4,
        w,
        h,
        0,
        0,
        0,
        0
    );
    tag!(b"LIST");
    nums!(116);
    tag!(b"strlstrh");
    nums!(56);
    tag!(b"vidsMJPG");
    nums!(
        0,
        0,
        0,
        1,
        fps,
        0,
        n,
        w * h * 4,
        u32::MAX,
        0,
        0,
        w | (h << 16)
    );
    tag!(b"strf");
    nums!(40, 40, w, h, 0x180001);
    tag!(b"MJPG");
    nums!(w * h * 3, 0, 0, 0, 0);
    if audio {
        tag!(b"LIST");
        nums!(92);
        tag!(b"strlstrh");
        nums!(56);
        tag!(b"auds");
        nums!(
            0,
            0,
            0,
            0,
            4,
            192000,
            0,
            n * (48000 / fps),
            192000,
            u32::MAX,
            4,
            0,
            0
        );
        tag!(b"strf");
        nums!(16, 0x20001, 48000, 192000, 0x100004);
    }
    tag!(b"LIST");
    nums!(len);
    tag!(b"movi");
    b
}
// Large desktop JPEGs can cross a power of two by only a few bytes.
// Grow in bounded steps and propagate allocation failure to the finalizer.
struct JpegBuffer(Vec<u8>);
impl Write for JpegBuffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.0.capacity() - self.0.len() < bytes.len() {
            self.0
                .try_reserve_exact(bytes.len().max(256 * 1024))
                .map_err(io::Error::other)?;
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
pub struct Avi {
    file: BufWriter<File>,
    s: Spec,
    n: u32,
    // Only lengths vary. Tags alternate for audio, offsets follow RIFF padding.
    // Generate the 16-byte index records when closing instead of retaining them.
    lengths: Vec<u32>,
    len: u32,
    buf: Vec<u8>,
    #[cfg(test)]
    fail_at: Option<[u8; 4]>,
}
impl Avi {
    pub fn new(f: File, s: Spec) -> io::Result<Self> {
        let mut file = BufWriter::with_capacity(256 * 1024, f);
        file.write_all(&header(s, 0, 4, 0))?;
        Ok(Self {
            file,
            s,
            n: 0,
            lengths: vec![],
            len: 4,
            buf: vec![],
            #[cfg(test)]
            fail_at: None,
        })
    }
    fn chunk(&mut self, tag: &[u8], data: &[u8]) -> io::Result<()> {
        let len = data.len() as u32;
        self.file.write_all(tag)?;
        self.file.write_all(&len.to_le_bytes())?;
        #[cfg(test)]
        if self.fail_at.as_ref().is_some_and(|t| t == tag) {
            self.file.write_all(&data[..data.len() / 2])?;
            return Err(io::Error::other("simulated short media write"));
        }
        self.file.write_all(data)?;
        if len & 1 != 0 {
            self.file.write_all(&[0])?;
        }
        self.lengths.push(len);
        self.len += 8 + len + (len & 1);
        Ok(())
    }
    pub fn bytes(&self) -> u64 {
        self.len as u64 + 16 * self.lengths.len() as u64
    }
    pub fn frame(&mut self, px: &[u8], pcm: &[u8], repeat: bool) -> io::Result<()> {
        // Only commit index entries after the entire video/audio pair was written.
        let mark = (self.len, self.lengths.len());
        let result = self.write_pair(px, pcm, repeat);
        if result.is_err() {
            self.len = mark.0;
            self.lengths.truncate(mark.1);
        }
        result
    }
    fn write_pair(&mut self, px: &[u8], pcm: &[u8], repeat: bool) -> io::Result<()> {
        self.lengths
            .try_reserve(1 + usize::from(self.s.audio))
            .map_err(io::Error::other)?;
        let mut jpg = JpegBuffer(std::mem::take(&mut self.buf));
        if !repeat || jpg.0.is_empty() {
            let _timer = crate::metrics::timer(crate::metrics::CONVERT);
            jpg.0.clear();
            let mut encoder = jpeg_encoder::Encoder::new(&mut jpg, self.s.compression.jpeg);
            // Preserve fine coloured text except in the smallest output mode.
            use jpeg_encoder::SamplingFactor;
            encoder.set_sampling_factor(if self.s.compression.subsample {
                SamplingFactor::F_2_2
            } else {
                SamplingFactor::F_1_1
            });
            encoder
                .encode(
                    px,
                    self.s.w as _,
                    self.s.h as _,
                    jpeg_encoder::ColorType::Bgra,
                )
                .map_err(io::Error::other)?;
        }
        let _timer = crate::metrics::timer(crate::metrics::WRITE);
        self.chunk(b"00dc", &jpg.0)?;
        self.buf = jpg.0;
        if self.s.audio {
            self.chunk(b"01wb", pcm)?;
        }
        self.n += 1;
        Ok(())
    }
    pub fn full(&self) -> bool {
        self.len > 1_800_000_000 || self.n >= self.s.fps * 3600
    }
    pub fn finish(mut self) -> io::Result<()> {
        drop(self.buf);
        let end_of_pairs = header(self.s, 0, 4, 0).len() as u64 + self.len as u64 - 4;
        self.file.seek(SeekFrom::Start(end_of_pairs))?;
        self.file.write_all(b"idx1")?;
        #[cfg(test)]
        if self.fail_at == Some(*b"idx1") {
            return Err(io::Error::other("simulated index error"));
        }
        self.file
            .write_all(&(16 * self.lengths.len() as u32).to_le_bytes())?;
        let mut offset = 4u32; // offsets are relative to the movi FourCC
        let mut entry = [0u8; 16];
        entry[4..8].copy_from_slice(&16u32.to_le_bytes());
        for (i, len) in self.lengths.iter().copied().enumerate() {
            let tag = if self.s.audio && i % 2 == 1 {
                b"01wb"
            } else {
                b"00dc"
            };
            entry[..4].copy_from_slice(tag);
            entry[8..12].copy_from_slice(&offset.to_le_bytes());
            entry[12..].copy_from_slice(&len.to_le_bytes());
            self.file.write_all(&entry)?;
            offset += 8 + len + (len & 1);
        }
        debug_assert_eq!(offset, self.len);
        let end = self.file.stream_position()?;
        self.file.seek(SeekFrom::Start(0))?;
        self.file
            .write_all(&header(self.s, self.n, self.len, end as u32 - 8))?;
        self.file.flush()?;
        self.file.get_ref().set_len(end)?;
        self.file.get_ref().sync_data()
    }
}

#[test]
fn partial_pairs_are_excluded_from_avi_index() {
    let spec = Spec {
        w: 80,
        h: 60,
        fps: 15,
        compression: crate::video::Compression::full_color(81),
        bitrate: 0,
        audio: true,
    };
    for fail in [*b"00dc", *b"01wb", *b"idx1"] {
        let (file, path) =
            crate::create(std::path::Path::new("target/samples/pairs"), "partial.avi").unwrap();
        let mut a = Avi::new(file, spec).unwrap();
        let data = vec![0; 80 * 60 * 4];
        let pcm = vec![0; 3200 * 4];
        a.frame(&data, &pcm, false).unwrap();
        a.fail_at = Some(fail);
        if fail == *b"idx1" {
            assert!(a.finish().is_err());
            continue;
        }
        assert!(a.frame(&data, &pcm, true).is_err());
        a.finish().unwrap();
        let content = std::fs::read(&path).unwrap();
        let value = |i: usize| u32::from_le_bytes(content[i..i + 4].try_into().unwrap());
        assert_eq!(value(4) as usize + 8, content.len());
        assert_eq!(value(48), 1);
        assert_eq!(&content[content.len() - 40..content.len() - 36], b"idx1");
        assert_eq!(value(content.len() - 36), 32);
        let movi = content.windows(4).position(|s| s == b"movi").unwrap();
        for (i, tag) in [b"00dc", b"01wb"].iter().enumerate() {
            let entry = content.len() - 32 + i * 16;
            let media = movi + value(entry + 8) as usize;
            assert_eq!(&content[entry..entry + 4], *tag);
            assert_eq!(&content[media..media + 4], *tag);
            assert_eq!(value(entry + 12), value(media + 4));
        }
    }
}
