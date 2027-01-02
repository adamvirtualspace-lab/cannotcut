//! Photos kept sideways. A phone writes a photo as its sensor has it, with a note (EXIF) of how
//! to turn it to look at; here the note is read, and the picture turned by it.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use ffmpeg::format::Pixel;
use ffmpeg::software::scaling;
use ffmpeg::{codec, ffi, frame};
use ffmpeg_next as ffmpeg;

use crate::Error;

/// How much of a file is looked through for the note, which comes before the picture.
const LOOKED_THROUGH: u64 = 256 * 1024;

/// How a picture is to be turned or mirrored, by its number in EXIF: 1 is as it is, and from 5
/// on its sides change places.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Turn(u8);

impl Turn {
    pub const NONE: Self = Self(1);

    /// What the file at `path`, whose pictures are in `codec`, says of itself. Only a JPEG does.
    pub fn of(path: &Path, codec: codec::Id) -> Self {
        let is_photo = path.extension().is_some_and(|ending| {
            ["jpg", "jpeg", "jpe", "jfif"].iter().any(|photo| ending.eq_ignore_ascii_case(photo))
        });
        if codec != codec::Id::MJPEG || !is_photo {
            return Self::NONE;
        }
        let mut start = Vec::new();
        let read = File::open(path).and_then(|file| file.take(LOOKED_THROUGH).read_to_end(&mut start));
        read.ok().and_then(|_| noted(&start)).map_or(Self::NONE, Self)
    }

    /// The size a picture of this size has once turned.
    pub fn size(self, (width, height): (u32, u32)) -> (u32, u32) {
        if self.0 >= 5 { (height, width) } else { (width, height) }
    }

    /// Turns `picture`.
    pub fn apply(self, picture: &mut frame::Video) -> Result<(), Error> {
        if self == Self::NONE {
            return Ok(());
        }
        let mut converted = None;
        // Colours kept at half the size one way only would need it the other way once turned.
        if !matches!(picture.format(), Pixel::YUVJ420P | Pixel::YUV420P | Pixel::YUVJ444P | Pixel::YUV444P | Pixel::GRAY8) {
            let (width, height) = (picture.width(), picture.height());
            let flags = scaling::Flags::BILINEAR;
            let mut full = frame::Video::empty();
            scaling::Context::get(picture.format(), width, height, Pixel::YUVJ444P, width, height, flags)
                .and_then(|mut scaler| scaler.run(picture, &mut full))
                .map_err(|error| Error::new("turn the photo", error))?;
            converted = Some(full);
        }
        let from = converted.as_ref().unwrap_or(picture);
        let (width, height) = self.size((from.width(), from.height()));
        let mut to = frame::Video::new(from.format(), width, height);
        for plane in 0..from.planes() {
            let (wide, high) = (from.plane_width(plane) as usize, from.plane_height(plane) as usize);
            let (across, down) = (to.plane_width(plane) as usize, to.plane_height(plane) as usize);
            let (stride, to_stride) = (from.stride(plane), to.stride(plane));
            let source = from.data(plane);
            for (y, row) in to.data_mut(plane).chunks_mut(to_stride).take(down).enumerate() {
                for (x, value) in row[..across].iter_mut().enumerate() {
                    let (column, line) = match self.0 {
                        2 => (wide - 1 - x, y),
                        3 => (wide - 1 - x, high - 1 - y),
                        4 => (x, high - 1 - y),
                        5 => (y, x),
                        6 => (y, high - 1 - x),
                        7 => (wide - 1 - y, high - 1 - x),
                        _ => (wide - 1 - y, x),
                    };
                    *value = source[line * stride + column];
                }
            }
        }
        // SAFETY: both are frames of their own; only what is said of the picture is copied.
        let result = unsafe { ffi::av_frame_copy_props(to.as_mut_ptr(), picture.as_ptr()) };
        if result < 0 {
            return Err(Error::new("turn the photo", ffmpeg::Error::from(result)));
        }
        *picture = to;
        Ok(())
    }
}

/// The number in the EXIF note of a JPEG file that begins with `file`.
fn noted(file: &[u8]) -> Option<u8> {
    let mut rest = file.strip_prefix(&[0xFF, 0xD8])?;
    loop {
        // Each part: its mark, and its length with the length itself.
        let (mark, length) = (rest.get(..2)?, rest.get(2..4)?);
        // The picture itself: no note comes after it begins.
        if mark[0] != 0xFF || mark[1] == 0xDA {
            return None;
        }
        let end = 2 + usize::from(u16::from_be_bytes([length[0], length[1]]));
        let part = rest.get(4..end)?;
        if mark[1] == 0xE1
            && let Some(note) = part.strip_prefix(b"Exif\0\0")
        {
            return orientation(note);
        }
        rest = &rest[end..];
    }
}

/// The orientation in a note laid out as a TIFF file is.
fn orientation(note: &[u8]) -> Option<u8> {
    let little = match note.get(..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let short = |at: usize| {
        let bytes: [u8; 2] = note.get(at..at.checked_add(2)?)?.try_into().ok()?;
        Some(if little { u16::from_le_bytes(bytes) } else { u16::from_be_bytes(bytes) })
    };
    let bytes: [u8; 4] = note.get(4..8)?.try_into().ok()?;
    let list = if little { u32::from_le_bytes(bytes) } else { u32::from_be_bytes(bytes) } as usize;
    let entries = usize::from(short(list)?);
    let found = (0..entries).map(|index| list + 2 + index * 12).find(|at| short(*at) == Some(0x0112))?;
    short(found + 8).and_then(|value| u8::try_from(value).ok()).filter(|value| (1..=8).contains(value))
}
