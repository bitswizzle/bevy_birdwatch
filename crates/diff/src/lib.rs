//! Which pixels differ between two shots: how many, the box around them, and an image
//! with them marked. Also the colours of a region of one shot: their mean, spread, and
//! range per channel.
//!
//! Both shots of a diff come from the same renderer, usually from one run, so the
//! comparison is per pixel and per channel rather than perceptual. Perceptual crates such
//! as `pixelmatch` or `image-compare` answer whether two renders from different machines
//! look alike, and give no count or box (#74).

use std::fmt;

use image::Rgba;
/// The `image` release this crate's shots are, so a caller can load PNGs with the same one.
pub use image;
pub use image::RgbaImage;

/// The colour that marks a differing pixel in [`Diff::marked`].
const MARK: Rgba<u8> = Rgba([255, 0, 255, 255]);

/// How much of a pixel's brightness [`Diff::marked`] keeps, in percent, so that the marks
/// stand out from what the shot shows.
const DIMMED_PERCENT: u32 = 40;

/// What differs between two shots.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Diff {
    /// How many pixels differ.
    pub count: u64,
    /// The smallest box that holds every differing pixel, or `None` when none differs.
    pub bounds: Option<Bounds>,
    /// The second shot as a dimmed grey, with every differing pixel in solid magenta.
    pub marked: RgbaImage,
}

impl Diff {
    /// Whether any pixel differs.
    pub fn differs(&self) -> bool {
        self.count > 0
    }
}

/// A box of pixels from the top left of a shot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    /// Pixels from the left edge.
    pub x: u32,
    /// Pixels from the top edge.
    pub y: u32,
    /// How many pixels wide.
    pub width: u32,
    /// How many pixels tall.
    pub height: u32,
}

/// Shows the box as `X,Y,WxH`, the form the command line's `--crop` takes, so a box a diff
/// prints can be cropped next.
impl fmt::Display for Bounds {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{},{},{}x{}", self.x, self.y, self.width, self.height)
    }
}

/// Two shots of different sizes, which a diff cannot compare.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SizeMismatch {
    /// The first shot's width and height.
    pub a: (u32, u32),
    /// The second shot's width and height.
    pub b: (u32, u32),
}

impl fmt::Display for SizeMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let ((aw, ah), (bw, bh)) = (self.a, self.b);
        write!(f, "the shots are {aw}x{ah} and {bw}x{bh}; a diff compares shots of one size")
    }
}

impl std::error::Error for SizeMismatch {}

/// Compares `a` and `b` pixel by pixel. A pixel differs when any of its RGBA channels
/// differs by more than `tolerance`, so 0 asks for an exact match, and with 2 a channel
/// at 100 matches 102 but not 103.
///
/// Fails when the shots are not the same size.
pub fn compare(a: &RgbaImage, b: &RgbaImage, tolerance: u8) -> Result<Diff, SizeMismatch> {
    if a.dimensions() != b.dimensions() { return Err(SizeMismatch { a: a.dimensions(), b: b.dimensions() }); }
    let mut marked = RgbaImage::new(b.width(), b.height());
    let mut count = 0;
    let (mut min, mut max) = ((u32::MAX, u32::MAX), (0, 0));
    for ((x, y, before), (after, out)) in a.enumerate_pixels().zip(b.pixels().zip(marked.pixels_mut())) {
        let differs = before.0.iter().zip(after.0).any(|(&p, q)| p.abs_diff(q) > tolerance);
        *out = if differs { MARK } else { dimmed(after) };
        if differs {
            count += 1;
            (min, max) = ((min.0.min(x), min.1.min(y)), (max.0.max(x), max.1.max(y)));
        }
    }
    let bounds = (count > 0).then(|| Bounds { x: min.0, y: min.1, width: max.0 - min.0 + 1, height: max.1 - min.1 + 1 });
    Ok(Diff { count, bounds, marked })
}

/// The colours of a set of pixels: their mean and spread per RGBA channel, and the darkest
/// and brightest value each channel takes, so a test can check a region's colour or how
/// strong a texture is without reading every pixel.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct Measure {
    /// How many pixels were measured.
    pub pixels: u64,
    /// Each channel's mean, 0 to 255, in R, G, B, A order.
    pub mean: [f64; 4],
    /// Each channel's population standard deviation, 0 for a flat colour.
    pub spread: [f64; 4],
    /// Each channel's lowest value.
    pub min: [u8; 4],
    /// Each channel's highest value.
    pub max: [u8; 4],
}

/// Measures every pixel of `shot`. Crop it first, such as with
/// [`image::imageops::crop_imm`], to measure a region. Channels are the stored sRGB
/// values, as a PNG of the shot holds them. Returns `None` for an image with no pixel.
pub fn measure(shot: &RgbaImage) -> Option<Measure> {
    let pixels = u64::from(shot.width()) * u64::from(shot.height());
    if pixels == 0 { return None; }
    let (mut sum, mut squares, mut min, mut max) = ([0u64; 4], [0u64; 4], [u8::MAX; 4], [0u8; 4]);
    for pixel in shot.pixels() {
        for (channel, &value) in pixel.0.iter().enumerate() {
            let v = u64::from(value);
            sum[channel] += v;
            squares[channel] += v * v;
            min[channel] = min[channel].min(value);
            max[channel] = max[channel].max(value);
        }
    }
    // Sums of whole numbers stay exact in u64 for any image `image` can hold, so the
    // variance is computed from them once, without a float's running error.
    let n = pixels as f64;
    let mean = sum.map(|s| s as f64 / n);
    let spread = std::array::from_fn(|c| (squares[c] as f64 / n - mean[c] * mean[c]).max(0.0).sqrt());
    Some(Measure { pixels, mean, spread, min, max })
}

