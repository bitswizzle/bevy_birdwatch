//! Crops and enlargements of shots, so a few pixels of a frame can be read at a glance.

use std::num::NonZeroU32;

use bevy::math::{URect, UVec2};
use image::{imageops, RgbaImage};

use crate::DriveError;

/// Which part of a shot to keep. Coordinates are pixels of a shot from its top left, the
/// same pixels a pointer action's position names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Crop {
    /// The shot's centre, this many pixels wide and tall, or the whole shot along a side
    /// where it is smaller.
    Centre(UVec2),
    /// This region. It must lie inside the shot.
    Region(URect),
}

impl Crop {
    /// The region `width` by `height` pixels whose top left corner is `x` pixels from the
    /// left and `y` from the top.
    pub fn region(x: u32, y: u32, width: u32, height: u32) -> Self {
        Self::Region(URect::new(x, y, x.saturating_add(width), y.saturating_add(height)))
    }
}

/// How [`Driver::save_shot`](crate::Driver::save_shot) and
/// [`Driver::save_burst`](crate::Driver::save_burst) frame each shot: cropped first, then
/// enlarged. The default keeps the whole shot at its size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ShotOptions {
    /// The part of the shot to keep, or `None` for all of it.
    pub crop: Option<Crop>,
    /// How many times to enlarge what is kept, each pixel becoming a `scale` by `scale`
    /// block, so pixel art stays crisp. The enlarged image may be at most 16384 pixels on
    /// a side.
    pub scale: NonZeroU32,
    /// Whether to take a shot of a frame that drew without some render pipeline, rather
    /// than fail with [`DriveError::Undrawn`]. Such a shot misses what those pipelines
    /// draw, and logs a warning.
    pub undrawn: bool,
}

impl Default for ShotOptions {
    fn default() -> Self {
        Self { crop: None, scale: NonZeroU32::MIN, undrawn: false }
    }
}

impl ShotOptions {
    /// These options, keeping only `crop`.
    pub fn crop(mut self, crop: Crop) -> Self {
        self.crop = Some(crop);
        self
    }

    /// These options, enlarging `scale` times. Panics when `scale` is zero.
    pub fn scale(mut self, scale: u32) -> Self {
        self.scale = NonZeroU32::new(scale).expect("a shot is enlarged at least once");
        self
    }

    /// These options, taking a shot of a frame that drew without some render pipeline
    /// rather than failing with [`DriveError::Undrawn`], such as to see what a broken
    /// shader leaves out.
    pub fn undrawn(mut self) -> Self {
        self.undrawn = true;
        self
    }

    /// The options as the report lists them after a call's other arguments, such as
    /// `, crop 310,495,100x170, scale 3`, or nothing for the defaults.
    pub(crate) fn describe(&self) -> String {
        let mut text = match self.crop {
            Some(Crop::Centre(size)) => format!(", crop {}x{}", size.x, size.y),
            Some(Crop::Region(region)) => format!(", crop {},{},{}x{}", region.min.x, region.min.y, region.width(), region.height()),
            None => String::new(),
        };
        if self.scale.get() > 1 { text.push_str(&format!(", scale {}", self.scale)); }
        if self.undrawn { text.push_str(", undrawn"); }
        text
    }

    /// `shot` cropped and enlarged as these options say. Fails when a region crop is empty
    /// or reaches past the shot, when a centre crop is empty, and when the enlarged image
    /// would exceed [`MAX_SIDE`] on a side.
    pub(crate) fn apply(&self, shot: RgbaImage) -> Result<RgbaImage, DriveError> {
        let size = UVec2::new(shot.width(), shot.height());
        let region = match self.crop {
            None => URect::from_corners(UVec2::ZERO, size),
            Some(Crop::Centre(wanted)) => {
                let kept = wanted.min(size);
                URect::from_corners((size - kept) / 2, (size - kept) / 2 + kept)
            }
            Some(Crop::Region(region)) => region,
        };
        if region.is_empty() || region.max.x > size.x || region.max.y > size.y {
            return Err(DriveError::BadCrop { region, shot: size });
        }
        let kept = if region.size() == size { shot } else { imageops::crop_imm(&shot, region.min.x, region.min.y, region.width(), region.height()).to_image() };
        enlarge(kept, self.scale.get())
    }
}

/// The most pixels an enlarged shot may have on a side. It bounds the image at 1 GiB of
/// RGBA, so a mistyped scale fails instead of overflowing or exhausting memory in the
/// served game.
pub(crate) const MAX_SIDE: u32 = 16384;

