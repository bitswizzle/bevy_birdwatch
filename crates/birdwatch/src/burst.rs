//! Bursts: shots some steps apart, tiled into one sheet to read at a glance.

use std::path::PathBuf;

use bevy::math::UVec2;
use image::{imageops, Rgba, RgbaImage};

use crate::{error::cannot_write, DriveError, Driver};

/// The space around and between a sheet's tiles, in pixels.
const GUTTER: u32 = 8;

/// A sheet's background, a dark grey that stands apart from a game's black.
const BACKGROUND: Rgba<u8> = Rgba([24, 24, 28, 255]);

impl Driver {
    /// Takes `count` shots `every` steps apart, the first of the frame as it stands, so
    /// the burst steps `(count - 1) × every` frames, and saves them tiled as `<name>.png`
    /// in [`Driver::out`], returning its path. A `name` with an extension keeps it. The
    /// tiles run row by row in a grid as near square as fits them, with an 8-pixel gutter
    /// around and between them. With `crop`, each shot keeps only its centre, that many
    /// pixels wide and tall, or the whole shot where it is smaller.
    ///
    /// Fails as [`Driver::shot`] and [`Driver::step`] do, and when the sheet cannot be
    /// written. Panics when `count` is zero.
    pub fn save_burst(&mut self, name: &str, every: u32, count: u32, crop: Option<UVec2>) -> Result<PathBuf, DriveError> {
        assert!(count > 0, "a burst takes at least one shot");
        self.call(
            || match crop {
                Some(size) => format!("save_burst({name:?}, {every}, {count}, crop {}x{})", size.x, size.y),
                None => format!("save_burst({name:?}, {every}, {count})"),
            },
            |driver| {
                let mut shots = Vec::new();
                for index in 0..count {
                    if index > 0 { driver.step_frames(every)?; }
                    let rgba = crate::shot::rgba(driver.take_shot()?)?;
                    shots.push(match crop { Some(size) => centre(&rgba, size), None => rgba });
                }
                let path = driver.png_path(name);
                tile(&shots).save(&path).map_err(|e| cannot_write(&path, e))?;
                driver.note_files(std::slice::from_ref(&path));
                Ok(path)
            },
        )
    }
}

/// The centre of `shot`, `width` by `height` pixels, or as much of it as there is.
fn centre(shot: &RgbaImage, size: UVec2) -> RgbaImage {
    let (width, height) = (size.x.min(shot.width()), size.y.min(shot.height()));
    imageops::crop_imm(shot, (shot.width() - width) / 2, (shot.height() - height) / 2, width, height).to_image()
}

/// The columns and rows of a grid as near square as fits `count` cells, wider than tall
/// when it cannot be square, which bursts and stitched recordings share.
pub(crate) fn grid(count: usize) -> (usize, usize) {
    let columns = (count as f64).sqrt().ceil().max(1.0) as usize;
    (columns, count.div_ceil(columns))
}

/// `shots`, all one size, tiled row by row as [`Driver::save_burst`] lays them out.
fn tile(shots: &[RgbaImage]) -> RgbaImage {
    let (columns, rows) = grid(shots.len());
    let (columns, rows) = (columns as u32, rows as u32);
    let (width, height) = shots.first().map_or((0, 0), RgbaImage::dimensions);
    let mut sheet = RgbaImage::from_pixel(columns * width + (columns + 1) * GUTTER, rows * height + (rows + 1) * GUTTER, BACKGROUND);
    for (index, shot) in (0..).zip(shots) {
        let (x, y) = (GUTTER + (index % columns) * (width + GUTTER), GUTTER + (index / columns) * (height + GUTTER));
        imageops::replace(&mut sheet, shot, x.into(), y.into());
    }
    sheet
}