/// `pixel` as an opaque grey at [`DIMMED_PERCENT`] of its brightness, weighted as
/// Rec. 601 luma weighs the channels.
fn dimmed(pixel: &Rgba<u8>) -> Rgba<u8> {
    let [r, g, b, _] = pixel.0.map(u32::from);
    let luma = (299 * r + 587 * g + 114 * b) / 1000;
    let grey = u8::try_from(luma * DIMMED_PERCENT / 100).unwrap_or(u8::MAX);
    Rgba([grey, grey, grey, 255])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pins the measure: a flat colour has no spread, a half black, half white shot has a
    /// mean of 127.5 and a spread of 127.5 in each colour channel, and an empty image has
    /// no measure.
    #[test]
    fn a_measure_gives_mean_spread_and_range() {
        let flat = measure(&plain([10, 20, 30, 255])).unwrap();
        assert_eq!((flat.pixels, flat.mean, flat.spread), (1200, [10.0, 20.0, 30.0, 255.0], [0.0; 4]));
        let halves = RgbaImage::from_fn(4, 2, |x, _| if x < 2 { Rgba([0, 0, 0, 255]) } else { Rgba([255, 255, 255, 255]) });
        let both = measure(&halves).unwrap();
        assert_eq!((both.mean, both.spread), ([127.5, 127.5, 127.5, 255.0], [127.5, 127.5, 127.5, 0.0]));
        assert_eq!((both.min, both.max), ([0, 0, 0, 255], [255; 4]));
        assert_eq!(measure(&RgbaImage::new(0, 3)), None);
    }

    /// A 40 by 30 shot of one colour.
    fn plain(colour: [u8; 4]) -> RgbaImage {
        RgbaImage::from_pixel(40, 30, Rgba(colour))
    }

    /// Pins #74: identical shots differ nowhere, and their marked image holds no mark.
    #[test]
    fn identical_shots_differ_nowhere() {
        let found = compare(&plain([10, 20, 30, 255]), &plain([10, 20, 30, 255]), 0).unwrap();
        assert_eq!((found.count, found.bounds, found.differs()), (0, None, false));
        assert!(found.marked.pixels().all(|p| *p != MARK));
    }

    /// Pins #74: pixels changed in one region give that region's box and count, and only
    /// those pixels are marked.
    #[test]
    fn a_changed_region_gives_its_box_and_count() {
        let (before, mut after) = (plain([0, 0, 0, 255]), plain([0, 0, 0, 255]));
        for (x, y) in [(5, 7), (12, 7), (5, 9), (8, 8)] { after.put_pixel(x, y, Rgba([200, 0, 0, 255])); }
        let found = compare(&before, &after, 0).unwrap();
        assert_eq!(found.count, 4);
        assert_eq!(found.bounds, Some(Bounds { x: 5, y: 7, width: 8, height: 3 }));
        assert_eq!(found.bounds.unwrap().to_string(), "5,7,8x3");
        assert_eq!(found.marked.pixels().filter(|p| **p == MARK).count(), 4);
        assert_eq!(*found.marked.get_pixel(12, 7), MARK);
        assert_eq!(*found.marked.get_pixel(0, 0), Rgba([0, 0, 0, 255]));
    }

    /// Pins #74's tolerance: with 2, a channel at 100 matches 102 but not 103, and alpha
    /// counts like any other channel.
    #[test]
    fn tolerance_bounds_each_channel() {
        let base = plain([100, 100, 100, 255]);
        assert_eq!(compare(&base, &plain([102, 98, 100, 253]), 2).unwrap().count, 0);
        assert_eq!(compare(&base, &plain([103, 100, 100, 255]), 2).unwrap().count, 40 * 30);
        assert_eq!(compare(&base, &plain([100, 100, 100, 252]), 2).unwrap().count, 40 * 30);
        assert_eq!(compare(&base, &plain([101, 100, 100, 255]), 0).unwrap().count, 40 * 30);
    }

    /// Pins #74: shots of different sizes fail with both sizes.
    #[test]
    fn shots_of_different_sizes_fail() {
        let error = compare(&plain([0; 4]), &RgbaImage::new(20, 10), 0).unwrap_err();
        assert_eq!(error, SizeMismatch { a: (40, 30), b: (20, 10) });
        assert_eq!(error.to_string(), "the shots are 40x30 and 20x10; a diff compares shots of one size");
    }

    /// The marked image dims what matches to a grey, so marks stand out.
    #[test]
    fn matching_pixels_are_dimmed_to_grey() {
        let found = compare(&plain([255, 255, 255, 255]), &plain([255, 255, 255, 255]), 0).unwrap();
        assert_eq!(*found.marked.get_pixel(0, 0), Rgba([102, 102, 102, 255]));
    }
}
