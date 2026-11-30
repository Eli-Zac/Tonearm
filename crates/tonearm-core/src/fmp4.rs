//! Reads a music video's picture as YouTube serves it: H.264 in fragmented
//! MP4 (as for DASH). The start of the file holds the track's setup (`moov`)
//! and an index of the fragments (`sidx`), each a few seconds of video
//! (`moof` then `mdat`), so a player fetches the start once and then one
//! fragment at a time, and seeks by fetching the fragment it lands in.
//!
//! Windows' own MP4 reader does not read these, so the desktop takes the
//! frames from here to its H.264 decoder. Only what that needs is read.

/// The setup and the index of fragments.
#[derive(Clone, Debug, Default)]
pub struct Init {
    /// The track's clock, in ticks a second.
    pub timescale: u32,
    pub width: u16,
    pub height: u16,
    /// How many bytes give each NAL unit's length in a sample: 1, 2 or 4.
    pub nal_length: usize,
    /// The H.264 parameter sets, each without a start code.
    pub sps: Vec<Vec<u8>>,
    pub pps: Vec<Vec<u8>>,
    pub fragments: Vec<Fragment>,
}

/// Where one fragment is in the file and the time it covers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fragment {
    pub offset: u64,
    pub size: u32,
    pub start_ms: u64,
    pub end_ms: u64,
}

/// One frame to decode.
#[derive(Clone, Debug, PartialEq)]
pub struct Sample {
    /// When it shows, in milliseconds into the video.
    pub time_ms: u64,
    pub duration_ms: u64,
    /// A keyframe, which decodes on its own.
    pub key: bool,
    /// Its NAL units in Annex B form (each after a 00 00 00 01 start code),
    /// with the parameter sets in front of a keyframe.
    pub data: Vec<u8>,
}

/// Why the start of the file could not be read yet.
#[derive(Debug, PartialEq)]
pub enum InitError {
    /// It runs past the bytes given: read at least this many and try again.
    NeedMore(usize),
    Bad(String),
}

impl Init {
    /// The fragment holding the moment `ms` into the video: the last one
    /// starting at or before it.
    pub fn fragment_at(&self, ms: u64) -> usize {
        self.fragments.iter().rposition(|f| f.start_ms <= ms).unwrap_or(0)
    }

    /// The parameter sets as Annex B, to go in front of a keyframe.
    fn parameter_sets(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for set in self.sps.iter().chain(&self.pps) {
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(set);
        }
        out
    }
}

// ------------------------------------------------------------------ boxes

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

/// One box: its type, its contents, and where it ends in the bytes read.
struct Bx<'a> {
    kind: [u8; 4],
    body: &'a [u8],
    end: usize,
}

/// The box at `at`. Err with the bytes needed when it runs past the end.
fn box_at(b: &[u8], at: usize) -> Result<Bx<'_>, usize> {
    let size = u32_at(b, at).ok_or(at + 8)? as u64;
    let kind: [u8; 4] = b.get(at + 4..at + 8).ok_or(at + 8)?.try_into().unwrap();
    let (header, size) = match size {
        1 => (16, u64_at(b, at + 8).ok_or(at + 16)?),
        0 => (8, (b.len() - at) as u64),
        n => (8, n),
    };
    let end = at + size as usize;
    if size < header || end > b.len() {
        return Err(end.max(at + header as usize));
    }
    Ok(Bx { kind, body: &b[at + header as usize..end], end })
}

/// The boxes one after another inside `b`, as far as they are whole.
fn children(b: &[u8]) -> Vec<Bx<'_>> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Ok(bx) = box_at(b, at) {
        at = bx.end;
        out.push(bx);
    }
    out
}

fn child<'a>(b: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    children(b).into_iter().find(|c| &c.kind == kind).map(|c| c.body)
}

// ------------------------------------------------------------------- init

/// Reads the setup and the fragment index from the start of the file.
pub fn parse_init(b: &[u8]) -> Result<Init, InitError> {
    let bad = |what: &str| InitError::Bad(what.to_string());
    let mut init: Option<Init> = None;
    let mut at = 0;
    loop {
        let bx = box_at(b, at).map_err(InitError::NeedMore)?;
        match &bx.kind {
            b"moov" => init = Some(read_moov(bx.body).ok_or_else(|| bad("no H.264 video track"))?),
            b"sidx" => {
                let mut init = init.ok_or_else(|| bad("index before setup"))?;
                init.fragments = read_sidx(bx.body, bx.end as u64).ok_or_else(|| bad("bad fragment index"))?;
                if init.fragments.is_empty() {
                    return Err(bad("no fragments"));
                }
                return Ok(init);
            }
            b"moof" => return Err(bad("no fragment index")),
            _ => {}
        }
        at = bx.end;
    }
}

