//! Pictures converted to another size and format, on several threads.

use std::ptr;

use ffmpeg::ffi;
use ffmpeg::software::scaling;
use ffmpeg_next as ffmpeg;

use crate::spread::threads;
use crate::{Colors, Error, Matrix};

/// From a format and size to another format and size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Change {
    pub from: (i32, u32, u32),
    pub to: (i32, u32, u32),
}

pub(crate) struct Resizer {
    context: *mut ffi::SwsContext,
    made_for: Option<Change>,
}

// Only used by the one that owns it, on one thread at a time.
unsafe impl Send for Resizer {}

impl Resizer {
    pub fn new() -> Self {
        Self { context: ptr::null_mut(), made_for: None }
    }

    /// Gets ready for `change`. Pictures in `colors` come out in BT.709 and limited range, as
    /// films are; without, values stay what they are.
    fn prepare(&mut self, change: Change, colors: Option<Colors>) -> Result<(), Error> {
        if self.made_for == Some(change) {
            return Ok(());
        }
        self.made_for = None;
        unsafe {
            ffi::sws_free_context(&mut self.context);
            self.context = ffi::sws_alloc_context();
            if self.context.is_null() {
                return Err(Error("cannot scale the clip's pictures".to_string()));
            }
            let context = &mut *self.context;
            (context.src_format, context.src_w, context.src_h) =
                (change.from.0, change.from.1 as i32, change.from.2 as i32);
            (context.dst_format, context.dst_w, context.dst_h) =
                (change.to.0, change.to.1 as i32, change.to.2 as i32);
            context.flags = (scaling::Flags::BICUBIC | scaling::Flags::ACCURATE_RND).bits() as _;
            context.threads = threads() as i32;
            let ready = ffi::sws_init_context(self.context, ptr::null_mut(), ptr::null_mut());
            if ready < 0 {
                return Err(Error::new("scale the clip's pictures", ffmpeg::Error::from(ready)));
            }
            if let Some(colors) = colors {
                let matrix = match colors.matrix {
                    Matrix::Bt601 => ffi::SWS_CS_ITU601,
                    Matrix::Bt709 => ffi::SWS_CS_ITU709,
                    Matrix::Bt2020 => ffi::SWS_CS_BT2020,
                };
                ffi::sws_setColorspaceDetails(
                    self.context,
                    ffi::sws_getCoefficients(matrix),
                    i32::from(colors.full_range),
                    ffi::sws_getCoefficients(ffi::SWS_CS_ITU709),
                    0,
                    0,
                    1 << 16,
                    1 << 16,
                );
            }
        }
        self.made_for = Some(change);
        Ok(())
    }

    /// Converts `source` into the part of `target` that starts `offsets` bytes into each plane.
    ///
    /// # Safety
    ///
    /// Both frames hold pictures, `target` in memory of its own counted by FFmpeg, and the part
    /// is within it.
    pub unsafe fn run(
        &mut self,
        change: Change,
        colors: Option<Colors>,
        source: *const ffi::AVFrame,
        target: *const ffi::AVFrame,
        offsets: [usize; 4],
    ) -> Result<(), Error> {
        self.prepare(change, colors)?;
        unsafe {
            // A frame that is that part alone.
            let mut part = ffi::av_frame_alloc();
            if part.is_null() {
                return Err(Error("no memory for a picture".to_string()));
            }
            ((*part).format, (*part).width, (*part).height) =
                (change.to.0, change.to.1 as i32, change.to.2 as i32);
            for plane in 0..4 {
                if !(*target).data[plane].is_null() {
                    (*part).data[plane] = (*target).data[plane].add(offsets[plane]);
                    (*part).linesize[plane] = (*target).linesize[plane];
                }
                if !(*target).buf[plane].is_null() {
                    (*part).buf[plane] = ffi::av_buffer_ref((*target).buf[plane]);
                }
            }
            let scaled = ffi::sws_scale_frame(self.context, part, source);
            ffi::av_frame_free(&mut part);
            if scaled < 0 {
                return Err(Error::new("scale picture", ffmpeg::Error::from(scaled)));
            }
        }
        Ok(())
    }
}

impl Drop for Resizer {
    fn drop(&mut self) {
        unsafe { ffi::sws_free_context(&mut self.context) };
    }
}
