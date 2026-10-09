//! Recordings: the shots of every step between a start and a stop, kept as one animation.
//!
//! Each step of a recording asks for a shot before it updates and keeps it after, so the
//! frame is the one the step rendered. Frames stream to a scratch file in the driver's
//! folder, so a long recording does not grow memory, and become an animated PNG, and
//! with the `av1` feature an MP4, when the recording stops.

use std::{
    fs::File,
    io::{BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

use bevy::{prelude::*, render::render_resource::TextureFormat};

use crate::{error::cannot_write, shot, DriveError, Driver};

/// A file format a recording writes, chosen per driver with
/// [`crate::DriverBuilder::recording_formats`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum RecordingFormat {
    /// `<name>.png`, an animated PNG that keeps every pixel exact and opens in browsers,
    /// but runs to hundreds of MB for some seconds of real game art.
    AnimatedPng,
    /// `<name>.mp4`, AV1 video encoded with `rav1e` and muxed with `muxide`, both pure
    /// Rust: small, but lossy.
    #[cfg(feature = "av1")]
    Mp4,
}

impl RecordingFormat {
    /// The file extension a recording in this format takes.
    fn extension(self) -> &'static str {
        match self {
            Self::AnimatedPng => "png",
            #[cfg(feature = "av1")]
            Self::Mp4 => "mp4",
        }
    }

    /// The formats a driver records in unless told otherwise: the animated PNG, which keeps
    /// exact pixels for checks against shots, and with the `av1` feature the MP4 too.
    pub(crate) fn defaults() -> Vec<Self> {
        vec![
            Self::AnimatedPng,
            #[cfg(feature = "av1")]
            Self::Mp4,
        ]
    }
}

/// The width, in pixels, of the line between the views of a stitched recording.
const DIVIDER: usize = 2;

/// The colour of that line, a grey that stands apart from black letterboxing.
const DIVIDER_RGBA: [u8; 4] = [96, 96, 96, 255];

/// How many pixels square each font pixel of a view's label is, so its 8-pixel glyphs
/// read at 16.
const LABEL_SCALE: usize = 2;

/// The space around a label inside its bar, in pixels: once above and below, twice to
/// the left.
const LABEL_PADDING: usize = 4;

/// A recording in progress.
pub(crate) struct Recording {
    name: String,
    writer: BufWriter<File>,
    frames: Frames,
}

/// The frames a recording has kept: RGBA pixels of one size, one frame after another, in
/// a scratch file.
pub(crate) struct Frames {
    path: PathBuf,
    /// The frame size, set by the first frame. The offscreen image keeps the size the
    /// window had at startup, so every frame has it.
    size: Option<(u32, u32)>,
    count: u32,
}

impl Driver {
    /// Starts recording as `name`: every step from now until [`Driver::stop_recording`]
    /// keeps a shot of the frame it rendered, and each step can then also fail as
    /// [`Driver::shot`] does. A frame that rendered while a render pipeline it needed was
    /// compiling is shot again once the pipeline is ready. Frames that render before the
    /// game's shaders have loaded show what the game shows then, often nothing.
    ///
    /// Fails while a recording runs, on an app without Bevy's renderer or not built with
    /// [`crate::headless`], and when the scratch file cannot be created in
    /// [`Driver::out`].
    pub fn start_recording(&mut self, name: &str) -> Result<&mut Self, DriveError> {
        self.call(|| format!("start_recording({name:?})"), |driver| {
            if driver.recording.is_some() { return Err(DriveError::AlreadyRecording); }
            shot::check_renderer(&driver.app)?;
            let path = driver.out().join(format!(".{name}.frames"));
            let file = File::create(&path).map_err(|e| DriveError::Io(format!("cannot create {}: {e}", path.display())))?;
            driver.recording = Some(Recording { name: name.to_string(), writer: BufWriter::new(file), frames: Frames { path, size: None, count: 0 } });
            Ok(())
        })?;
        Ok(self)
    }

