//! Writing a film: full-size pictures read from clips, and an MP4 file they and the sound are
//! encoded into.

use crate::spread::spread;
use std::path::Path;
use std::ptr;

use ffmpeg::format::Pixel;
use ffmpeg::software::scaling;
use ffmpeg::{Dictionary, Packet, codec, decoder, encoder, ffi, format, frame, media};
use ffmpeg_next as ffmpeg;

use crate::session::{DecoderSource, Device, HARDWARE, has_alpha, init, parameters_format, raw_rational, timing};
use crate::{CHANNELS, Colors, Error, Matrix};

/// Video encoders tried in turn: the graphics card's own first, then the system's, then one
/// that runs on the processor and is always there.
#[cfg(windows)]
const VIDEO_ENCODERS: &[&str] = &["h264_amf", "h264_mf", "libopenh264"];
#[cfg(not(windows))]
const VIDEO_ENCODERS: &[&str] = &["libopenh264"];
/// Names a video encoder to use instead of trying them in turn, for checking each of them.
const ENCODER_VARIABLE: &str = "CANNOTCUT_VIDEO_ENCODER";
/// The sound's bit rate, in bits a second.
pub const AUDIO_BIT_RATE: usize = 192_000;
/// A seek lands on the keyframe before this much ahead of the frame wanted, so that the frame
/// is reached however the file's keyframes and reordered frames fall.
const SEEK_RUN_UP: ffi::AVRational = ffi::AVRational { num: 1, den: 1 };
/// Black in limited-range YUV.
const BLACK_LUMA: u8 = 16;
const BLACK_CHROMA: u8 = 128;

/// The size of the pictures in a media file.
pub fn picture_size(path: &Path) -> Result<(u32, u32), Error> {
    init();
    let input = format::input(path).map_err(|error| Error::new("open clip", error))?;
    let stream = input
        .streams()
        .best(media::Type::Video)
        .ok_or_else(|| Error("clip has no video stream".to_string()))?;
    let parameters = stream.parameters();
    let (width, height) = unsafe {
        let parameters = parameters.as_ptr();
        ((*parameters).width, (*parameters).height)
    };
    Ok((width.max(0) as u32, height.max(0) as u32))
}

/// What a media file holds, as far as it says without being decoded.
#[derive(Clone, Debug)]
pub struct MediaFacts {
    /// Whether it has pictures: one with sound alone has no size, frame rate or frames.
    pub has_pictures: bool,
    /// Its pictures have see-through parts: an alpha channel.
    pub has_alpha: bool,
    pub width: u32,
    pub height: u32,
    /// Frames per second as a fraction.
    pub frame_rate: crate::Ratio,
    /// As a clip of it is made in the editor.
    pub frame_count: u64,
    /// How long it lasts.
    pub seconds: f64,
    /// The pictures' codec, or the sound's when it has no pictures.
    pub codec: String,
    pub has_sound: bool,
}

/// What a media file holds: its pictures, or its sound when it has nothing else.
pub fn probe(path: &Path) -> Result<MediaFacts, Error> {
    init();
    let input = format::input(path).map_err(|error| Error::new("open clip", error))?;
    let has_sound = input.streams().best(media::Type::Audio).is_some();
    let Some(stream) = input.streams().best(media::Type::Video) else {
        let stream = input
            .streams()
            .best(media::Type::Audio)
            .ok_or_else(|| Error("the file has neither pictures nor sound".to_string()))?;
        let base = stream.time_base();
        let seconds = match stream.duration() {
            duration if duration > 0 && base.denominator() > 0 => {
                duration as f64 * f64::from(base.numerator()) / f64::from(base.denominator())
            }
            _ => input.duration().max(0) as f64 / 1_000_000.0,
        };
        let id = stream.parameters().id();
        return Ok(MediaFacts {
            has_pictures: false,
            has_alpha: false,
            width: 0,
            height: 0,
            frame_rate: crate::Ratio { num: 0, den: 1 },
            frame_count: 0,
            seconds,
            codec: decoder::find(id).map_or_else(|| format!("{id:?}"), |codec| codec.name().to_string()),
            has_sound: true,
        });
    };
    let (frame_rate, frame_count) = timing(&input, &stream);
    let parameters = stream.parameters();
    let (width, height) = unsafe {
        let parameters = parameters.as_ptr();
        ((*parameters).width, (*parameters).height)
    };
    let codec = decoder::find(parameters.id()).map_or_else(|| format!("{:?}", parameters.id()), |codec| codec.name().to_string());
    Ok(MediaFacts {
        has_pictures: true,
        has_alpha: has_alpha(parameters_format(&parameters)),
        width: width.max(0) as u32,
        height: height.max(0) as u32,
        frame_rate: crate::Ratio {
            num: frame_rate.num,
            den: frame_rate.den,
        },
        frame_count,
        seconds: frame_count as f64 * f64::from(frame_rate.den) / f64::from(frame_rate.num.max(1)),
        codec,
        has_sound,
    })
}

/// What the film is like.
#[derive(Clone, Copy, Debug)]
pub struct FilmFormat {
    pub width: u32,
    pub height: u32,
    /// Frames per second as a fraction: numerator, denominator.
    pub rate: (u32, u32),
    /// Sound samples per second.
    pub sample_rate: u32,
    /// The pictures' bit rate, in bits a second; they may take half as much again for a
    /// moment where much happens. Encoders aiming at a quality instead were tried: on a
    /// recorded screen they either came out blurrier at their best or had no ceiling at all
    /// on busy pictures.
    pub bit_rate: usize,
}

/// A picture of the film, in the form its encoder takes.
pub struct FilmPicture {
    frame: frame::Video,
    /// How much of each pixel is seen when laid over another picture, 0 to 255, row by row
    /// with no padding; None when all of it is.
    alpha: Option<Vec<u8>>,
}

impl FilmPicture {
    fn new(format: Pixel, width: u32, height: u32) -> Self {
        let mut picture = Self {
            frame: frame::Video::new(format, width, height),
            alpha: None,
        };
        picture.clear();
        picture
    }

    /// A black picture `width` by `height` (each made even), to draw a frame into without a
    /// film being written.
    pub fn blank(width: u32, height: u32) -> Self {
        Self::new(Pixel::YUV420P, (width & !1).max(2), (height & !1).max(2))
    }

    /// A black picture of this one's size and form.
    pub fn blank_like(&self) -> Self {
        Self::new(self.frame.format(), self.frame.width(), self.frame.height())
    }

    /// A black picture of this one's form, `width` by `height` (each made even).
    pub fn blank_sized(&self, width: u32, height: u32) -> Self {
        Self::new(self.frame.format(), (width & !1).max(2), (height & !1).max(2))
    }

    /// Its width and height in pixels.
    pub fn size(&self) -> (u32, u32) {
        (self.frame.width(), self.frame.height())
    }

    /// The picture as a JPEG file, in full-range colours as JPEG has them.
    pub fn to_jpeg(&self) -> Result<Vec<u8>, Error> {
        init();
        let (width, height) = self.size();
        let mut full = frame::Video::new(Pixel::YUVJ420P, width, height);
        let nv12 = self.frame.format() == Pixel::NV12;
        let luma = |value: u8| ((f32::from(value) - 16.0) * 255.0 / 219.0).round().clamp(0.0, 255.0) as u8;
        let chroma = |value: u8| ((f32::from(value) - 128.0) * 255.0 / 224.0 + 128.0).round().clamp(0.0, 255.0) as u8;
        let (stride, to_stride) = (self.frame.stride(0), full.stride(0));
        for row in 0..height as usize {
            let from = &self.frame.data(0)[row * stride..][..width as usize];
            let to = &mut full.data_mut(0)[row * to_stride..][..width as usize];
            for (to, from) in to.iter_mut().zip(from) {
                *to = luma(*from);
            }
        }
        let (chroma_width, chroma_height) = (width as usize / 2, height as usize / 2);
        for (plane, which) in [(1, 0), (2, 1)] {
            let to_stride = full.stride(plane);
            for row in 0..chroma_height {
                for column in 0..chroma_width {
                    let value = if nv12 {
                        self.frame.data(1)[row * self.frame.stride(1) + column * 2 + which]
                    } else {
                        self.frame.data(plane)[row * self.frame.stride(plane) + column]
                    };
                    full.data_mut(plane)[row * to_stride + column] = chroma(value);
                }
            }
        }
        let codec = encoder::find(codec::Id::MJPEG).ok_or_else(|| Error("no JPEG encoder".to_string()))?;
        let mut video = codec::Context::new_with_codec(codec)
            .encoder()
            .video()
            .map_err(|error| Error::new("set up JPEG encoder", error))?;
        video.set_width(width);
        video.set_height(height);
        video.set_format(Pixel::YUVJ420P);
        video.set_time_base(ffmpeg::Rational::new(1, 25));
        video.set_flags(codec::Flags::QSCALE);
        unsafe {
            let context = video.as_mut_ptr();
            // Good quality for a picture to look at: 2 is best, 31 worst.
            (*context).global_quality = 3 * ffi::FF_QP2LAMBDA;
            (*context).color_range = ffi::AVColorRange::AVCOL_RANGE_JPEG;
        }
        let mut opened = video
            .open_as(codec)
            .map_err(|error| Error::new("open JPEG encoder", error))?;
        full.set_pts(Some(0));
        unsafe {
            (*full.as_mut_ptr()).quality = 3 * ffi::FF_QP2LAMBDA;
        }
        opened.send_frame(&full).map_err(|error| Error::new("encode JPEG", error))?;
        opened.send_eof().map_err(|error| Error::new("encode JPEG", error))?;
        let mut packet = Packet::empty();
        opened
            .receive_packet(&mut packet)
            .map_err(|error| Error::new("encode JPEG", error))?;
        Ok(packet.data().map(<[u8]>::to_vec).unwrap_or_default())
    }