fn read_moov(moov: &[u8]) -> Option<Init> {
    for trak in children(moov).into_iter().filter(|c| &c.kind == b"trak") {
        let mdia = child(trak.body, b"mdia")?;
        let hdlr = child(mdia, b"hdlr")?;
        if hdlr.get(8..12) != Some(b"vide") {
            continue;
        }
        let mdhd = child(mdia, b"mdhd")?;
        let timescale = if mdhd.first() == Some(&1) { u32_at(mdhd, 20)? } else { u32_at(mdhd, 12)? };
        let stsd = child(child(child(mdia, b"minf")?, b"stbl")?, b"stsd")?;
        // Past its version, flags and count, the entries are boxes.
        let entry = children(stsd.get(8..)?).into_iter().find(|e| &e.kind == b"avc1" || &e.kind == b"avc3")?;
        let (width, height) = (u16_at(entry.body, 24)?, u16_at(entry.body, 26)?);
        let avcc = child(entry.body.get(78..)?, b"avcC")?;
        let mut init = Init {
            timescale,
            width,
            height,
            nal_length: (*avcc.get(4)? as usize & 3) + 1,
            ..Init::default()
        };
        let mut at = 6;
        for _ in 0..(*avcc.get(5)? & 0x1f) {
            let len = u16_at(avcc, at)? as usize;
            init.sps.push(avcc.get(at + 2..at + 2 + len)?.to_vec());
            at += 2 + len;
        }
        for _ in 0..*avcc.get(at)? {
            at += 1;
            let len = u16_at(avcc, at)? as usize;
            init.pps.push(avcc.get(at + 2..at + 2 + len)?.to_vec());
            at += 1 + len;
        }
        return (init.timescale > 0).then_some(init);
    }
    None
}

/// The fragments a `sidx` lists. `end` is where the box ends in the file,
/// which its offsets count from.
fn read_sidx(s: &[u8], end: u64) -> Option<Vec<Fragment>> {
    let version = *s.first()?;
    let timescale = u32_at(s, 8)? as u64;
    let (mut time, first, mut at) = if version == 0 {
        (u32_at(s, 12)? as u64, u32_at(s, 16)? as u64, 20)
    } else {
        (u64_at(s, 12)?, u64_at(s, 20)?, 28)
    };
    if timescale == 0 {
        return None;
    }
    let count = u16_at(s, at + 2)? as usize;
    at += 4;
    let mut offset = end + first;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        let size = u32_at(s, at)? & 0x7fff_ffff;
        let duration = u32_at(s, at + 4)? as u64;
        let ms = |t: u64| t * 1000 / timescale;
        out.push(Fragment { offset, size, start_ms: ms(time), end_ms: ms(time + duration) });
        offset += size as u64;
        time += duration;
        at += 12;
    }
    Some(out)
}

// -------------------------------------------------------------- fragments