    /// Stops the recording and writes it to [`Driver::out`] in the driver's
    /// [`RecordingFormat`]s, each playing one frame per frame time: by default
    /// `<name>.png`, an animated PNG, and with the `av1` feature `<name>.mp4`, AV1 video.
    /// A shot saved under the same name shares the PNG's path, and whichever is written
    /// last wins. Returns the written paths, none when no step
    /// ran, since there is then no frame to write.
    ///
    /// Fails when no recording runs, or when a file cannot be written. The recording ends
    /// either way, and a failed write can leave its scratch file, `.<name>.frames`, behind.
    pub fn stop_recording(&mut self) -> Result<Vec<PathBuf>, DriveError> {
        self.call(|| "stop_recording()".into(), |driver| {
            let recording = driver.recording.take().ok_or(DriveError::NotRecording)?;
            let files = recording.finish(driver.out(), driver.frame_time, &driver.recording_formats)?;
            driver.note_files(&files);
            Ok(files)
        })
    }

    /// Keeps the frame a recording step rendered, from the shot `requested` before it.
    pub(crate) fn keep_frame(&mut self, requested: Entity) -> Result<(), DriveError> {
        let mut frame = shot::receive(&mut self.app, requested)?;
        if shot::frame_incomplete(&self.app) { frame = shot::retake(&mut self.app)?; }
        let Some(recording) = self.recording.as_mut() else { return Ok(()) };
        recording.push(&frame)
    }

    /// Writes a recording still running when the driver drops, so the run's frames are
    /// not lost, and lists its files in the report.
    pub(crate) fn finish_recording_on_drop(&mut self) {
        let Some(recording) = self.recording.take() else { return };
        match recording.finish(self.out(), self.frame_time, &self.recording_formats) {
            Ok(files) => self.note_files(&files),
            Err(e) => warn!("cannot write the recording: {e}"),
        }
    }
}

impl Recording {
    fn push(&mut self, frame: &Image) -> Result<(), DriveError> {
        let size = (frame.width(), frame.height());
        assert_eq!(*self.frames.size.get_or_insert(size), size, "the offscreen image changed size during recording {:?}", self.name);
        // The offscreen image is RGBA8, so its bytes go out as they are. Anything else
        // converts.
        let converted;
        let rgba: &[u8] = match (frame.texture_descriptor.format, frame.data.as_deref()) {
            (TextureFormat::Rgba8UnormSrgb | TextureFormat::Rgba8Unorm, Some(data)) => data,
            _ => {
                converted = frame.clone().try_into_dynamic().map_err(|e| DriveError::Io(format!("cannot convert a recorded frame: {e}")))?.to_rgba8();
                converted.as_raw()
            }
        };
        self.writer.write_all(rgba).map_err(|e| cannot_write(&self.frames.path, e))?;
        self.frames.count += 1;
        Ok(())
    }

    /// Writes the recording's files into `out` in `formats`, removes the scratch file, and
    /// returns the paths written.
    fn finish(self, out: &Path, frame_time: Duration, formats: &[RecordingFormat]) -> Result<Vec<PathBuf>, DriveError> {
        let name = self.name.clone();
        let frames = self.into_frames()?;
        let files = write_formats(&frames, &name, out, frame_time, formats)?;
        // A scratch file left behind costs disk space in the target directory only, and
        // the recording's own files are already written, so its removal may fail.
        std::fs::remove_file(&frames.path).ok();
        Ok(files)
    }

    /// Ends the recording and returns its frames, still in their scratch file, for a
    /// lockstep to stitch.
    pub(crate) fn into_frames(self) -> Result<Frames, DriveError> {
        let Self { writer, frames, .. } = self;
        drop(writer.into_inner().map_err(|e| cannot_write(&frames.path, e))?);
        Ok(frames)
    }

    /// Ends the recording without writing it, removing its scratch file.
    pub(crate) fn discard(self) {
        if let Ok(frames) = self.into_frames() { std::fs::remove_file(frames.path).ok(); }
    }
}

