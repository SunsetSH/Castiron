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
pub struct Avi {
    file: BufWriter<File>,
    s: Spec,
    n: u32,
    index: Vec<u8>,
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
            index: vec![],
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
        self.index.extend_from_slice(tag);
        for x in [16, self.len, len] {
            self.index.extend_from_slice(&x.to_le_bytes())
        }
        self.len += 8 + len + (len & 1);
        Ok(())
    }
    pub fn bytes(&self) -> u64 {
        self.len as u64 + self.index.len() as u64
    }
    pub fn frame(&mut self, px: &[u8], pcm: &[u8], repeat: bool) -> io::Result<()> {
        // Only commit index entries after the entire video/audio pair was written.
        let mark = (self.len, self.index.len());
        let result = self.write_pair(px, pcm, repeat);
        if result.is_err() {
            self.len = mark.0;
            self.index.truncate(mark.1);
        }
        result
    }
    fn write_pair(&mut self, px: &[u8], pcm: &[u8], repeat: bool) -> io::Result<()> {
        let mut jpg = std::mem::take(&mut self.buf);
        if !repeat || jpg.is_empty() {
            let _timer = crate::metrics::timer(crate::metrics::CONVERT);
            jpg.clear();
            jpeg_encoder::Encoder::new(&mut jpg, self.s.q)
                .encode(
                    px,
                    self.s.w as _,
                    self.s.h as _,
                    jpeg_encoder::ColorType::Bgra,
                )
                .map_err(io::Error::other)?;
        }
        let _timer = crate::metrics::timer(crate::metrics::WRITE);
        self.chunk(b"00dc", &jpg)?;
        self.buf = jpg;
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
        let end_of_pairs = header(self.s, 0, 4, 0).len() as u64 + self.len as u64 - 4;
        self.file.seek(SeekFrom::Start(end_of_pairs))?;
        self.file.write_all(b"idx1")?;
        #[cfg(test)]
        if self.fail_at == Some(*b"idx1") {
            return Err(io::Error::other("simulated index error"));
        }
        self.file
            .write_all(&(self.index.len() as u32).to_le_bytes())?;
        self.file.write_all(&self.index)?;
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
        q: 81,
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
    }
}