/// The frames of one fragment, from its bytes (`moof` then `mdat`), which
/// start at `offset` in the file.
pub fn parse_fragment(b: &[u8], offset: u64, init: &Init) -> Result<Vec<Sample>, String> {
    let moof_at = 0usize;
    let moof = box_at(b, moof_at).map_err(|_| "fragment cut short".to_string())?;
    if &moof.kind != b"moof" {
        return Err("no moof where a fragment starts".into());
    }
    let mut out = Vec::new();
    let sets = init.parameter_sets();
    let ms = |t: i64| (t.max(0) as u64) * 1000 / init.timescale as u64;
    for traf in children(moof.body).into_iter().filter(|c| &c.kind == b"traf") {
        let tfhd = child(traf.body, b"tfhd").ok_or("no tfhd")?;
        let flags = u32_at(tfhd, 0).ok_or("bad tfhd")? & 0xff_ffff;
        let mut at = 8;
        let mut base = moof_at as i64;
        if flags & 0x01 != 0 {
            base = u64_at(tfhd, at).ok_or("bad tfhd")? as i64 - offset as i64;
            at += 8;
        }
        if flags & 0x02 != 0 {
            at += 4;
        }
        let mut default_duration = 0;
        let mut default_size = 0;
        let mut default_flags = 0;
        if flags & 0x08 != 0 {
            default_duration = u32_at(tfhd, at).ok_or("bad tfhd")?;
            at += 4;
        }
        if flags & 0x10 != 0 {
            default_size = u32_at(tfhd, at).ok_or("bad tfhd")?;
            at += 4;
        }
        if flags & 0x20 != 0 {
            default_flags = u32_at(tfhd, at).ok_or("bad tfhd")?;
        }
        let mut time = child(traf.body, b"tfdt")
            .and_then(|t| if t.first() == Some(&1) { u64_at(t, 4) } else { u32_at(t, 4).map(u64::from) })
            .unwrap_or(0) as i64;
        for trun in children(traf.body).into_iter().filter(|c| &c.kind == b"trun") {
            let t = trun.body;
            let version = t[0];
            let flags = u32_at(t, 0).ok_or("bad trun")? & 0xff_ffff;
            let count = u32_at(t, 4).ok_or("bad trun")?;
            let mut at = 8;
            let mut data = base;
            if flags & 0x01 != 0 {
                data += u32_at(t, at).ok_or("bad trun")? as i32 as i64;
                at += 4;
            }
            let mut first_flags = None;
            if flags & 0x04 != 0 {
                first_flags = Some(u32_at(t, at).ok_or("bad trun")?);
                at += 4;
            }
            for i in 0..count {
                let mut field = |on: u32| -> Result<Option<u32>, String> {
                    if flags & on == 0 {
                        return Ok(None);
                    }
                    let v = u32_at(t, at).ok_or("bad trun")?;
                    at += 4;
                    Ok(Some(v))
                };
                let duration = field(0x100)?.unwrap_or(default_duration);
                let size = field(0x200)?.unwrap_or(default_size) as usize;
                let sample_flags = field(0x400)?.or(if i == 0 { first_flags } else { None }).unwrap_or(default_flags);
                let offset = match field(0x800)? {
                    Some(v) if version == 1 => v as i32 as i64,
                    Some(v) => v as i64,
                    None => 0,
                };
                let start = usize::try_from(data).map_err(|_| "sample before the fragment")?;
                let raw = b.get(start..start + size).ok_or("sample past the fragment")?;
                let key = sample_flags & 0x0001_0000 == 0;
                let mut annex = if key { sets.clone() } else { Vec::new() };
                annex.reserve(raw.len() + 16);
                let mut n = 0;
                while n + init.nal_length <= raw.len() {
                    let len = raw[n..n + init.nal_length].iter().fold(0usize, |a, &x| a << 8 | x as usize);
                    n += init.nal_length;
                    let nal = raw.get(n..n + len).ok_or("NAL unit past its sample")?;
                    annex.extend_from_slice(&[0, 0, 0, 1]);
                    annex.extend_from_slice(nal);
                    n += len;
                }
                out.push(Sample {
                    time_ms: ms(time + offset),
                    duration_ms: ms(duration as i64),
                    key,
                    data: annex,
                });
                time += duration as i64;
                data += size as i64;
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bx(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = ((body.len() + 8) as u32).to_be_bytes().to_vec();
        out.extend_from_slice(kind);
        out.extend_from_slice(body);
        out
    }

    fn full(version: u8, flags: u32, rest: &[u8]) -> Vec<u8> {
        let mut out = vec![version];
        out.extend_from_slice(&flags.to_be_bytes()[1..]);
        out.extend_from_slice(rest);
        out
    }

    fn be32(n: u32) -> [u8; 4] {
        n.to_be_bytes()
    }

    /// A small file's start: one video track (timescale 90000, 640x360,
    /// 4-byte NAL lengths, one SPS and one PPS) and two fragments.
    fn start() -> Vec<u8> {
        let mut avc1 = vec![0u8; 78];
        avc1[24..26].copy_from_slice(&640u16.to_be_bytes());
        avc1[26..28].copy_from_slice(&360u16.to_be_bytes());
        avc1.extend(bx(b"avcC", &[1, 0x64, 0, 0x1f, 0xff, 0xe1, 0, 2, 0x67, 0xaa, 1, 0, 1, 0x68]));
        let stsd = bx(b"stsd", &full(0, 0, &[&be32(1)[..], &bx(b"avc1", &avc1)].concat()));
        let stbl = bx(b"stbl", &stsd);
        let minf = bx(b"minf", &stbl);
        let mdhd = bx(b"mdhd", &full(0, 0, &[&be32(0)[..], &be32(0), &be32(90000), &be32(0), &[0, 0, 0, 0]].concat()));
        let hdlr = bx(b"hdlr", &full(0, 0, &[&be32(0)[..], b"vide", &[0; 12]].concat()));
        let mdia = bx(b"mdia", &[mdhd, hdlr, minf].concat());
        let moov = bx(b"moov", &bx(b"trak", &mdia));
        let refs = [(1000u32, 180000u32), (2000, 90000)]
            .iter()
            .flat_map(|(size, dur)| [be32(*size), be32(*dur), be32(0x9000_0000)].concat())
            .collect::<Vec<u8>>();
        let sidx = bx(
            b"sidx",
            &full(0, 0, &[&be32(1)[..], &be32(90000), &be32(0), &be32(0), &[0, 0, 0, 2], &refs].concat()),
        );
        [bx(b"ftyp", b"dash"), moov, sidx].concat()
    }

    #[test]
    fn the_start_gives_the_setup_and_the_fragments() {
        let bytes = start();
        let init = parse_init(&bytes).unwrap();
        assert_eq!((init.timescale, init.width, init.height, init.nal_length), (90000, 640, 360, 4));
        assert_eq!(init.sps, vec![vec![0x67, 0xaa]]);
        assert_eq!(init.pps, vec![vec![0x68]]);
        let at = bytes.len() as u64;
        assert_eq!(
            init.fragments,
            vec![
                Fragment { offset: at, size: 1000, start_ms: 0, end_ms: 2000 },
                Fragment { offset: at + 1000, size: 2000, start_ms: 2000, end_ms: 3000 },
            ]
        );
        assert_eq!(init.fragment_at(2500), 1);
        assert_eq!(init.fragment_at(0), 0);
        // Cut short, it asks for more.
        assert!(matches!(parse_init(&bytes[..bytes.len() - 5]), Err(InitError::NeedMore(n)) if n > bytes.len() - 5));
    }

    #[test]
    fn a_fragment_gives_its_frames_in_annex_b() {
        let init = parse_init(&start()).unwrap();
        // Two samples of 3000 ticks: a keyframe of one NAL, then another.
        let tfhd = bx(b"tfhd", &full(0, 0x02_0000, &be32(1)));
        let tfdt = bx(b"tfdt", &full(1, 0, &90000u64.to_be_bytes()));
        let samples = [(3000u32, 7u32, 0x0200_0000u32), (3000, 6, 0x0101_0000)];
        let mut trun_body = vec![];
        trun_body.extend(be32(2));
        let data_offset_at = trun_body.len();
        trun_body.extend(be32(0));
        for (dur, size, flags) in samples {
            trun_body.extend([be32(dur), be32(size), be32(flags)].concat());
        }
        let trun_len = 8 + 4 + trun_body.len();
        let traf_len = 8 + tfhd.len() + tfdt.len() + trun_len;
        let moof_len = 8 + traf_len;
        // Data starts after the moof and the mdat's own header.
        trun_body[data_offset_at..data_offset_at + 4].copy_from_slice(&be32(moof_len as u32 + 8));
        let trun = bx(b"trun", &full(0, 0x01 | 0x100 | 0x200 | 0x400, &trun_body));
        let moof = bx(b"moof", &bx(b"traf", &[tfhd, tfdt, trun].concat()));
        let mdat = bx(b"mdat", &[&be32(3)[..], &[0x65, 1, 2], &be32(2), &[0x41, 9]].concat());
        let frames = parse_fragment(&[moof, mdat].concat(), 0, &init).unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!((frames[0].time_ms, frames[0].duration_ms, frames[0].key), (1000, 33, true));
        assert_eq!(frames[0].data, [0, 0, 0, 1, 0x67, 0xaa, 0, 0, 0, 1, 0x68, 0, 0, 0, 1, 0x65, 1, 2]);
        assert_eq!((frames[1].time_ms, frames[1].key), (1033, false));
        assert_eq!(frames[1].data, [0, 0, 0, 1, 0x41, 9]);
    }
}