/// Writes `frames` into `out` as `name` in each of `formats`, none when there is no frame.
fn write_formats(frames: &Frames, name: &str, out: &Path, frame_time: Duration, formats: &[RecordingFormat]) -> Result<Vec<PathBuf>, DriveError> {
    let mut files = Vec::new();
    if frames.count == 0 { return Ok(files); }
    let rate = FrameRate::of(frame_time);
    for &format in formats {
        let file = out.join(format!("{name}.{}", format.extension()));
        let written = match format {
            RecordingFormat::AnimatedPng => write_apng(frames, rate, &file),
            #[cfg(feature = "av1")]
            RecordingFormat::Mp4 => av1::write_mp4(frames, rate, &file),
        };
        written.map_err(|e| cannot_write(&file, e))?;
        files.push(file);
    }
    Ok(files)
}

/// Writes `parts`, recordings of the same steps, as one video named `name` in `out`, in
/// `formats`, and removes their scratch files. The views sit in a grid in the order
/// given, as near square as fits them, row by row, each centred in a cell the size of
/// the largest view, with a [`DIVIDER`]-pixel line between cells. With `labels`, one per
/// part, each cell gets a bar above its view with its label. The video ends with the
/// shortest part. `parts` must not be empty.
pub(crate) fn write_stitched(name: &str, parts: Vec<Frames>, labels: Option<&[String]>, out: &Path, frame_time: Duration, formats: &[RecordingFormat]) -> Result<Vec<PathBuf>, DriveError> {
    // The first part's own scratch file can sit in `out` under the recording's name.
    let path = out.join(format!(".{name}.stitched.frames"));
    let result = stitch(&parts, labels, &path).map_err(|e| cannot_write(&path, e)).and_then(|stitched| write_formats(&stitched, name, out, frame_time, formats));
    for part in &parts { std::fs::remove_file(&part.path).ok(); }
    // As with one recording, a failed write leaves the scratch file for inspection.
    if result.is_ok() { std::fs::remove_file(&path).ok(); }
    result
}

/// Composes `parts` frame by frame into a scratch file at `path`, as [`write_stitched`]
/// lays them out.
fn stitch(parts: &[Frames], labels: Option<&[String]>, path: &Path) -> std::io::Result<Frames> {
    let count = parts.iter().map(|part| part.count).min().unwrap_or(0);
    if count == 0 { return Ok(Frames { path: path.to_path_buf(), size: None, count: 0 }); }
    let sizes: Vec<(usize, usize)> = parts.iter().map(|part| { let (w, h) = part.size(); (w as usize, h as usize) }).collect();
    let cell_width = sizes.iter().map(|size| size.0).max().unwrap_or(0);
    let bar = if labels.is_some() { crate::font::line_height(LABEL_SCALE) + 2 * LABEL_PADDING } else { 0 };
    let cell_height = bar + sizes.iter().map(|size| size.1).max().unwrap_or(0);
    let columns = (parts.len() as f64).sqrt().ceil() as usize;
    let rows = parts.len().div_ceil(columns);
    let width = columns * cell_width + (columns - 1) * DIVIDER;
    let height = rows * cell_height + (rows - 1) * DIVIDER;
    let mut background = [0, 0, 0, 255].repeat(width * height);
    for y in 0..height {
        for x in 0..width {
            let between_columns = x % (cell_width + DIVIDER) >= cell_width;
            let between_rows = y % (cell_height + DIVIDER) >= cell_height;
            if between_columns || between_rows { background[(y * width + x) * 4..][..4].copy_from_slice(&DIVIDER_RGBA); }
        }
    }
    // The bars are part of the background, black like it, so each label draws once.
    for (index, label) in labels.unwrap_or_default().iter().enumerate() {
        let left = (index % columns) * (cell_width + DIVIDER);
        let top = (index / columns) * (cell_height + DIVIDER);
        crate::font::draw(&mut background, width, (left + 2 * LABEL_PADDING, top + LABEL_PADDING), left + cell_width, label, LABEL_SCALE, [255, 255, 255, 255]);
    }
    let mut readers = parts.iter().map(Frames::read).collect::<std::io::Result<Vec<_>>>()?;
    let mut writer = BufWriter::new(File::create(path)?);
    for _ in 0..count {
        let mut canvas = background.clone();
        for (index, reader) in readers.iter_mut().enumerate() {
            let frame = reader.next().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "a recording ended before its count"))?;
            let (w, h) = sizes[index];
            let left = (index % columns) * (cell_width + DIVIDER) + (cell_width - w) / 2;
            let top = (index / columns) * (cell_height + DIVIDER) + bar + (cell_height - bar - h) / 2;
            for y in 0..h {
                canvas[((top + y) * width + left) * 4..][..w * 4].copy_from_slice(&frame[y * w * 4..][..w * 4]);
            }
        }
        writer.write_all(&canvas)?;
    }
    writer.flush()?;
    Ok(Frames { path: path.to_path_buf(), size: Some((width as u32, height as u32)), count })
}