/// `image` with each pixel made a `scale` by `scale` block, or an error when either side
/// would exceed [`MAX_SIDE`]. The blocks are copied by hand rather than through
/// `imageops::resize`, so that their exact size, which #74 pins, does not rest on how its
/// nearest filter rounds.
fn enlarge(image: RgbaImage, scale: u32) -> Result<RgbaImage, DriveError> {
    if scale == 1 { return Ok(image); }
    let side = |length: u32| length.checked_mul(scale).filter(|&side| side <= MAX_SIDE);
    let (Some(width), Some(height)) = (side(image.width()), side(image.height())) else {
        return Err(DriveError::ScaleTooLarge { size: UVec2::new(image.width(), image.height()), scale });
    };
    Ok(RgbaImage::from_fn(width, height, |x, y| *image.get_pixel(x / scale, y / scale)))
}

#[cfg(test)]
mod tests {
    use image::Rgba;

    use super::*;

    /// A 6 by 4 shot whose every pixel is distinct, red counting columns and green rows.
    fn shot() -> RgbaImage {
        RgbaImage::from_fn(6, 4, |x, y| Rgba([x as u8, y as u8, 0, 255]))
    }

    /// Pins #74: a region crop keeps that region, and a scale makes each of its pixels a
    /// block of that size.
    #[test]
    fn a_region_is_cropped_then_enlarged() {
        let framed = ShotOptions::default().crop(Crop::region(1, 2, 3, 2)).scale(3).apply(shot()).unwrap();
        assert_eq!(framed.dimensions(), (9, 6));
        for (x, y, pixel) in framed.enumerate_pixels() {
            assert_eq!(pixel.0[..2], [(1 + x / 3) as u8, (2 + y / 3) as u8], "pixel {x},{y}");
        }
    }

    /// Pins the centre crop bursts had before #74: it keeps the centre, and the whole
    /// shot along a side where it asks for more.
    #[test]
    fn a_centre_crop_keeps_the_centre() {
        let framed = ShotOptions::default().crop(Crop::Centre(UVec2::new(2, 10))).apply(shot()).unwrap();
        assert_eq!(framed.dimensions(), (2, 4));
        assert_eq!(framed.get_pixel(0, 0).0[..2], [2, 0]);
    }

    /// Pins #74: a region that reaches past the shot, or holds no pixel, fails instead of
    /// being clamped.
    #[test]
    fn a_region_past_the_shot_fails() {
        for crop in [Crop::region(4, 0, 3, 2), Crop::region(0, 3, 1, 2), Crop::region(1, 1, 0, 2), Crop::Centre(UVec2::new(0, 2))] {
            let error = ShotOptions::default().crop(crop).apply(shot()).unwrap_err();
            assert!(matches!(error, DriveError::BadCrop { shot, .. } if shot == UVec2::new(6, 4)), "{crop:?}: {error}");
        }
        assert_eq!(
            ShotOptions::default().crop(Crop::region(4, 0, 3, 2)).apply(shot()).unwrap_err().to_string(),
            "the crop 4,0,3x2 reaches past the 6x4 shot"
        );
    }

    /// Pins a review finding on #74: a scale that would make the image wider or taller
    /// than the limit fails instead of overflowing or allocating without bound.
    #[test]
    fn a_scale_past_the_limit_fails() {
        let error = ShotOptions::default().crop(Crop::region(0, 0, 2, 2)).scale(2_147_483_649).apply(shot()).unwrap_err();
        assert_eq!(error.to_string(), "enlarging the 2x2 shot 2147483649 times would make it larger than 16384 pixels on a side");
        let largest = ShotOptions::default().crop(Crop::region(0, 0, 2, 1)).scale(8192).apply(shot()).unwrap();
        assert_eq!(largest.dimensions(), (16384, 8192));
    }

    /// The defaults keep the shot as it is, and the report lists only what differs from
    /// them.
    #[test]
    fn the_defaults_keep_the_shot() {
        assert_eq!(ShotOptions::default().apply(shot()).unwrap(), shot());
        assert_eq!(ShotOptions::default().describe(), "");
        assert_eq!(ShotOptions::default().crop(Crop::region(310, 495, 100, 170)).scale(3).describe(), ", crop 310,495,100x170, scale 3");
        assert_eq!(ShotOptions::default().crop(Crop::Centre(UVec2::new(640, 360))).describe(), ", crop 640x360");
    }
}