    /// Fills the picture with packed 4:2:0 planes of its own size: `luma`, a (Cb, Cr) pair per
    /// two by two pixels in `chroma`, and how much of each pixel is seen in `alpha`, all in
    /// the film's colours.
    pub fn fill(&mut self, luma: &[u8], chroma: &[u8], alpha: Vec<u8>) {
        let width = self.frame.width() as usize;
        let height = self.frame.height() as usize;
        let (chroma_width, chroma_height) = (width / 2, height / 2);
        let nv12 = self.frame.format() == Pixel::NV12;
        let stride = self.frame.stride(0);
        let data = self.frame.data_mut(0);
        for row in 0..height {
            data[row * stride..][..width].copy_from_slice(&luma[row * width..][..width]);
        }
        if nv12 {
            let stride = self.frame.stride(1);
            let data = self.frame.data_mut(1);
            for row in 0..chroma_height {
                let packed = &chroma[row * chroma_width * 2..][..chroma_width * 2];
                data[row * stride..][..chroma_width * 2].copy_from_slice(packed);
            }
        } else {
            for (plane, value) in [(1, 0), (2, 1)] {
                let stride = self.frame.stride(plane);
                let data = self.frame.data_mut(plane);
                for row in 0..chroma_height {
                    for column in 0..chroma_width {
                        data[row * stride + column] =
                            chroma[(row * chroma_width + column) * 2 + value];
                    }
                }
            }
        }
        self.alpha = Some(alpha);
    }

    /// Changes the part `area` of the picture (left, top, width, height, in pixels; even): blurs
    /// it `blur` pixels round; sharpens its luma, when `sharpen` is given, against the average of
    /// the four pixels next to each; maps each pixel's luma and chroma (0 to 1) through `color`;
    /// and darkens it by `vignette`, given its place across the area (-1 to 1 each way). Luma is
    /// mapped with its block's chroma, and chroma with the mean of its block's luma, both as
    /// they were before: a change of colour can take both into account.
    pub fn adjust(
        &mut self,
        area: [u32; 4],
        blur: f32,
        sharpen: Option<&dyn Fn(f32, f32) -> f32>,
        color: &(dyn Fn(f32, f32, f32) -> (f32, f32, f32) + Sync),
        vignette: &(dyn Fn(f32, f32) -> f32 + Sync),
    ) {
        let [left, top, width, height] = area.map(|side| side as usize & !1);
        if width == 0 || height == 0 {
            return;
        }
        let (chroma_width, chroma_height) = (width / 2, height / 2);
        let nv12 = self.frame.format() == Pixel::NV12;
        // Out of the frame, 0 to 1.
        let mut luma = vec![0.0f32; width * height];
        let mut blue = vec![0.0f32; chroma_width * chroma_height];
        let mut red = vec![0.0f32; chroma_width * chroma_height];
        {
            let stride = self.frame.stride(0);
            let data = self.frame.data(0);
            spread(&mut luma, width, |first, rows| {
                for (row, out) in rows.chunks_exact_mut(width).enumerate() {
                    let line = &data[(top + first + row) * stride + left..][..width];
                    for (out, value) in out.iter_mut().zip(line) {
                        *out = f32::from(*value) / 255.0;
                    }
                }
            });
            for row in 0..chroma_height {
                for column in 0..chroma_width {
                    let (x, y) = (left / 2 + column, top / 2 + row);
                    let (cb, cr) = if nv12 {
                        let at = y * self.frame.stride(1) + 2 * x;
                        (self.frame.data(1)[at], self.frame.data(1)[at + 1])
                    } else {
                        (
                            self.frame.data(1)[y * self.frame.stride(1) + x],
                            self.frame.data(2)[y * self.frame.stride(2) + x],
                        )
                    };
                    blue[row * chroma_width + column] = f32::from(cb) / 255.0;
                    red[row * chroma_width + column] = f32::from(cr) / 255.0;
                }
            }
        }
        if blur >= 0.5 {
            box_blur(&mut luma, width, height, blur);
            box_blur(&mut blue, chroma_width, chroma_height, blur / 2.0);
            box_blur(&mut red, chroma_width, chroma_height, blur / 2.0);
        }
        if let Some(sharpen) = sharpen {
            let source = luma.clone();
            let at = |x: usize, y: usize| source[y.min(height - 1) * width + x.min(width - 1)];
            for y in 0..height {
                for x in 0..width {
                    let around = (at(x.saturating_sub(1), y)
                        + at(x + 1, y)
                        + at(x, y.saturating_sub(1))
                        + at(x, y + 1))
                        / 4.0;
                    luma[y * width + x] = sharpen(at(x, y), around);
                }
            }
        }
        // Across the area, -1 to 1 each way, at the middle of a pixel.
        let across = |x: f32, y: f32| (x / width as f32 * 2.0 - 1.0, y / height as f32 * 2.0 - 1.0);
        let (source_blue, source_red) = (blue.clone(), red.clone());
        let mut block_luma = vec![0.0f32; chroma_width * chroma_height];
        spread(&mut block_luma, chroma_width, |first, rows| {
            for (row, out) in rows.chunks_exact_mut(chroma_width).enumerate() {
                let y = first + row;
                for (x, out) in out.iter_mut().enumerate() {
                    let at = |dx: usize, dy: usize| luma[(2 * y + dy) * width + 2 * x + dx];
                    *out = (at(0, 0) + at(1, 0) + at(0, 1) + at(1, 1)) / 4.0;
                }
            }
        });
        spread(&mut luma, width, |first, rows| {
            for (row, out) in rows.chunks_exact_mut(width).enumerate() {
                let y = first + row;
                for (x, out) in out.iter_mut().enumerate() {
                    let block = (y / 2) * chroma_width + x / 2;
                    let (graded, _, _) = color(*out, source_blue[block], source_red[block]);
                    let (u, v) = across(x as f32 + 0.5, y as f32 + 0.5);
                    *out = graded * vignette(u, v);
                }
            }
        });
        let mut pairs = vec![(0.0f32, 0.0f32); chroma_width * chroma_height];
        spread(&mut pairs, chroma_width, |first, rows| {
            for (row, out) in rows.chunks_exact_mut(chroma_width).enumerate() {
                let y = first + row;
                for (x, out) in out.iter_mut().enumerate() {
                    let at = y * chroma_width + x;
                    let (_, cb, cr) = color(block_luma[at], source_blue[at], source_red[at]);
                    let (u, v) = across(2.0 * x as f32 + 1.0, 2.0 * y as f32 + 1.0);
                    let kept = vignette(u, v);
                    *out = ((cb - 0.5) * kept + 0.5, (cr - 0.5) * kept + 0.5);
                }
            }
        });
        for ((blue, red), (cb, cr)) in blue.iter_mut().zip(&mut red).zip(&pairs) {
            (*blue, *red) = (*cb, *cr);
        }
        // Back into the frame.
        let byte = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
        let stride = self.frame.stride(0);
        let data = self.frame.data_mut(0);
        let below = (data.len() - top * stride).min(height * stride);
        spread(&mut data[top * stride..][..below], stride, |first, rows| {
            for (row, line) in rows.chunks_mut(stride).enumerate() {
                let from = &luma[(first + row) * width..][..width];
                for (out, value) in line[left..][..width].iter_mut().zip(from) {
                    *out = byte(*value);
                }
            }
        });
        for row in 0..chroma_height {
            for column in 0..chroma_width {
                let (x, y) = (left / 2 + column, top / 2 + row);
                let (cb, cr) = (
                    byte(blue[row * chroma_width + column]),
                    byte(red[row * chroma_width + column]),
                );
                if nv12 {
                    let at = y * self.frame.stride(1) + 2 * x;
                    let data = self.frame.data_mut(1);
                    data[at] = cb;
                    data[at + 1] = cr;
                } else {
                    let at = y * self.frame.stride(1) + x;
                    self.frame.data_mut(1)[at] = cb;
                    let at = y * self.frame.stride(2) + x;
                    self.frame.data_mut(2)[at] = cr;
                }
            }
        }
    }