impl Frames {
    /// The frame size. A recording with frames has one.
    fn size(&self) -> (u32, u32) {
        self.size.unwrap_or_default()
    }

    /// Each frame's RGBA pixels, in order.
    fn read(&self) -> std::io::Result<impl Iterator<Item = Vec<u8>>> {
        let (width, height) = self.size();
        let mut reader = BufReader::new(File::open(&self.path)?);
        Ok(std::iter::from_fn(move || {
            let mut frame = vec![0; (width * height * 4) as usize];
            reader.read_exact(&mut frame).ok().map(|()| frame)
        }))
    }
}

/// How long each frame shows, as a fraction of a second.
#[derive(Clone, Copy, Debug)]
struct FrameRate {
    num: u16,
    den: u16,
}

impl FrameRate {
    /// `frame_time` as one over a whole number, such as 1/60 s, when it is one, else to
    /// the millisecond, since animated PNG delays are fractions of two 16-bit numbers. A
    /// `Duration` holds whole nanoseconds, so 1/60 s is 16,666,666 ns, and the check
    /// allows that rounding.
    fn of(frame_time: Duration) -> Self {
        let per_second = (1.0 / frame_time.as_secs_f64()).round();
        if (per_second * frame_time.as_secs_f64() - 1.0).abs() < 1e-6 && (1.0..=f64::from(u16::MAX)).contains(&per_second) {
            return Self { num: 1, den: per_second as u16 };
        }
        Self { num: (frame_time.as_secs_f64() * 1000.0).round().clamp(1.0, f64::from(u16::MAX)) as u16, den: 1000 }
    }
}

