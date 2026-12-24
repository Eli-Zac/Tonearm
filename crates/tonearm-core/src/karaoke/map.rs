//! A song's whole mask as a small file, so its voice is only ever found once.
//!
//! Each piece is a grey picture, a row for every second frame and a column
//! for each bin, as a JPEG: about 1 MB for a song of four minutes, a tenth
//! of the mask. The rows left out are drawn in between their neighbours.

use super::{BINS, HOP, PIECE};
use image::codecs::jpeg::{JpegDecoder, JpegEncoder};
use image::{ColorType, ExtendedColorType, ImageDecoder};

const MARK: &[u8; 3] = b"TVM";
/// The versions of a map, the digit after its mark: the quick model's, and
/// the better one's (`best`). Laid out alike.
pub(super) const QUICK: u8 = 1;
pub(super) const BEST: u8 = 2;
const ROWS: usize = PIECE / 2;
/// Barely below the full mask to the ear: its error is 28 dB under the music.
const QUALITY: u8 = 30;

pub(super) fn pack(piece: &[u8]) -> Result<Vec<u8>, String> {
    let rows: Vec<u8> = piece.chunks(2 * BINS).flat_map(|pair| (0..BINS).map(|bin| pair[bin].midpoint(pair[BINS + bin]))).collect();
    let mut out = Vec::new();
    JpegEncoder::new_with_quality(&mut out, QUALITY)
        .encode(&rows, BINS as u32, ROWS as u32, ExtendedColorType::L8)
        .map_err(|e| e.to_string())?;
    Ok(out)
}

pub(super) fn unpack(packed: &[u8]) -> Result<Box<[u8]>, String> {
    let picture = JpegDecoder::new(std::io::Cursor::new(packed)).map_err(|e| e.to_string())?;
    // Before any of it is unpacked: a shared map can come from anyone.
    if picture.dimensions() != (BINS as u32, ROWS as u32) || picture.color_type() != ColorType::L8 {
        return Err("not a piece of a voice map".into());
    }
    let mut rows = vec![0; BINS * ROWS];
    picture.read_image(&mut rows).map_err(|e| e.to_string())?;
    let rows = &rows;
    // Row r is the middle of frames 2r and 2r + 1, a quarter from each.
    let near = |frame: usize| {
        let row = frame / 2;
        let other = if frame % 2 == 0 { row.saturating_sub(1) } else { (row + 1).min(ROWS - 1) };
        (row * BINS, other * BINS)
    };
    Ok((0..PIECE)
        .flat_map(|frame| {
            let (row, other) = near(frame);
            (0..BINS).map(move |bin| ((rows[row + bin] as u32 * 3 + rows[other + bin] as u32 + 2) / 4) as u8)
        })
        .collect())
}

/// Every piece of a song, packed.
pub(super) struct Map {
    pub version: u8,
    /// The rate of the samples its frames are counted in: another file of
    /// the song can have another.
    pub rate: u32,
    pub pieces: Vec<Vec<u8>>,
}

impl Map {
    pub fn write(&self) -> Vec<u8> {
        let mut out = MARK.to_vec();
        out.push(b'0' + self.version);
        out.extend(self.rate.to_le_bytes());
        out.extend((self.pieces.len() as u32).to_le_bytes());
        for piece in &self.pieces {
            out.extend((piece.len() as u32).to_le_bytes());
            out.extend(piece);
        }
        out
    }

    /// None for anything but a whole map.
    pub fn read(bytes: &[u8]) -> Option<Map> {
        let (digit, mut left) = bytes.strip_prefix(MARK)?.split_first()?;
        let version = digit.checked_sub(b'0').filter(|v| (QUICK..=BEST).contains(v))?;
        let number = |left: &mut &[u8]| {
            let (first, rest) = left.split_first_chunk::<4>()?;
            *left = rest;
            Some(u32::from_le_bytes(*first))
        };
        let rate = number(&mut left).filter(|rate| (8_000..=192_000).contains(rate))?;
        let count = number(&mut left)?;
        let mut pieces = Vec::new();
        for _ in 0..count {
            let size = number(&mut left)? as usize;
            let (piece, rest) = left.split_at_checked(size)?;
            pieces.push(piece.to_vec());
            left = rest;
        }
        left.is_empty().then_some(Map { version, rate, pieces })
    }

    /// The piece that has `seconds` into the song.
    pub fn piece_at(&self, seconds: f64) -> usize {
        (seconds * self.rate as f64) as usize / HOP / PIECE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_piece_comes_back_much_as_it_was() {
        // A voice that swells and fades, over a band of the bins.
        let piece: Vec<u8> = (0..PIECE * BINS)
            .map(|i| {
                let (frame, bin) = (i / BINS, i % BINS);
                let swell = (frame as f32 / 20.0).sin().abs();
                if (100..400).contains(&bin) { (swell * 255.0) as u8 } else { 0 }
            })
            .collect();
        let packed = pack(&piece).unwrap();
        assert!(packed.len() < piece.len() / 8, "{} bytes", packed.len());
        let back = unpack(&packed).unwrap();
        assert_eq!(back.len(), piece.len());
        let off = piece.iter().zip(&back).map(|(a, b)| a.abs_diff(*b) as f64).sum::<f64>() / piece.len() as f64;
        assert!(off < 4.0, "{off} of 255 off");
    }

    #[test]
    fn a_picture_of_another_size_or_colour_is_refused() {
        let jpeg = |w: u32, h: u32, colour: ExtendedColorType, bytes: usize| {
            let mut out = Vec::new();
            JpegEncoder::new(&mut out).encode(&vec![9; (w * h) as usize * bytes], w, h, colour).unwrap();
            out
        };
        let (w, h) = (BINS as u32, ROWS as u32);
        assert!(unpack(&jpeg(w, h, ExtendedColorType::L8, 1)).is_ok());
        assert!(unpack(&jpeg(w, h * 2, ExtendedColorType::L8, 1)).is_err());
        assert!(unpack(&jpeg(w, h, ExtendedColorType::Rgb8, 3)).is_err());
        assert!(unpack(b"nothing").is_err());
    }

    #[test]
    fn a_map_reads_back_only_when_it_is_whole() {
        let map = Map { version: BEST, rate: 48_000, pieces: vec![vec![1, 2, 3], vec![], vec![4]] };
        let bytes = map.write();
        let back = Map::read(&bytes).unwrap();
        assert_eq!((back.version, back.rate, back.pieces), (map.version, map.rate, map.pieces));
        assert!(Map::read(&bytes[..bytes.len() - 1]).is_none());
        assert!(Map::read(&[bytes.as_slice(), &[0]].concat()).is_none());
        assert!(Map::read(b"something else").is_none());
    }
}