    /// What [`Self::adjust`] makes of each luma sample through `color`, by its value and its
    /// block's chroma: for [`Self::recolor`].
    pub fn luma_table(color: &(dyn Fn(f32, f32, f32) -> (f32, f32, f32) + Sync)) -> Vec<u8> {
        let mut table = vec![0u8; 1 << 24];
        spread(&mut table, 1 << 8, |first, rows| {
            for (row, out) in rows.chunks_exact_mut(1 << 8).enumerate() {
                let share = |value: usize| (value & 255) as f32 / 255.0;
                let (luma, blue) = (share((first + row) >> 8), share(first + row));
                for (red, out) in out.iter_mut().enumerate() {
                    *out = (color(luma, blue, share(red)).0.clamp(0.0, 1.0) * 255.0).round() as u8;
                }
            }
        });
        table
    }

    /// [`Self::adjust`] by `color` alone, with nothing blurred, sharpened or darkened, sample
    /// for sample the same: `table` is the colour's [`Self::luma_table`]. False, with nothing
    /// done, for a picture that is not NV12.
    pub fn recolor(
        &mut self,
        area: [u32; 4],
        table: &[u8],
        color: &(dyn Fn(f32, f32, f32) -> (f32, f32, f32) + Sync),
    ) -> bool {
        let [left, top, width, height] = area.map(|side| side as usize & !1);
        if self.frame.format() != Pixel::NV12 || table.len() != 1 << 24 {
            return false;
        }
        if width == 0 || height == 0 {
            return true;
        }
        // Chroma first, from luma as it was; luma then needs the chroma that was.
        let chroma_stride = self.frame.stride(1);
        let mut was = vec![0u8; width * (height / 2)];
        for (row, out) in was.chunks_exact_mut(width).enumerate() {
            out.copy_from_slice(&self.frame.data(1)[(top / 2 + row) * chroma_stride + left..][..width]);
        }
        let mut made = vec![0u8; was.len()];
        {
            let stride = self.frame.stride(0);
            let luma = self.frame.data(0);
            let was = &was;
            spread(&mut made, width, |first, rows| {
                // Blocks alike come again and again: what they became is kept by what they were.
                let mut known = vec![(u64::MAX, [0u8; 2]); 1 << 14];
                for (row, out) in rows.chunks_exact_mut(width).enumerate() {
                    let y = first + row;
                    let upper = &luma[(top + 2 * y) * stride + left..][..width];
                    let lower = &luma[(top + 2 * y + 1) * stride + left..][..width];
                    let chroma = &was[y * width..][..width];
                    for x in (0..width).step_by(2) {
                        let share = |value: u8| f32::from(value) / 255.0;
                        let mean = (share(upper[x]) + share(upper[x + 1]) + share(lower[x]) + share(lower[x + 1])) / 4.0;
                        let key = u64::from(mean.to_bits()) << 16 | u64::from(chroma[x]) << 8 | u64::from(chroma[x + 1]);
                        let place = &mut known[(key.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 50) as usize];
                        if place.0 != key {
                            let (_, cb, cr) = color(mean, share(chroma[x]), share(chroma[x + 1]));
                            // As the vignette leaves it where there is none.
                            let byte = |value: f32| (((value - 0.5) + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8;
                            *place = (key, [byte(cb), byte(cr)]);
                        }
                        out[x..x + 2].copy_from_slice(&place.1);
                    }
                }
            });
        }
        let stride = self.frame.stride(0);
        let data = self.frame.data_mut(0);
        let below = (data.len() - top * stride).min(height * stride);
        spread(&mut data[top * stride..][..below], stride, |first, rows| {
            for (row, line) in rows.chunks_mut(stride).enumerate() {
                let chroma = &was[(first + row) / 2 * width..][..width];
                for (pair, chroma) in line[left..][..width].chunks_exact_mut(2).zip(chroma.chunks_exact(2)) {
                    let block = usize::from(chroma[0]) << 8 | usize::from(chroma[1]);
                    for value in pair {
                        *value = table[usize::from(*value) << 16 | block];
                    }
                }
            }
        });
        let data = self.frame.data_mut(1);
        for (row, from) in made.chunks_exact(width).enumerate() {
            data[(top / 2 + row) * chroma_stride + left..][..width].copy_from_slice(from);
        }
        true
    }

    /// Lays a layer over this picture: the part `area` of `layer` (left, top, width, height in
    /// pixels: where a [`ClipReader`] drew its picture, fitted inside the frame), placed by
    /// `corners` (a 2x2 matrix column by column and an offset, from -1 to 1 across the picture
    /// to -1 to 1 across the frame, y up; see `Transform::corners`), and seen as much as
    /// `opacity` says, 0 to 1; with `mask`, as much as it gives at each point of the frame (-1
    /// to 1 across it, y up), 0 to 1; with `wash` (red, green and blue, 0 to 1, and how much),
    /// its colours gone that far towards that one. The layer can be of another size than this
    /// picture, which is the film's; their formats are the same.
    pub fn lay_over(
        &mut self,
        layer: &FilmPicture,
        area: [u32; 4],
        corners: [f32; 6],
        opacity: f32,
        mask: Option<&(dyn Fn(f32, f32) -> f32 + Sync)>,
        wash: Option<([f32; 3], f32)>,
    ) {
        let [column_x0, column_x1, column_y0, column_y1, offset_x, offset_y] = corners;
        let determinant = column_x0 * column_y1 - column_y0 * column_x1;
        if determinant.abs() < 1e-9 || opacity <= 0.0 || area[2] == 0 || area[3] == 0 {
            return;
        }
        // A picture that fills the frame and is all seen: each sample lands on its own place (to
        // within a two-thousandth of one, far too little to round to another value).
        let unmoved = corners.iter().zip([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]).all(|(is, rest)| *is == rest);
        if unmoved
            && opacity >= 1.0
            && layer.alpha.is_none()
            && mask.is_none()
            && wash.is_none_or(|(_, amount)| amount <= 0.0)
            && area == [0, 0, self.frame.width(), self.frame.height()]
            && layer.frame.format() == self.frame.format()
        {
            let planes: &[(usize, usize)] = if self.frame.format() == Pixel::NV12 {
                &[(1, 1), (1, 2)]
            } else {
                &[(1, 1), (2, 2), (2, 2)]
            };
            let (width, height) = (self.frame.width() as usize, self.frame.height() as usize);
            for (plane, (across, down)) in planes.iter().enumerate() {
                let (stride, from_stride) = (self.frame.stride(plane), layer.frame.stride(plane));
                let (columns, rows) = (width / across, height / down);
                let from = layer.frame.data(plane);
                let to = self.frame.data_mut(plane);
                for row in 0..rows {
                    to[row * stride..][..columns].copy_from_slice(&from[row * from_stride..][..columns]);
                }
            }
            return;
        }
        // From a point of the frame back to the picture: the matrix's inverse, row by row.
        let inverse = [
            column_y1 / determinant,
            -column_y0 / determinant,
            -column_x1 / determinant,
            column_x0 / determinant,
        ];
        let (width, height) = (self.frame.width() as f32, self.frame.height() as f32);
        let opacity = opacity.min(1.0);
        // How much of the layer is seen at a point of it, in luma pixels.
        let row_length = layer.frame.width() as usize;
        let alpha = layer.alpha.as_deref();
        // Where in the layer anything is seen, from -1 to 1 across its area, y up: there is
        // nothing to lay outside it. A few pixels more, for what is read between pixels.
        let mut reach = [-1.0f32, -1.0, 1.0, 1.0];
        if let Some(alpha) = alpha {
            let (mut first_x, mut last_x, mut first_y, mut last_y) = (usize::MAX, 0, usize::MAX, 0);
            for (y, row) in alpha.chunks_exact(row_length.max(1)).enumerate() {
                if let Some(first) = row.iter().position(|value| *value > 0) {
                    let last = row.iter().rposition(|value| *value > 0).unwrap_or(first);
                    (first_x, last_x) = (first_x.min(first), last_x.max(last));
                    (first_y, last_y) = (first_y.min(y), y);
                }
            }
            if first_x > last_x {
                return;
            }
            let [left, top, across, down] = area.map(|side| side as f32);
            let x = |at: f32| ((at - left) / across * 2.0 - 1.0).clamp(-1.0, 1.0);
            let y = |at: f32| (1.0 - (at - top) / down * 2.0).clamp(-1.0, 1.0);
            reach = [x(first_x as f32 - 4.0), y(last_y as f32 + 5.0), x(last_x as f32 + 5.0), y(first_y as f32 - 4.0)];
        }
        let seen = |x: f32, y: f32| -> f32 {
            let Some(alpha) = alpha else {
                return opacity;
            };
            let [left, top] = [area[0] as f32, area[1] as f32];
            let [right, bottom] = [left + area[2] as f32 - 1.0, top + area[3] as f32 - 1.0];
            let read = |x: f32, y: f32| {
                let at = y.clamp(top, bottom) as usize * row_length + x.clamp(left, right) as usize;
                f32::from(alpha.get(at).copied().unwrap_or(0))
            };
            opacity * bilinear(read, x, y) / 255.0
        };
        // The wash's colour as this picture keeps colours, and how far towards it.
        let (washed, wash_amount) = wash.map_or(([0.0; 3], 0.0), |(rgb, amount)| {
            (yuv_of(rgb), amount.clamp(0.0, 1.0))
        });
        // `scale` is 1 for luma, 2 for chroma: a chroma sample covers two pixels each way.
        // `towards` is the wash's value for each value of a sample: luma, or the chroma
        // plane's one or two.
        let lay = |target: &mut frame::Video,
                   plane: usize,
                   scale: f32,
                   interleaved: bool,
                   towards: [f32; 2]| {
            let stride = target.stride(plane);
            let rows = (height / scale).ceil() as usize;
            let columns = (width / scale).ceil() as usize;
            let source_stride = layer.frame.stride(plane);
            let source = layer.frame.data(plane);
            // The area, in this plane's samples.
            let [left, top, area_width, area_height] = area.map(|side| side as f32 / scale);
            // Only where the placed picture can be: the box round its four corners.
            let mut low = [f32::MAX; 2];
            let mut high = [f32::MIN; 2];
            let [low_x, low_y, high_x, high_y] = reach;
            for corner in [[low_x, low_y], [high_x, low_y], [low_x, high_y], [high_x, high_y]] {
                let x = column_x0 * corner[0] + column_y0 * corner[1] + offset_x;
                let y = column_x1 * corner[0] + column_y1 * corner[1] + offset_y;
                let pixel = [(x + 1.0) / 2.0 * width / scale, (1.0 - y) / 2.0 * height / scale];
                for axis in 0..2 {
                    low[axis] = low[axis].min(pixel[axis]);
                    high[axis] = high[axis].max(pixel[axis]);
                }
            }
            let first_column = low[0].floor().max(0.0) as usize;
            let last_column = (high[0].ceil().max(0.0) as usize).min(columns);
            let first_row = low[1].floor().max(0.0) as usize;
            let last_row = (high[1].ceil().max(0.0) as usize).min(rows);
            let data = target.data_mut(plane);
            let values = if interleaved { 2 } else { 1 };
            if first_row >= last_row {
                return;
            }
            let end = (last_row * stride).min(data.len());
            spread(&mut data[first_row * stride..end], stride, |first, band| {
            for (row_in_band, data) in band.chunks_mut(stride).enumerate() {
                let row = first_row + first + row_in_band;
                let frame_y = 1.0 - (row as f32 + 0.5) * scale / height * 2.0;
                let y = frame_y - offset_y;
                for column in first_column..last_column {
                    let frame_x = (column as f32 + 0.5) * scale / width * 2.0 - 1.0;
                    let shown = mask.map_or(1.0, |mask| mask(frame_x, frame_y));
                    if shown <= 0.0 {
                        continue;
                    }
                    let x = frame_x - offset_x;
                    let local_x = inverse[0] * x + inverse[1] * y;
                    let local_y = inverse[2] * x + inverse[3] * y;
                    if local_x.abs() > 1.0 || local_y.abs() > 1.0 {
                        continue;
                    }
                    // The sample of the layer it comes from, between four of them.
                    let source_x = left + (local_x + 1.0) / 2.0 * area_width - 0.5;
                    let source_y = top + (1.0 - local_y) / 2.0 * area_height - 0.5;
                    let seen = shown
                        * seen((source_x + 0.5) * scale - 0.5, (source_y + 0.5) * scale - 0.5);
                    if seen <= 0.0 {
                        continue;
                    }
                    for (value, towards) in towards.iter().enumerate().take(values) {
                        let read = |sample_x: f32, sample_y: f32| {
                            let sample_x = sample_x.clamp(left, left + area_width - 1.0);
                            let sample_y = sample_y.clamp(top, top + area_height - 1.0);
                            let at = sample_y as usize * source_stride
                                + sample_x as usize * values
                                + value;
                            f32::from(source[at])
                        };
                        let mut sampled = bilinear(read, source_x, source_y);
                        sampled += (towards - sampled) * wash_amount;
                        let at = column * values + value;
                        let under = f32::from(data[at]);
                        let laid = under + (sampled - under) * seen;
                        data[at] = laid.round().clamp(0.0, 255.0) as u8;
                    }
                }
            }
            });
        };
        let nv12 = self.frame.format() == Pixel::NV12;
        let [y, cb, cr] = washed;
        lay(&mut self.frame, 0, 1.0, false, [y, y]);
        if nv12 {
            lay(&mut self.frame, 1, 2.0, true, [cb, cr]);
        } else {
            lay(&mut self.frame, 1, 2.0, false, [cb, cb]);
            lay(&mut self.frame, 2, 2.0, false, [cr, cr]);
        }
    }

    /// Paints `color` (red, green and blue, 0 to 1) over this picture, as much at each point
    /// of the frame (-1 to 1 across it, y up) as `amount` gives there, 0 to 1. Only within
    /// `bounds`, in the frame's units: left, bottom, right and top.
    pub fn paint(&mut self, color: [f32; 3], bounds: [f32; 4], amount: &(dyn Fn(f32, f32) -> f32 + Sync)) {
        let (width, height) = (self.frame.width() as f32, self.frame.height() as f32);
        let [y_value, cb, cr] = yuv_of(color);
        let [left, bottom, right, top] = bounds;
        let paint_plane = |target: &mut frame::Video, plane: usize, scale: f32, values: &[f32]| {
            let stride = target.stride(plane);
            let columns = (width / scale).ceil() as usize;
            let rows = (height / scale).ceil() as usize;
            let column_of = |x: f32| (((x + 1.0) / 2.0 * width / scale).max(0.0) as usize).min(columns);
            let row_of = |y: f32| (((1.0 - y) / 2.0 * height / scale).max(0.0) as usize).min(rows);
            let (first_column, last_column) = (column_of(left), (column_of(right) + 1).min(columns));
            let (first_row, last_row) = (row_of(top), (row_of(bottom) + 1).min(rows));
            let data = target.data_mut(plane);
            if first_row >= last_row {
                return;
            }
            let end = (last_row * stride).min(data.len());
            spread(&mut data[first_row * stride..end], stride, |first, band| {
            for (row_in_band, data) in band.chunks_mut(stride).enumerate() {
                let row = first_row + first + row_in_band;
                let frame_y = 1.0 - (row as f32 + 0.5) * scale / height * 2.0;
                for column in first_column..last_column {
                    let frame_x = (column as f32 + 0.5) * scale / width * 2.0 - 1.0;
                    let share = amount(frame_x, frame_y).clamp(0.0, 1.0);
                    if share <= 0.0 {
                        continue;
                    }
                    for (value, towards) in values.iter().enumerate() {
                        let at = column * values.len() + value;
                        let under = f32::from(data[at]);
                        data[at] = (under + (towards - under) * share).round().clamp(0.0, 255.0) as u8;
                    }
                }
            }
            });
        };
        paint_plane(&mut self.frame, 0, 1.0, &[y_value]);
        if self.frame.format() == Pixel::NV12 {
            paint_plane(&mut self.frame, 1, 2.0, &[cb, cr]);
        } else {
            paint_plane(&mut self.frame, 1, 2.0, &[cb]);
            paint_plane(&mut self.frame, 2, 2.0, &[cr]);
        }
    }

    /// Lays it over black, wherever it has see-through parts, so that all of it is seen.
    pub fn flatten(&mut self) {
        let Some(alpha) = self.alpha.take() else {
            return;
        };
        let width = self.frame.width() as usize;
        let height = self.frame.height() as usize;
        let seen = |x: usize, y: usize| f32::from(alpha[y * width + x]) / 255.0;
        let stride = self.frame.stride(0);
        let luma = self.frame.data_mut(0);
        for y in 0..height {
            for x in 0..width {
                let at = y * stride + x;
                let value = f32::from(BLACK_LUMA) + (f32::from(luma[at]) - f32::from(BLACK_LUMA)) * seen(x, y);
                luma[at] = value.round() as u8;
            }
        }
        // Chroma by the mean of its block's alpha.
        let block = |x: usize, y: usize| {
            (seen(2 * x, 2 * y) + seen(2 * x + 1, 2 * y) + seen(2 * x, 2 * y + 1) + seen(2 * x + 1, 2 * y + 1)) / 4.0
        };
        let towards = |value: u8, amount: f32| {
            (f32::from(BLACK_CHROMA) + (f32::from(value) - f32::from(BLACK_CHROMA)) * amount).round() as u8
        };
        let (chroma_width, chroma_height) = (width / 2, height / 2);
        if self.frame.format() == Pixel::NV12 {
            let stride = self.frame.stride(1);
            let chroma = self.frame.data_mut(1);
            for y in 0..chroma_height {
                for x in 0..chroma_width {
                    let amount = block(x, y);
                    for side in 0..2 {
                        let at = y * stride + 2 * x + side;
                        chroma[at] = towards(chroma[at], amount);
                    }
                }
            }
        } else {
            for plane in [1, 2] {
                let stride = self.frame.stride(plane);
                let chroma = self.frame.data_mut(plane);
                for y in 0..chroma_height {
                    for x in 0..chroma_width {
                        let at = y * stride + x;
                        chroma[at] = towards(chroma[at], block(x, y));
                    }
                }
            }
        }
    }

    /// Makes it all black, and all of it seen.
    pub fn clear(&mut self) {
        self.alpha = None;
        let height = self.frame.height() as usize;
        for plane in 0..self.frame.planes() {
            let value = if plane == 0 { BLACK_LUMA } else { BLACK_CHROMA };
            let rows = if plane == 0 { height } else { height.div_ceil(2) };
            let stride = self.frame.stride(plane);
            let data = self.frame.data_mut(plane);
            let end = (rows * stride).min(data.len());
            data[..end].fill(value);
        }
    }
}

/// The value between four samples at `(x, y)`, read by `read` at whole positions.
/// Blurs `values`, a `width` by `height` plane, about `radius` samples round: a box blur across
/// and then down, twice, which comes close to a soft (Gaussian) one. Edges repeat outwards.
fn box_blur(values: &mut [f32], width: usize, height: usize, radius: f32) {
    // Two boxes of half-width `reach` spread about as far as `radius`.
    let reach = (radius / 1.4).round().max(1.0) as usize;
    let mut line = Vec::new();
    for _ in 0..2 {
        for (count, step, lines, line_step) in [(width, 1, height, width), (height, width, width, 1)]
        {
            for index in 0..lines {
                let start = index * line_step;
                line.clear();
                line.extend((0..count).map(|at| values[start + at * step]));
                let read = |at: isize| line[at.clamp(0, count as isize - 1) as usize];
                let span = (2 * reach + 1) as f32;
                let mut sum: f32 = (-(reach as isize)..=reach as isize).map(read).sum();
                for at in 0..count {
                    values[start + at * step] = sum / span;
                    sum += read(at as isize + reach as isize + 1) - read(at as isize - reach as isize);
                }
            }
        }
    }
}

fn bilinear(read: impl Fn(f32, f32) -> f32, x: f32, y: f32) -> f32 {
    let (base_x, base_y) = (x.floor(), y.floor());
    let (fraction_x, fraction_y) = (x - base_x, y - base_y);
    let top = read(base_x, base_y) * (1.0 - fraction_x) + read(base_x + 1.0, base_y) * fraction_x;
    let below = base_y + 1.0;
    let bottom = read(base_x, below) * (1.0 - fraction_x) + read(base_x + 1.0, below) * fraction_x;
    top * (1.0 - fraction_y) + bottom * fraction_y
}

/// Reads a clip's pictures at full size, in order, as a film needs them.
pub struct ClipReader {
    input: format::context::Input,
    decoder: decoder::Video,
    stream: usize,
    time_base: ffi::AVRational,
    frame_time: ffi::AVRational,
    start_pts: i64,
    decoded: frame::Video,
    transfer: frame::Video,
    /// Start and end of the frame in `decoded`, in stream time.
    current: Option<(i64, i64)>,
    drained: bool,
    scaler: *mut ffi::SwsContext,
    /// What the scaler was made for: source format and size, destination size.
    scaler_for: Option<(i32, u32, u32, u32, u32)>,
    /// Where the last picture went in the film's frame: left, top, width, height.
    drawn: Option<[u32; 4]>,
    /// The last frame drawn, kept to draw again past the end of the clip.
    last: Option<frame::Video>,
    /// The first time asked for that lay past the end of the clip.
    ended_at: Option<i64>,
    /// Its pictures have see-through parts, and they are to be seen through.
    alpha: bool,
    /// Makes the see-through parts' plane, and what it was made for, as `scaler_for`.
    alpha_scaler: *mut ffi::SwsContext,
    alpha_scaler_for: Option<(i32, u32, u32, u32, u32)>,
    /// Where it is made.
    alpha_frame: frame::Video,
}

// The scaler is only used by the reader that owns it, on one thread at a time.
unsafe impl Send for ClipReader {}

impl ClipReader {
    /// Opens a clip's pictures, decoded on the graphics card when `hardware` and it can.
    pub fn open(path: &Path, hardware: bool) -> Result<Self, Error> {
        init();
        let input = format::input(path).map_err(|error| Error::new("open clip", error))?;
        let stream = input
            .streams()
            .best(media::Type::Video)
            .ok_or_else(|| Error("clip has no video stream".to_string()))?;
        let index = stream.index();
        let time_base = raw_rational(stream.time_base());
        let frame_rate = [stream.avg_frame_rate(), stream.rate()]
            .into_iter()
            .map(raw_rational)
            .find(|rate| rate.num > 0 && rate.den > 0)
            .unwrap_or(ffi::AVRational { num: 30, den: 1 });
        let start_pts = match stream.start_time() {
            ffi::AV_NOPTS_VALUE => 0,
            start => start,
        };
        let parameters = stream.parameters().clone();
        let alpha = has_alpha(parameters_format(&parameters));
        let codec = decoder::find(parameters.id())
            .ok_or_else(|| Error(format!("no decoder for {:?}", parameters.id())))?;
        let source = DecoderSource {
            parameters,
            codec,
            // The graphics card's pictures have no see-through parts.
            device: (hardware && !alpha).then(|| Device::create(&codec)).flatten(),
        };
        let decoder = source.open()?;
        let mut input = input;
        // Only the pictures are wanted here; the sound is mixed separately.
        unsafe {
            let context = input.as_mut_ptr();
            for other in 0..(*context).nb_streams as usize {
                if other != index {
                    (**(*context).streams.add(other)).discard = ffi::AVDiscard::AVDISCARD_ALL;
                }
            }
        }
        Ok(Self {
            input,
            decoder,
            stream: index,
            time_base,
            frame_time: ffi::AVRational {
                num: frame_rate.den,
                den: frame_rate.num,
            },
            start_pts,
            decoded: frame::Video::empty(),
            transfer: frame::Video::empty(),
            current: None,
            drained: false,
            scaler: ptr::null_mut(),
            scaler_for: None,
            drawn: None,
            last: None,
            ended_at: None,
            alpha,
            alpha_scaler: ptr::null_mut(),
            alpha_scaler_for: None,
            alpha_frame: frame::Video::empty(),
        })
    }

    /// The size its pictures are recorded at.
    pub fn size(&self) -> (u32, u32) {
        (self.decoder.width(), self.decoder.height())
    }

    /// Whether its pictures have see-through parts.
    pub fn has_alpha(&self) -> bool {
        self.alpha
    }

    /// Where the last picture drawn went in the film's frame: left, top, width and height, in
    /// pixels. None before the first.
    pub fn drawn_area(&self) -> Option<[u32; 4]> {
        self.drawn
    }

    fn frame_to_pts(&self, frame: u64) -> i64 {
        self.start_pts + unsafe { ffi::av_rescale_q(frame as i64, self.frame_time, self.time_base) }
    }

    /// Draws media frame `frame` into `picture`, scaled to fit with black around it. Frames
    /// must be asked for in order; asking for one again draws it again. False when the clip has
    /// no such frame (past its end): its last frame is drawn again then, as it is held on
    /// screen, since `picture` may hold another clip's by now.
    pub fn draw(&mut self, frame: u64, picture: &mut FilmPicture) -> Result<bool, Error> {
        self.draw_with(frame, picture, true)
    }

    /// As [`draw`](Self::draw); with `transparency`, the picture's see-through parts are
    /// given with it (see `FilmPicture::lay_over`), else all of it is seen.
    pub fn draw_with(&mut self, frame: u64, picture: &mut FilmPicture, transparency: bool) -> Result<bool, Error> {
        let drawn = self.draw_frame(frame, picture)?;
        picture.alpha = None;
        if self.alpha && transparency && self.drawn.is_some() {
            self.convert_alpha(picture)?;
        }
        Ok(drawn)
    }

    fn draw_frame(&mut self, frame: u64, picture: &mut FilmPicture) -> Result<bool, Error> {
        let target = self.frame_to_pts(frame);
        if self.ended_at.is_some_and(|ended| target >= ended) {
            return self.draw_last(picture);
        }
        if self.current.is_none_or(|(start, _)| target < start) {
            self.seek(target)?;
        }
        // On to the frame showing at the target.
        while self.current.is_none_or(|(_, end)| end <= target) {
            if !self.advance()? {
                self.ended_at = Some(target);
                return self.draw_last(picture);
            }
        }
        self.convert(picture)?;
        // A new reference to the frame in memory, not a copy of its pictures: the copy from
        // the graphics card when it was decoded there, which cannot be copied from once the
        // decoder has gone on.
        let on_gpu =
            HARDWARE.is_some_and(|hardware| self.decoded.format() == hardware.pixel.into());
        self.last = Some(if on_gpu { &self.transfer } else { &self.decoded }.clone());
        Ok(true)
    }

    /// Draws the last frame drawn again, if there was one. False either way: the frame asked
    /// for is not there.
    fn draw_last(&mut self, picture: &mut FilmPicture) -> Result<bool, Error> {
        if let Some(last) = &self.last {
            self.decoded = last.clone();
            self.convert(picture)?;
        } else {
            // What it holds is some other frame's.
            picture.clear();
        }
        Ok(false)
    }

    fn seek(&mut self, target: i64) -> Result<(), Error> {
        let run_up = unsafe { ffi::av_rescale_q(1, SEEK_RUN_UP, self.time_base) };
        let result = unsafe {
            ffi::av_seek_frame(
                self.input.as_mut_ptr(),
                self.stream as i32,
                target - run_up,
                ffi::AVSEEK_FLAG_BACKWARD,
            )
        };
        if result < 0 && target - run_up > self.start_pts {
            return Err(Error::new("seek", ffmpeg::Error::from(result)));
        }
        self.decoder.flush();
        self.current = None;
        self.drained = false;
        self.ended_at = None;
        Ok(())
    }

    /// Decodes the next frame. False at the end of the clip.
    fn advance(&mut self) -> Result<bool, Error> {
        loop {
            match self.decoder.receive_frame(&mut self.decoded) {
                Ok(()) => {
                    let start = self
                        .decoded
                        .timestamp()
                        .or(self.decoded.pts())
                        .or(self.current.map(|(_, end)| end))
                        .unwrap_or(self.start_pts);
                    let length = match unsafe { (*self.decoded.as_ptr()).duration } {
                        length if length > 0 => length,
                        _ => self.frame_to_pts(1) - self.start_pts,
                    };
                    self.current = Some((start, start + length.max(1)));
                    return Ok(true);
                }
                Err(ffmpeg::Error::Other { errno }) if errno == ffmpeg::error::EAGAIN => {}
                Err(ffmpeg::Error::Eof) => return Ok(false),
                Err(error) => return Err(Error::new("decode", error)),
            }
            if self.drained {
                return Ok(false);
            }
            let mut packet = Packet::empty();
            match packet.read(&mut self.input) {
                Ok(()) if packet.stream() == self.stream => {
                    match self.decoder.send_packet(&packet) {
                        Ok(()) | Err(ffmpeg::Error::InvalidData) => {}
                        Err(error) => return Err(Error::new("decode", error)),
                    }
                }
                Ok(()) => {}
                Err(ffmpeg::Error::Eof) => {
                    let _ = self.decoder.send_eof();
                    self.drained = true;
                }
                Err(error) => return Err(Error::new("read clip", error)),
            }
        }
    }

    /// Scales the decoded frame into the middle of `picture`, as large as fits.
    fn convert(&mut self, picture: &mut FilmPicture) -> Result<(), Error> {
        let on_gpu =
            HARDWARE.is_some_and(|hardware| self.decoded.format() == hardware.pixel.into());
        if on_gpu {
            let result = unsafe {
                ffi::av_frame_unref(self.transfer.as_mut_ptr());
                ffi::av_hwframe_transfer_data(self.transfer.as_mut_ptr(), self.decoded.as_ptr(), 0)
            };
            if result < 0 {
                return Err(Error::new("copy frame from the GPU", ffmpeg::Error::from(result)));
            }
        }
        let colors = Colors::of(&self.decoded);
        let source = if on_gpu { &self.transfer } else { &self.decoded };
        let (width, height) = (source.width(), source.height());
        let target = &mut picture.frame;
        let (out_width, out_height) = (target.width(), target.height());
        let (fit_width, fit_height) = fit(width, height, out_width, out_height);
        let (left, top) = (
            (out_width - fit_width) / 2 & !1,
            (out_height - fit_height) / 2 & !1,
        );
        self.drawn = Some([left, top, fit_width, fit_height]);
        let source_format = unsafe { (*source.as_ptr()).format };
        let wanted = (source_format, width, height, fit_width, fit_height);
        unsafe {
            if self.scaler_for != Some(wanted) {
                ffi::sws_freeContext(self.scaler);
                self.scaler = ffi::sws_getContext(
                    width as i32,
                    height as i32,
                    std::mem::transmute::<i32, ffi::AVPixelFormat>(source_format),
                    fit_width as i32,
                    fit_height as i32,
                    target.format().into(),
                    (scaling::Flags::BICUBIC | scaling::Flags::ACCURATE_RND).bits(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null(),
                );
                if self.scaler.is_null() {
                    self.scaler_for = None;
                    return Err(Error("cannot scale the clip's pictures".to_string()));
                }
                self.scaler_for = Some(wanted);
                // The film is BT.709 in limited range, whatever the clip was.
                let matrix = match colors.matrix {
                    Matrix::Bt601 => ffi::SWS_CS_ITU601,
                    Matrix::Bt709 => ffi::SWS_CS_ITU709,
                    Matrix::Bt2020 => ffi::SWS_CS_BT2020,
                };
                ffi::sws_setColorspaceDetails(
                    self.scaler,
                    ffi::sws_getCoefficients(matrix),
                    i32::from(colors.full_range),
                    ffi::sws_getCoefficients(ffi::SWS_CS_ITU709),
                    0,
                    0,
                    1 << 16,
                    1 << 16,
                );
            }
            if (fit_width, fit_height) != (out_width, out_height) {
                picture.clear();
            }
            let target = &mut picture.frame;
            // Where the picture goes in each plane of the film's frame.
            let raw = target.as_mut_ptr();
            let mut destination = [ptr::null_mut::<u8>(); 4];
            let mut strides = [0i32; 4];
            for plane in 0..target.planes().min(4) {
                let stride = (*raw).linesize[plane];
                let (x, y) = match (plane, target.format()) {
                    (0, _) => (left, top),
                    // NV12 keeps both chroma samples side by side: two bytes a pixel pair.
                    (_, Pixel::NV12) => (left, top / 2),
                    _ => (left / 2, top / 2),
                };
                let offset = y as usize * stride as usize + x as usize;
                destination[plane] = (*raw).data[plane].add(offset);
                strides[plane] = stride;
            }
            let source = source.as_ptr();
            let scaled = ffi::sws_scale(
                self.scaler,
                (*source).data.as_ptr() as *const *const u8,
                (*source).linesize.as_ptr(),
                0,
                height as i32,
                destination.as_ptr(),
                strides.as_ptr(),
            );
            if scaled < 0 {
                return Err(Error::new("scale picture", ffmpeg::Error::from(scaled)));
            }
        }
        Ok(())
    }
}

impl ClipReader {
    /// Gives `picture` the see-through parts of the frame last drawn into it: a plane as big
    /// as the film's, nothing seen outside where the picture went.
    fn convert_alpha(&mut self, picture: &mut FilmPicture) -> Result<(), Error> {
        let Some([left, top, fit_width, fit_height]) = self.drawn else {
            return Ok(());
        };
        let source = &self.decoded;
        let (width, height) = (source.width(), source.height());
        let source_format = unsafe { (*source.as_ptr()).format };
        let wanted = (source_format, width, height, fit_width, fit_height);
        unsafe {
            if self.alpha_scaler_for != Some(wanted) {
                ffi::sws_freeContext(self.alpha_scaler);
                self.alpha_scaler = ffi::sws_getContext(
                    width as i32,
                    height as i32,
                    std::mem::transmute::<i32, ffi::AVPixelFormat>(source_format),
                    fit_width as i32,
                    fit_height as i32,
                    Pixel::YUVA420P.into(),
                    (scaling::Flags::BICUBIC | scaling::Flags::ACCURATE_RND).bits(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    ptr::null(),
                );
                if self.alpha_scaler.is_null() {
                    self.alpha_scaler_for = None;
                    return Err(Error("cannot scale the clip's see-through parts".to_string()));
                }
                self.alpha_scaler_for = Some(wanted);
                self.alpha_frame = frame::Video::new(Pixel::YUVA420P, fit_width, fit_height);
            }
            let made = self.alpha_frame.as_mut_ptr();
            let source = source.as_ptr();
            let scaled = ffi::sws_scale(
                self.alpha_scaler,
                (*source).data.as_ptr() as *const *const u8,
                (*source).linesize.as_ptr(),
                0,
                height as i32,
                (*made).data.as_ptr(),
                (*made).linesize.as_ptr(),
            );
            if scaled < 0 {
                return Err(Error::new("scale see-through parts", ffmpeg::Error::from(scaled)));
            }
        }
        let (out_width, out_height) = (picture.frame.width() as usize, picture.frame.height() as usize);
        let mut alpha = vec![0u8; out_width * out_height];
        let stride = self.alpha_frame.stride(3);
        let plane = self.alpha_frame.data(3);
        for row in 0..fit_height as usize {
            let to = (top as usize + row) * out_width + left as usize;
            alpha[to..to + fit_width as usize].copy_from_slice(&plane[row * stride..][..fit_width as usize]);
        }
        picture.alpha = Some(alpha);
        Ok(())
    }
}

impl Drop for ClipReader {
    fn drop(&mut self) {
        unsafe {
            ffi::sws_freeContext(self.scaler);
            ffi::sws_freeContext(self.alpha_scaler);
        }
    }
}

/// The largest even size with the source's shape that fits inside the film's.
pub fn fit(width: u32, height: u32, out_width: u32, out_height: u32) -> (u32, u32) {
    let (width, height) = (u64::from(width.max(1)), u64::from(height.max(1)));
    let (out_width, out_height) = (u64::from(out_width), u64::from(out_height));
    let (fit_width, fit_height) = if width * out_height > height * out_width {
        (out_width, height * out_width / width)
    } else {
        (width * out_height / height, out_height)
    };
    ((fit_width as u32 & !1).max(2), (fit_height as u32 & !1).max(2))
}

/// An MP4 file being written: H.264 pictures and AAC sound.
pub struct FilmWriter {
    output: format::context::Output,
    video: encoder::Video,
    video_stream: usize,
    video_time_base: ffmpeg::Rational,
    audio: encoder::Audio,
    audio_stream: usize,
    audio_time_base: ffmpeg::Rational,
    /// Sound waiting to fill the encoder's next frame, interleaved.
    audio_pending: Vec<f32>,
    audio_samples: usize,
    audio_written: i64,
    audio_frame: frame::Audio,
    picture: FilmPicture,
    /// The video encoder in use.
    pub encoder: &'static str,
}

impl FilmWriter {
    /// Starts writing `path`.
    pub fn create(path: &Path, film: FilmFormat) -> Result<Self, Error> {
        init();
        let mut output = format::output_as(path, "mp4")
            .map_err(|error| Error::new("create film file", error))?;
        let global_header = output
            .format()
            .flags()
            .contains(format::Flags::GLOBAL_HEADER);

        let (rate_num, rate_den) = (film.rate.0.max(1) as i32, film.rate.1.max(1) as i32);
        let video_time_base = ffmpeg::Rational::new(rate_den, rate_num);
        let mut tried = Vec::new();
        let mut opened = None;
        let forced = std::env::var(ENCODER_VARIABLE).ok();
        let names = VIDEO_ENCODERS
            .iter()
            .filter(|name| forced.as_deref().is_none_or(|forced| forced == **name));
        for name in names {
            let Some(codec) = encoder::find_by_name(name) else {
                continue;
            };
            match open_video(codec, film, video_time_base, global_header) {
                Ok((video, format)) => {
                    opened = Some((*name, codec, video, format));
                    break;
                }
                Err(error) => tried.push(format!("{name}: {error}")),
            }
        }
        let Some((name, codec, video, format)) = opened else {
            return Err(Error(format!("no video encoder works ({})", tried.join("; "))));
        };
        let video_stream = {
            let mut stream = output
                .add_stream(codec)
                .map_err(|error| Error::new("add video", error))?;
            stream.set_parameters(&video);
            stream.set_time_base(video_time_base);
            stream.index()
        };

        let audio_codec = encoder::find(codec::Id::AAC)
            .ok_or_else(|| Error("no AAC encoder".to_string()))?;
        let audio = open_audio(audio_codec, film.sample_rate, global_header)?;
        let audio_time_base = ffmpeg::Rational::new(1, film.sample_rate as i32);
        let audio_stream = {
            let mut stream = output
                .add_stream(audio_codec)
                .map_err(|error| Error::new("add sound", error))?;
            stream.set_parameters(&audio);
            stream.set_time_base(audio_time_base);
            stream.index()
        };
        let audio_samples = match audio.frame_size() {
            0 => 1024,
            size => size as usize,
        };
        let audio_frame = audio_frame(audio_samples, film.sample_rate)?;

        let mut options = Dictionary::new();
        // The index goes at the front, so the film plays as soon as it starts loading.
        options.set("movflags", "+faststart");
        output
            .write_header_with(options)
            .map_err(|error| Error::new("write film header", error))?;
        Ok(Self {
            output,
            video,
            video_stream,
            video_time_base,
            audio,
            audio_stream,
            audio_time_base,
            audio_pending: Vec::new(),
            audio_samples,
            audio_written: 0,
            audio_frame,
            picture: FilmPicture::new(format, film.width, film.height),
            encoder: name,
        })
    }

    /// The picture the next frame is drawn into.
    pub fn picture(&mut self) -> &mut FilmPicture {
        &mut self.picture
    }

    /// A picture of the film's size and format, to draw a layer in before it is laid over the
    /// film's own (see [`FilmPicture::lay_over`]).
    pub fn spare_picture(&self) -> FilmPicture {
        let frame = &self.picture.frame;
        FilmPicture::new(frame.format(), frame.width(), frame.height())
    }

    /// Puts `picture`, one of [`spare_picture`](Self::spare_picture)'s, in the place of the
    /// film's own, which is given back to be drawn into again.
    pub fn swap_picture(&mut self, picture: &mut FilmPicture) -> Result<(), Error> {
        std::mem::swap(&mut self.picture, picture);
        // An encoder may still be reading it: then it is given back with memory of its own.
        let result = unsafe { ffi::av_frame_make_writable(picture.frame.as_mut_ptr()) };
        if result < 0 {
            return Err(Error::new("make picture", ffmpeg::Error::from(result)));
        }
        Ok(())
    }

    /// Encodes the picture as frame `index` of the film.
    pub fn write_picture(&mut self, index: i64) -> Result<(), Error> {
        self.picture.frame.set_pts(Some(index));
        self.video
            .send_frame(&self.picture.frame)
            .map_err(|error| Error::new("encode picture", error))?;
        self.write_video_packets()
    }

    /// Adds sound, interleaved with [`CHANNELS`] values per sample.
    pub fn write_sound(&mut self, samples: &[f32]) -> Result<(), Error> {
        self.audio_pending.extend_from_slice(samples);
        while self.audio_pending.len() >= self.audio_samples * CHANNELS {
            self.encode_sound_frame(self.audio_samples)?;
        }
        Ok(())
    }

    /// Writes what is still held back and closes the file.
    pub fn finish(mut self) -> Result<(), Error> {
        let left = self.audio_pending.len() / CHANNELS;
        if left > 0 {
            self.encode_sound_frame(left)?;
        }
        self.video
            .send_eof()
            .map_err(|error| Error::new("finish pictures", error))?;
        self.write_video_packets()?;
        self.audio
            .send_eof()
            .map_err(|error| Error::new("finish sound", error))?;
        self.write_audio_packets()?;
        self.output
            .write_trailer()
            .map_err(|error| Error::new("finish film file", error))
    }

    fn encode_sound_frame(&mut self, samples: usize) -> Result<(), Error> {
        unsafe {
            let frame = self.audio_frame.as_mut_ptr();
            (*frame).nb_samples = samples as i32;
            // The encoder wants each channel on its own.
            for channel in 0..CHANNELS {
                let plane = (*frame).extended_data.add(channel).read() as *mut f32;
                for sample in 0..samples {
                    *plane.add(sample) = self.audio_pending[sample * CHANNELS + channel];
                }
            }
            (*frame).pts = self.audio_written;
        }
        self.audio_pending.drain(..samples * CHANNELS);
        self.audio_written += samples as i64;
        self.audio
            .send_frame(&self.audio_frame)
            .map_err(|error| Error::new("encode sound", error))?;
        self.write_audio_packets()
    }

    fn write_video_packets(&mut self) -> Result<(), Error> {
        let mut packet = Packet::empty();
        while self.video.receive_packet(&mut packet).is_ok() {
            // Some encoders leave it out, and the last frame would then last no time at all:
            // the file would end before it.
            if packet.duration() <= 0 {
                packet.set_duration(1);
            }
            let stream = self.output.stream(self.video_stream).expect("video stream");
            packet.rescale_ts(self.video_time_base, stream.time_base());
            packet.set_stream(self.video_stream);
            packet
                .write_interleaved(&mut self.output)
                .map_err(|error| Error::new("write picture", error))?;
        }
        Ok(())
    }

    fn write_audio_packets(&mut self) -> Result<(), Error> {
        let mut packet = Packet::empty();
        while self.audio.receive_packet(&mut packet).is_ok() {
            let stream = self.output.stream(self.audio_stream).expect("sound stream");
            packet.rescale_ts(self.audio_time_base, stream.time_base());
            packet.set_stream(self.audio_stream);
            packet
                .write_interleaved(&mut self.output)
                .map_err(|error| Error::new("write sound", error))?;
        }
        Ok(())
    }
}

/// Opens a video encoder for the film, in NV12 when it takes that and planar YUV otherwise.
fn open_video(
    codec: ffmpeg::Codec,
    film: FilmFormat,
    time_base: ffmpeg::Rational,
    global_header: bool,
) -> Result<(encoder::Video, Pixel), Error> {
    let takes = |format: Pixel| {
        codec
            .video()
            .ok()
            .and_then(|video| video.formats())
            .is_none_or(|mut formats| formats.any(|offered| offered == format))
    };
    let format = if takes(Pixel::NV12) {
        Pixel::NV12
    } else {
        Pixel::YUV420P
    };
    let mut video = codec::Context::new_with_codec(codec)
        .encoder()
        .video()
        .map_err(|error| Error::new("set up video encoder", error))?;
    video.set_width(film.width);
    video.set_height(film.height);
    video.set_format(format);
    video.set_time_base(time_base);
    video.set_frame_rate(Some(ffmpeg::Rational::new(film.rate.0 as i32, film.rate.1 as i32)));
    let fps = f64::from(film.rate.0) / f64::from(film.rate.1.max(1));
    video.set_bit_rate(film.bit_rate);
    video.set_max_bit_rate(film.bit_rate * 3 / 2);
    // A keyframe every two seconds, so the film can be scrubbed.
    video.set_gop((fps * 2.0).round().max(1.0) as u32);
    if global_header {
        video.set_flags(codec::Flags::GLOBAL_HEADER);
    }
    unsafe {
        let context = video.as_mut_ptr();
        (*context).color_primaries = ffi::AVColorPrimaries::AVCOL_PRI_BT709;
        (*context).color_trc = ffi::AVColorTransferCharacteristic::AVCOL_TRC_BT709;
        (*context).colorspace = ffi::AVColorSpace::AVCOL_SPC_BT709;
        (*context).color_range = ffi::AVColorRange::AVCOL_RANGE_MPEG;
    }
    let mut options = Dictionary::new();
    match codec.name() {
        "h264_amf" => {
            options.set("usage", "transcoding");
            options.set("quality", "quality");
            options.set("rc", "vbr_peak");
        }
        "h264_mf" => options.set("hw_encoding", "1"),
        _ => {}
    }
    let opened = video
        .open_as_with(codec, options)
        .map_err(|error| Error::new("open video encoder", error))?;
    Ok((opened, format))
}

fn open_audio(
    codec: ffmpeg::Codec,
    sample_rate: u32,
    global_header: bool,
) -> Result<encoder::Audio, Error> {
    let mut audio = codec::Context::new_with_codec(codec)
        .encoder()
        .audio()
        .map_err(|error| Error::new("set up sound encoder", error))?;
    audio.set_rate(sample_rate as i32);
    audio.set_format(format::Sample::F32(format::sample::Type::Planar));
    audio.set_bit_rate(AUDIO_BIT_RATE);
    audio.set_time_base(ffmpeg::Rational::new(1, sample_rate as i32));
    if global_header {
        audio.set_flags(codec::Flags::GLOBAL_HEADER);
    }
    unsafe {
        let context = audio.as_mut_ptr();
        ffi::av_channel_layout_uninit(&mut (*context).ch_layout);
        ffi::av_channel_layout_default(&mut (*context).ch_layout, CHANNELS as i32);
    }
    audio
        .open_as(codec)
        .map_err(|error| Error::new("open sound encoder", error))
}

/// A frame of planar float stereo sound with room for `samples` samples.
fn audio_frame(samples: usize, sample_rate: u32) -> Result<frame::Audio, Error> {
    let mut frame = frame::Audio::empty();
    unsafe {
        let raw = frame.as_mut_ptr();
        (*raw).format = ffi::AVSampleFormat::AV_SAMPLE_FMT_FLTP as i32;
        (*raw).nb_samples = samples as i32;
        (*raw).sample_rate = sample_rate as i32;
        ffi::av_channel_layout_default(&mut (*raw).ch_layout, CHANNELS as i32);
        let result = ffi::av_frame_get_buffer(raw, 0);
        if result < 0 {
            return Err(Error::new("make sound frame", ffmpeg::Error::from(result)));
        }
    }
    Ok(frame)
}

/// A colour (red, green and blue, 0 to 1) as films keep it: BT.709 luma and chroma, in the
/// limited range, 0 to 255.
fn yuv_of([red, green, blue]: [f32; 3]) -> [f32; 3] {
    let luma = 0.2126 * red + 0.7152 * green + 0.0722 * blue;
    [
        f32::from(BLACK_LUMA) + 219.0 * luma,
        f32::from(BLACK_CHROMA) + 112.0 * (blue - luma) / (1.0 - 0.0722),
        f32::from(BLACK_CHROMA) + 112.0 * (red - luma) / (1.0 - 0.2126),
    ]
}

#[cfg(test)]
mod tests {
    use super::{FilmPicture, Pixel, fit};

    /// An NV12 picture of noise, with every value of luma and chroma in it somewhere.
    fn noise(width: u32, height: u32, mut seed: u32) -> FilmPicture {
        let mut picture = FilmPicture::new(Pixel::NV12, width, height);
        for plane in 0..2 {
            for value in picture.frame.data_mut(plane) {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                *value = (seed >> 24) as u8;
            }
        }
        picture
    }

    /// Its samples row by row, without what pads the rows.
    fn samples(picture: &FilmPicture) -> Vec<u8> {
        let (width, height) = (picture.frame.width() as usize, picture.frame.height() as usize);
        [(0, height), (1, height / 2)]
            .into_iter()
            .flat_map(|(plane, rows)| (0..rows).map(move |row| (plane, row)))
            .flat_map(|(plane, row)| picture.frame.data(plane)[row * picture.frame.stride(plane)..][..width].to_vec())
            .collect()
    }

    #[test]
    fn colour_looked_up_is_the_colour_worked_out() {
        let color = |y: f32, cb: f32, cr: f32| (y * y * 1.1 - 0.03 * cr, cb * 0.9 + 0.04 * y, 0.5 + (cr - 0.5) * (1.4 - y));
        let table = FilmPicture::luma_table(&color);
        // The whole picture, and a part of it with bars round it.
        for area in [[0, 0, 640, 360], [80, 20, 480, 320]] {
            let mut worked_out = noise(640, 360, 7);
            let mut looked_up = noise(640, 360, 7);
            worked_out.adjust(area, 0.0, None, &color, &|_, _| 1.0);
            assert!(looked_up.recolor(area, &table, &color));
            assert!(samples(&worked_out) == samples(&looked_up), "{area:?}");
        }
        assert!(!FilmPicture::blank(64, 64).recolor([0, 0, 64, 64], &table, &color));
    }

    #[test]
    fn an_unmoved_picture_copied_is_the_picture_laid_over() {
        let (area, corners) = ([0, 0, 640, 360], [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
        let layer = noise(640, 360, 3);
        let (mut copied, mut laid) = (noise(640, 360, 9), noise(640, 360, 9));
        copied.lay_over(&layer, area, corners, 1.0, None, None);
        // A mask that hides nothing takes the long way round.
        laid.lay_over(&layer, area, corners, 1.0, Some(&|_, _| 1.0), None);
        assert!(samples(&copied) == samples(&layer));
        assert!(samples(&laid) == samples(&layer));
    }

    #[test]
    fn clips_fit_the_film_whole_and_centred_sizes_stay_even() {
        // The same shape fills it, larger or smaller.
        assert_eq!(fit(2560, 1440, 1280, 720), (1280, 720));
        assert_eq!(fit(640, 360, 1280, 720), (1280, 720));
        // Taller and wider shapes leave bars at the sides or above and below.
        assert_eq!(fit(1440, 1080, 1280, 720), (960, 720));
        assert_eq!(fit(1080, 1920, 1280, 720), (404, 720));
        assert_eq!(fit(2560, 1080, 1920, 1080), (1920, 810));
        assert_eq!(fit(1001, 999, 640, 480), (480, 480));
    }
}