fn write_apng(frames: &Frames, rate: FrameRate, out: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let (width, height) = frames.size();
    let mut encoder = png::Encoder::new(BufWriter::new(File::create(out)?), width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_animated(frames.count, 0)?;
    encoder.set_frame_delay(rate.num, rate.den)?;
    let mut writer = encoder.write_header()?;
    for frame in frames.read()? {
        writer.write_image_data(&frame)?;
    }
    writer.finish()?;
    Ok(())
}

#[cfg(feature = "av1")]
mod av1 {
    use std::{fs::File, io::BufWriter, path::Path};

    use muxide::api::{Muxer, MuxerBuilder, VideoCodec};
    use rav1e::{color::*, prelude::*};

    use super::{FrameRate, Frames};

    /// Encodes the recorded `frames` as AV1 into an MP4 at `out`.
    pub(super) fn write_mp4(frames: &Frames, rate: FrameRate, out: &Path) -> Result<(), Box<dyn std::error::Error>> {
        let (width, height) = frames.size();
        let (w, h) = (width as usize, height as usize);
        let encoder = EncoderConfig {
            width: w,
            height: h,
            time_base: Rational::new(u64::from(rate.num), u64::from(rate.den)),
            bit_depth: 8,
            chroma_sampling: ChromaSampling::Cs420,
            pixel_range: PixelRange::Limited,
            color_description: Some(ColorDescription { color_primaries: ColorPrimaries::BT709, transfer_characteristics: TransferCharacteristics::BT709, matrix_coefficients: MatrixCoefficients::BT709 }),
            speed_settings: SpeedSettings::from_preset(10),
            // rav1e parallelises across tiles. With its defaults, a release build encoded
            // 720p at 7 frames a second on one core, and 95 with these.
            tiles: 16,
            low_latency: true,
            ..Default::default()
        };
        let mut ctx: Context<u8> = Config::new().with_encoder_config(encoder).with_threads(0).new_context()?;
        let seconds_per_frame = f64::from(rate.num) / f64::from(rate.den);
        let mut muxer = MuxerBuilder::new(BufWriter::new(File::create(out)?)).video(VideoCodec::Av1, width, height, 1.0 / seconds_per_frame).build()?;
        let drain = |ctx: &mut Context<u8>, muxer: &mut Muxer<BufWriter<File>>| -> Result<(), Box<dyn std::error::Error>> {
            loop {
                match ctx.receive_packet() {
                    Ok(packet) => muxer.write_video(packet.input_frameno as f64 * seconds_per_frame, &packet.data, packet.frame_type == FrameType::KEY)?,
                    Err(EncoderStatus::Encoded) => {}
                    Err(EncoderStatus::NeedMoreData | EncoderStatus::LimitReached) => return Ok(()),
                    Err(e) => return Err(format!("rav1e: {e:?}").into()),
                }
            }
        };
        let chroma_width = w.div_ceil(2);
        for rgba in frames.read()? {
            let mut frame = ctx.new_frame();
            let (y, u, v) = yuv420(&rgba, w, h);
            frame.planes[0].copy_from_raw_u8(&y, w, 1);
            frame.planes[1].copy_from_raw_u8(&u, chroma_width, 1);
            frame.planes[2].copy_from_raw_u8(&v, chroma_width, 1);
            ctx.send_frame(frame)?;
            drain(&mut ctx, &mut muxer)?;
        }
        ctx.flush();
        drain(&mut ctx, &mut muxer)?;
        muxer.finish()?;
        Ok(())
    }

    /// `rgba` as BT.709 limited-range Y'CbCr with 4:2:0 chroma, which AV1 in MP4 plays
    /// everywhere. Chroma averages each 2 by 2 block, and an odd width or height gives
    /// the last column or row a block of the pixels it has, as 4:2:0 rounds chroma up.
    fn yuv420(rgba: &[u8], w: usize, h: usize) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
        let mut y = vec![0u8; w * h];
        let (mut u, mut v) = (vec![0u8; cw * ch], vec![0u8; cw * ch]);
        for row in 0..h {
            for col in 0..w {
                let p = &rgba[(row * w + col) * 4..];
                let (r, g, b) = (f32::from(p[0]), f32::from(p[1]), f32::from(p[2]));
                y[row * w + col] = (16.0 + (0.2126 * r + 0.7152 * g + 0.0722 * b) * 219.0 / 255.0).round() as u8;
            }
        }
        for row in 0..ch {
            for col in 0..cw {
                let (mut sum, mut n) = ([0.0f32; 3], 0.0);
                for (dy, dx) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
                    let (py, px) = (row * 2 + dy, col * 2 + dx);
                    if py >= h || px >= w { continue; }
                    let p = &rgba[(py * w + px) * 4..];
                    for c in 0..3 { sum[c] += f32::from(p[c]); }
                    n += 1.0;
                }
                let [r, g, b] = sum.map(|s| s / n);
                u[row * cw + col] = (128.0 + (-0.1146 * r - 0.3854 * g + 0.5 * b) * 224.0 / 255.0).round() as u8;
                v[row * cw + col] = (128.0 + (0.5 * r - 0.4542 * g - 0.0458 * b) * 224.0 / 255.0).round() as u8;
            }
        }
        (y, u, v)
    }
}
