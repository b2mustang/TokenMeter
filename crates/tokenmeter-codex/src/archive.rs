//! Reads a compressed session file as the text that it stands for. Codex
//! compresses a session after some days, and restores the same bytes when the
//! session continues. The text is never written to a file here.
use std::io::{self, BufRead, BufReader, ErrorKind, Read, Seek};

use ruzstd::decoding::{FrameDecoder, StreamingDecoder};
use tokenmeter_core::log_import::LogInput;

/// Far above any real session. A small file can stand for endless text.
const MAX_TEXT_BYTES: u64 = 4 << 30;
/// Skippable frames carry no text. The last four bits of the number are free.
const SKIPPABLE: u32 = 0x184D_2A50;

type Decoder<R> = StreamingDecoder<BufReader<R>, FrameDecoder>;

/// The decoder reads one frame, and a file can consist of several.
enum Frames<R: Read> {
    Between(BufReader<R>),
    Inside(Box<Decoder<R>>),
    /// After an error or the end.
    Done,
}

impl<R: Read + Seek> Frames<R> {
    /// Start the next frame, or finish at the end of the file.
    fn open(mut file: BufReader<R>) -> io::Result<Self> {
        while !file.fill_buf()?.is_empty() {
            let mut number = [0; 4];
            file.read_exact(&mut number)?;
            if u32::from_le_bytes(number) & !0xF != SKIPPABLE {
                file.seek_relative(-4)?;
                let decoder = StreamingDecoder::new(file).map_err(io::Error::other)?;
                return Ok(Self::Inside(Box::new(decoder)));
            }
            file.read_exact(&mut number)?;
            file.seek_relative(i64::from(u32::from_le_bytes(number)))?;
        }
        Ok(Self::Done)
    }
}

impl<R: Read + Seek> Read for Frames<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        loop {
            *self = match std::mem::replace(self, Self::Done) {
                Self::Done => return Ok(0),
                Self::Between(file) => Self::open(file)?,
                Self::Inside(mut decoder) => match decoder.read(buffer)? {
                    0 => Self::Between(decoder.into_inner()),
                    read => {
                        *self = Self::Inside(decoder);
                        return Ok(read);
                    }
                },
            };
        }
    }
}

/// Moves forward only. Keep it from one batch to the next, and open the file
/// again to go back.
pub struct Archive<R: Read + Seek> {
    text: BufReader<Frames<R>>,
    position: u64,
}

impl<R: Read + Seek> Archive<R> {
    pub fn new(file: R) -> Self {
        Self {
            text: BufReader::with_capacity(1 << 16, Frames::Between(BufReader::new(file))),
            position: 0,
        }
    }
}

impl<R: Read + Seek> Read for Archive<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self.fill_buf()?.read(buffer)?;
        self.consume(read);
        Ok(read)
    }
}

impl<R: Read + Seek> BufRead for Archive<R> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if self.position > MAX_TEXT_BYTES {
            return Err(ErrorKind::FileTooLarge.into());
        }
        self.text.fill_buf()
    }

    fn consume(&mut self, bytes: usize) {
        self.position += bytes as u64;
        self.text.consume(bytes);
    }
}

impl<R: Read + Seek> LogInput for Archive<R> {
    fn resume(&mut self, offset: u64) -> io::Result<Option<u64>> {
        while self.position < offset {
            let ahead = self.fill_buf()?.len() as u64;
            if ahead == 0 {
                return Ok(None);
            }
            self.consume(ahead.min(offset - self.position) as usize);
        }
        // The length is unknown before the end.
        Ok((self.position == offset).then_some(u64::MAX))
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    /// Made with Python's `compression.zstd` (libzstd 1.5.7) from synthetic
    /// text: a frame with its size and a checksum, a skippable frame, an empty
    /// frame, and a frame without its size.
    const FILE: &[u8] = include_bytes!("../tests/data/frames.zst");

    fn expected() -> String {
        (0..3_000)
            .map(|n| format!("{{\"synthetic\":{n}}}\n"))
            .collect()
    }

    #[test]
    fn several_frames_are_one_text() {
        let mut text = String::new();
        let mut archive = Archive::new(Cursor::new(FILE));
        archive.read_to_string(&mut text).unwrap();
        assert_eq!(text, expected());
        assert_eq!(archive.read(&mut [0; 8]).unwrap(), 0);
    }

    #[test]
    fn reading_continues_at_an_offset_and_never_goes_back() {
        let text = expected();
        let mut archive = Archive::new(Cursor::new(FILE));
        for offset in [5, 5, 30_000, 40_000] {
            assert_eq!(archive.resume(offset).unwrap(), Some(u64::MAX));
            let next = archive.fill_buf().unwrap();
            assert_eq!(next, &text.as_bytes()[offset as usize..][..next.len()]);
        }
        assert_eq!(archive.resume(39_999).unwrap(), None);
        let end = text.len() as u64;
        assert_eq!(archive.resume(end).unwrap(), Some(u64::MAX));
        assert!(archive.fill_buf().unwrap().is_empty());
        assert_eq!(archive.resume(end + 1).unwrap(), None);
    }

    #[test]
    fn a_damaged_file_is_an_error_and_not_an_end() {
        let read = |bytes: &[u8]| {
            let mut out = Vec::new();
            Archive::new(Cursor::new(bytes)).read_to_end(&mut out)
        };
        assert_eq!(read(b"").unwrap(), 0);
        assert!(read(b"synthetic text").is_err());
        assert!(read(&FILE[..3]).is_err());
        assert!(read(&FILE[..FILE.len() - 9]).is_err());
        assert!(read(&[FILE, b"rest"].concat()).is_err());
    }
}
