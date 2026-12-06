//! Recordings: the shots of every step between a start and a stop, kept as one animation.
//!
//! Each step of a recording asks for a shot before it updates and keeps it after, so the
//! frame is the one the step rendered. Frames and sound stream to scratch files in the
//! driver's folder, so a long recording does not grow memory, and become the driver's
//! [`RecordingFormat`]s when the recording stops.

use std::{
    fs::{File, OpenOptions},
    io::{BufReader, BufWriter, ErrorKind, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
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
    /// Rust: small, but lossy. With the `opus` feature it also carries the run's sound as
    /// an Opus track, encoded in pure Rust with `rusty-opus`.
    #[cfg(feature = "av1")]
    Mp4,
    /// `<name>.wav`, the sound the run played during the recording, 16-bit stereo at
    /// 48 kHz, one frame time of samples per step, so it lines up with the frames exactly.
    /// Only an app whose sound plays through birdwatch, with the `audio` feature and
    /// Bevy's audio, writes one.
    #[cfg(feature = "audio")]
    Wav,
}

impl RecordingFormat {
    /// The file extension a recording in this format takes.
    fn extension(self) -> &'static str {
        match self {
            Self::AnimatedPng => "png",
            #[cfg(feature = "av1")]
            Self::Mp4 => "mp4",
            #[cfg(feature = "audio")]
            Self::Wav => "wav",
        }
    }

    /// Whether this format writes the frames, so a recording in it reads each one back.
    fn writes_picture(self) -> bool {
        match self {
            Self::AnimatedPng => true,
            #[cfg(feature = "av1")]
            Self::Mp4 => true,
            #[cfg(feature = "audio")]
            Self::Wav => false,
        }
    }

    /// Whether this format writes the run's sound, so a recording in it collects the sound.
    fn writes_sound(self) -> bool {
        match self {
            Self::AnimatedPng => false,
            #[cfg(feature = "av1")]
            Self::Mp4 => cfg!(feature = "opus"),
            #[cfg(feature = "audio")]
            Self::Wav => true,
        }
    }

    /// Whether a recording in `formats` keeps frames, which it does when any of them
    /// writes a picture.
    pub(crate) fn keep_frames(formats: &[Self]) -> bool {
        formats.iter().any(|format| format.writes_picture())
    }

    /// The formats a driver records in unless told otherwise: the animated PNG, which keeps
    /// exact pixels for checks against shots, with the `av1` feature the MP4 too, and with
    /// the `audio` feature the WAV.
    pub(crate) fn defaults() -> Vec<Self> {
        vec![
            Self::AnimatedPng,
            #[cfg(feature = "av1")]
            Self::Mp4,
            #[cfg(feature = "audio")]
            Self::Wav,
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

/// A recording in progress. Dropping it removes its scratch files.
pub(crate) struct Recording {
    name: String,
    frames: Frames,
}

/// What a recording has kept, each in a scratch file: its frames, RGBA pixels of one size
/// one frame after another, and its sound.
pub(crate) struct Frames {
    /// The frames, when a format writes them. A recording without one reads no frame back,
    /// so it needs no renderer (#62).
    pictures: Option<Scratch>,
    /// The frame size, set by the first frame. The offscreen image keeps the size the
    /// window had at startup, and a frame of another size, from an output attachment the
    /// game put in place, fails its step.
    size: Option<(u32, u32)>,
    /// The steps kept, with a frame each when the recording keeps frames.
    count: u32,
    /// The frame time when the recording started. It plays every step for this long, or
    /// 1 ms when it is zero, as [`step_playback`] gives, also steps after
    /// [`Driver::set_frame_time`] changed the driver's (#73).
    frame_time: Duration,
    /// The sound the run played meanwhile, when it plays through birdwatch and a format
    /// writes sound. A step adds its [`step_playback`] of it.
    sound: Option<Sound>,
}

/// A recording's sound: interleaved stereo `f32` samples at 48 kHz, little-endian, in a
/// scratch file, so a long recording holds no more of it in memory than its write buffer
/// (#61).
// Only `audio` collects sound, so without it nothing reads a `Sound`.
#[cfg_attr(not(feature = "audio"), allow(dead_code))]
pub(crate) struct Sound {
    file: Scratch,
    /// The samples written, both channels counted.
    samples: u64,
    /// The real time the run had played when the recording started, from which the
    /// recording counts its own time, a frame time per step.
    start: Duration,
}

/// A file in the driver's folder that a recording streams into. Dropping it removes the
/// file, whether it was written out, failed to be, or was never wanted, so no path
/// through a recording leaves one in the output folder.
struct Scratch {
    path: PathBuf,
    /// Open while the recording runs, and closed before the file is read.
    writer: Option<BufWriter<File>>,
}

impl Scratch {
    /// Creates a scratch file of `kind`, such as `frames`, for recording `name` in `out`,
    /// as `.<name>.<process>-<count>.<kind>`. No other file has that path: the process
    /// id and a count across the process tell recordings apart, and the file is created
    /// only where none exists. Two drivers recording under one name into one folder
    /// shared a path before, so the second start emptied the first's file.
    fn create(out: &Path, name: &str, kind: &str) -> Result<Self, DriveError> {
        static CREATED: AtomicU64 = AtomicU64::new(0);
        // A file can already hold a path when a process with the same id crashed while
        // recording, so the count moves on past it. The bound only stops a folder that
        // answers every path as taken.
        for _ in 0..1000 {
            let path = out.join(format!(".{name}.{}-{}.{kind}", std::process::id(), CREATED.fetch_add(1, Ordering::Relaxed)));
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => return Ok(Self { path, writer: Some(BufWriter::new(file)) }),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(DriveError::Io(format!("cannot create {}: {e}", path.display()))),
            }
        }
        Err(DriveError::Io(format!("cannot create a scratch file for recording {name:?} in {}: every path tried was taken", out.display())))
    }

    fn write(&mut self, bytes: &[u8]) -> Result<(), DriveError> {
        let writer = self.writer.as_mut().expect("a scratch file is written only while it is open");
        writer.write_all(bytes).map_err(|e| cannot_write(&self.path, e))
    }

    /// Flushes and closes the file, so it can be read.
    fn close(&mut self) -> Result<(), DriveError> {
        let Some(writer) = self.writer.take() else { return Ok(()) };
        writer.into_inner().map(drop).map_err(|e| cannot_write(&self.path, e))
    }

    fn open(&self) -> std::io::Result<BufReader<File>> {
        File::open(&self.path).map(BufReader::new)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // The file closes first, since Windows refuses to remove a file still open.
        self.writer.take();
        std::fs::remove_file(&self.path).ok();
    }
}

impl Driver {
    /// Starts recording as `name`: every step from now until [`Driver::stop_recording`]
    /// keeps a shot of the frame it rendered, and each step can then also fail as
    /// [`Driver::shot`] does. Each frame is kept as it drew, so a frame that lacked a
    /// shader still loading, in practice the first step's, shows what the game showed
    /// then.
    ///
    /// A recording whose [`RecordingFormat`]s write no picture, such as the WAV alone,
    /// keeps only the sound: it reads no frame back, and works on an app without a
    /// renderer, such as a dedicated server on `MinimalPlugins`. It needs the `audio`
    /// feature and an app built with [`crate::headless`] from plugins that hold Bevy's
    /// `AudioPlugin`, so its sound plays through birdwatch's mixer.
    ///
    /// Fails while a recording runs, when a format writes a picture on an app without
    /// Bevy's renderer or not built with [`crate::headless`], with
    /// [`DriveError::NoSound`] when the formats write only sound and the app plays none
    /// through birdwatch's mixer, and when a scratch file cannot be created in
    /// [`Driver::out`].
    pub fn start_recording(&mut self, name: &str) -> Result<&mut Self, DriveError> {
        self.call(|| format!("start_recording({name:?})"), |driver| {
            if driver.recording.is_some() { return Err(DriveError::AlreadyRecording); }
            if RecordingFormat::keep_frames(&driver.recording_formats) { shot::check_renderer(&driver.app)?; }
            // The mixer counts real time, which a driver steps by the frame time as it steps
            // game time.
            #[cfg(feature = "audio")]
            let mixer = driver.app.world().contains_resource::<crate::sound::Mixer>().then(|| driver.app.world().get_resource::<Time<Real>>().map_or(Duration::ZERO, Time::elapsed));
            #[cfg(not(feature = "audio"))]
            let mixer = None;
            driver.recording = Some(Recording::start(name, driver.out(), &driver.recording_formats, driver.frame_time, mixer)?);
            Ok(())
        })?;
        Ok(self)
    }

    /// Stops the recording and writes it to [`Driver::out`] in the driver's
    /// [`RecordingFormat`]s, each playing one frame per step at the frame time the
    /// recording started with, as [`Driver::set_frame_time`] describes: by default
    /// `<name>.png`, an animated PNG, with the `av1` feature `<name>.mp4`, AV1 video, and
    /// with the `audio` feature `<name>.wav`, the sound. A shot saved under the same name
    /// shares the PNG's path, and whichever is written last wins. Returns the written
    /// paths, none when no step ran, since there is then no frame to write.
    ///
    /// Fails when no recording runs, or when a file cannot be written. Each format is
    /// written on its own, so a format that fails leaves the others written and listed in
    /// the report, and the error is the first failed format's. The recording ends either
    /// way.
    pub fn stop_recording(&mut self) -> Result<Vec<PathBuf>, DriveError> {
        self.call(|| "stop_recording()".into(), |driver| {
            let recording = driver.recording.take().ok_or(DriveError::NotRecording)?;
            let mut files = Vec::new();
            let written = recording.finish(driver.out(), &driver.recording_formats, &mut files);
            // The formats written before one failed are on disk, so the report lists them.
            driver.note_files(&files);
            written.map(|()| files)
        })
    }

    /// Keeps the frame a recording step rendered, as it drew.
    pub(crate) fn keep_frame(&mut self) -> Result<(), DriveError> {
        let Some(recording) = self.recording.as_mut() else { return Ok(()) };
        let frame = if recording.frames.pictures.is_some() { Some(shot::read_back(&self.app)?) } else { None };
        recording.push(frame.as_ref())?;
        // The step's sound comes with its frame, so the two stay in step.
        #[cfg(feature = "audio")]
        if let Some(mixer) = self.app.world().get_resource::<crate::sound::Mixer>() { recording.frames.keep_sound(&mixer.step)?; }
        Ok(())
    }

    /// Writes a recording still running when the driver drops, so the run's frames are
    /// not lost, and lists its files in the report.
    pub(crate) fn finish_recording_on_drop(&mut self) {
        let Some(recording) = self.recording.take() else { return };
        let mut files = Vec::new();
        let written = recording.finish(self.out(), &self.recording_formats, &mut files);
        self.note_files(&files);
        if let Err(e) = written { warn!("cannot write the recording: {e}"); }
    }
}

impl Recording {
    /// Starts a recording named `name` in `out`, with its scratch files there, playing
    /// each step for `frame_time`. It keeps frames only when one of `formats` writes them,
    /// and collects sound only when the app plays it through birdwatch's mixer, which
    /// `mixer` gives with the real time the run has played, and one of `formats` writes
    /// it. Fails with [`DriveError::NoSound`] when it would keep neither.
    fn start(name: &str, out: &Path, formats: &[RecordingFormat], frame_time: Duration, mixer: Option<Duration>) -> Result<Self, DriveError> {
        let keeps_pictures = RecordingFormat::keep_frames(formats);
        let sound_start = mixer.filter(|_| formats.iter().any(|format| format.writes_sound()));
        if !keeps_pictures && sound_start.is_none() { return Err(DriveError::NoSound); }
        let pictures = if keeps_pictures { Some(Scratch::create(out, name, "frames")?) } else { None };
        let sound = match sound_start {
            Some(start) => Some(Sound { file: Scratch::create(out, name, "sound")?, samples: 0, start }),
            None => None,
        };
        Ok(Self { name: name.to_string(), frames: Frames { pictures, size: None, count: 0, frame_time, sound } })
    }

    /// Keeps a step, with `frame` when the recording keeps frames.
    fn push(&mut self, frame: Option<&Image>) -> Result<(), DriveError> {
        let (Some(frame), Some(pictures)) = (frame, self.frames.pictures.as_mut()) else {
            self.frames.count += 1;
            return Ok(());
        };
        let size = (frame.width(), frame.height());
        let first = *self.frames.size.get_or_insert(size);
        if first != size {
            return Err(DriveError::Io(format!("a frame of recording {:?} is {}x{}, and its first was {}x{}; a recording keeps one size, and the game's output attachment changed it", self.name, size.0, size.1, first.0, first.1)));
        }
        // The offscreen image is RGBA8, so its bytes go out as they are. Anything else
        // converts.
        let converted;
        let rgba: &[u8] = match (frame.texture_descriptor.format, frame.data.as_deref()) {
            (TextureFormat::Rgba8UnormSrgb | TextureFormat::Rgba8Unorm, Some(data)) => data,
            _ => {
                converted = shot::rgba(frame.clone())?;
                converted.as_raw()
            }
        };
        pictures.write(rgba)?;
        self.frames.count += 1;
        Ok(())
    }

    /// Writes the recording's files into `out` in `formats`, removes the scratch files, and
    /// adds the paths written to `files`.
    fn finish(self, out: &Path, formats: &[RecordingFormat], files: &mut Vec<PathBuf>) -> Result<(), DriveError> {
        let name = self.name.clone();
        let frames = self.into_frames()?;
        write_formats(&frames, &name, out, formats, files)
    }

    /// Ends the recording and returns its frames and sound, still in their scratch files,
    /// for a lockstep to stitch.
    pub(crate) fn into_frames(self) -> Result<Frames, DriveError> {
        let mut frames = self.frames;
        if let Some(pictures) = &mut frames.pictures { pictures.close()?; }
        if let Some(sound) = &mut frames.sound { sound.file.close()?; }
        Ok(frames)
    }
}

/// Writes `frames` into `out` as `name` in each of `formats`, none when there is no frame,
/// adding each file to `files` once it is written. Every format is tried, also after one
/// fails, and the first failure is returned once all have been. Stopping at the first
/// failure lost the formats after it, and the scratch files they would be written from go
/// when the recording drops.
fn write_formats(frames: &Frames, name: &str, out: &Path, formats: &[RecordingFormat], files: &mut Vec<PathBuf>) -> Result<(), DriveError> {
    if frames.count == 0 { return Ok(()); }
    let rate = FrameRate::of(frames.frame_time);
    let mut first_failure = None;
    for &format in formats {
        let file = out.join(format!("{name}.{}", format.extension()));
        let written = match format {
            RecordingFormat::AnimatedPng => write_apng(frames, rate, &file),
            #[cfg(feature = "av1")]
            RecordingFormat::Mp4 => av1::write_mp4(frames, rate, &file),
            // An app without sound through birdwatch has nothing to write.
            #[cfg(feature = "audio")]
            RecordingFormat::Wav => match &frames.sound {
                Some(sound) => write_wav(sound, &file),
                None => continue,
            },
        };
        match written {
            Ok(()) => files.push(file),
            Err(e) => { first_failure.get_or_insert_with(|| cannot_write(&file, e)); }
        }
    }
    first_failure.map_or(Ok(()), Err)
}

/// Writes `parts`, recordings of the same steps, as one video named `name` in `out`, in
/// `formats`, at the first part's frame rate. The views sit in a grid in the order
/// given, as near square as fits them, row by row, each centred in a cell the size of
/// the largest view, with a [`DIVIDER`]-pixel line between cells. With `labels`, one per
/// part, each cell gets a bar above its view with its label. The video ends with the
/// shortest part. `parts` must not be empty. Adds each written file to `files`, as
/// [`write_formats`] does.
pub(crate) fn write_stitched(name: &str, mut parts: Vec<Frames>, labels: Option<&[String]>, out: &Path, formats: &[RecordingFormat], files: &mut Vec<PathBuf>) -> Result<(), DriveError> {
    let count = parts.iter().map(|part| part.count).min().unwrap_or(0);
    if count == 0 { return Ok(()); }
    let (pictures, size) = if RecordingFormat::keep_frames(formats) {
        let mut pictures = Scratch::create(out, name, "stitched-frames")?;
        let size = stitch(&parts, count, labels, &mut pictures)?;
        pictures.close()?;
        (Some(pictures), Some(size))
    } else {
        (None, None)
    };
    // A stitched video carries one sound, its first view's, since mixing several players'
    // would repeat every sound they share. It moves over with its scratch file, and ends
    // with the stitched frames when the first view kept more steps than the shortest.
    let stitched = Frames { pictures, size, count, frame_time: parts[0].frame_time, sound: parts[0].take_sound(count) };
    write_formats(&stitched, name, out, formats, files)
}

/// Composes the first `count` frames of `parts` into `pictures`, as [`write_stitched`]
/// lays them out, and returns the stitched size. Every part must have `count` frames.
fn stitch(parts: &[Frames], count: u32, labels: Option<&[String]>, pictures: &mut Scratch) -> Result<(u32, u32), DriveError> {
    let sizes: Vec<(usize, usize)> = parts.iter().map(|part| { let (w, h) = part.size(); (w as usize, h as usize) }).collect();
    let cell_width = sizes.iter().map(|size| size.0).max().unwrap_or(0);
    let bar = if labels.is_some() { crate::font::line_height(LABEL_SCALE) + 2 * LABEL_PADDING } else { 0 };
    let cell_height = bar + sizes.iter().map(|size| size.1).max().unwrap_or(0);
    let (columns, rows) = crate::burst::grid(parts.len());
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
    let mut readers = parts.iter().map(Frames::read).collect::<Result<Vec<_>, _>>()?;
    // Every frame writes each view over the same rectangle and leaves the rest, so one
    // canvas, drawn on the background once, serves every frame.
    let mut canvas = background;
    for _ in 0..count {
        for (index, reader) in readers.iter_mut().enumerate() {
            let frame = reader.next().expect("every part has at least `count` frames").map_err(|e| DriveError::Io(format!("cannot read the frames of view {index}: {e}")))?;
            let (w, h) = sizes[index];
            let left = (index % columns) * (cell_width + DIVIDER) + (cell_width - w) / 2;
            let top = (index / columns) * (cell_height + DIVIDER) + bar + (cell_height - bar - h) / 2;
            for y in 0..h {
                canvas[((top + y) * width + left) * 4..][..w * 4].copy_from_slice(&frame[y * w * 4..][..w * 4]);
            }
        }
        pictures.write(&canvas)?;
    }
    Ok((width as u32, height as u32))
}

impl Frames {
    /// The frame size. A recording with frames has one.
    fn size(&self) -> (u32, u32) {
        self.size.unwrap_or_default()
    }

    /// Each frame's RGBA pixels, in order, all `count` of them. A frame that cannot be
    /// read is an error rather than the end, so a damaged scratch file fails the write
    /// instead of writing a shorter video.
    /// Fails for a recording that kept no frames, such as a lockstep view whose driver's
    /// formats write none.
    fn read(&self) -> Result<impl Iterator<Item = std::io::Result<Vec<u8>>>, DriveError> {
        let (width, height) = self.size();
        let pictures = self.pictures.as_ref().ok_or_else(|| DriveError::Io("a recording kept no frames, since its driver's recording formats write none".into()))?;
        let mut reader = pictures.open().map_err(|e| DriveError::Io(format!("cannot read {}: {e}", pictures.path.display())))?;
        Ok((0..self.count).map(move |_| {
            let mut frame = vec![0; (width * height * 4) as usize];
            reader.read_exact(&mut frame).map(|()| frame)
        }))
    }

    /// Takes the recording's sound, cut to its first `steps` steps.
    // Only `audio` collects sound, so without it there is none to cut.
    #[cfg_attr(not(feature = "audio"), allow(unused_mut, unused_variables))]
    fn take_sound(&mut self, steps: u32) -> Option<Sound> {
        let mut sound = self.sound.take()?;
        #[cfg(feature = "audio")]
        {
            sound.samples = sound.samples.min(2 * sound.frames_due(self.frame_time, steps));
        }
        Some(sound)
    }

    /// Adds the sound of the step just kept, interleaved stereo at 48 kHz, when the
    /// recording collects sound.
    ///
    /// The recording plays the step for its own [`step_playback`], so it keeps that long
    /// of sound, counted as the mixer counts it from the recording's start. A step at that
    /// frame time mixed exactly as much, which goes in as it is. A step that advanced
    /// another frame time, after [`Driver::set_frame_time`], mixed more or less, which is
    /// stretched or squeezed to fit, as slow or fast motion (#73). Cutting or padding it
    /// instead would keep the pitch, but play the slowed steps as stutters of sound with
    /// silence between them.
    #[cfg(feature = "audio")]
    fn keep_sound(&mut self, step: &[f32]) -> Result<(), DriveError> {
        let Some(sound) = &mut self.sound else { return Ok(()) };
        let due = sound.frames_due(self.frame_time, self.count);
        let frames = usize::try_from(due.saturating_sub(sound.samples / 2)).unwrap_or(usize::MAX);
        let stretched;
        let step = if step.len() == frames * 2 {
            step
        } else {
            stretched = stretch(step, frames);
            &stretched
        };
        let bytes: Vec<u8> = step.iter().flat_map(|sample| sample.to_le_bytes()).collect();
        sound.file.write(&bytes)?;
        sound.samples += step.len() as u64;
        Ok(())
    }
}

/// `step`, interleaved stereo, stretched or squeezed to `frames` stereo frames, so it plays
/// slower or faster in that time with its pitch moved to match, as a tape would. Each
/// output frame interpolates linearly between the input frames either side of where it
/// falls. A step without sound becomes silence.
#[cfg(feature = "audio")]
fn stretch(step: &[f32], frames: usize) -> Vec<f32> {
    let input = step.as_chunks::<2>().0;
    let Some(last) = input.len().checked_sub(1) else { return vec![0.0; frames * 2] };
    let mut out = Vec::with_capacity(frames * 2);
    for frame in 0..frames {
        let at = frame as f64 * input.len() as f64 / frames as f64;
        let before = (at.floor() as usize).min(last);
        let t = (at - before as f64) as f32;
        let (a, b) = (input[before], input[(before + 1).min(last)]);
        out.extend([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]);
    }
    out
}

impl Sound {
    /// The stereo frames that the recording's first `steps` steps of `frame_time` hold,
    /// each step lasting its [`step_playback`], counted as the mixer counts frames from the
    /// recording's start. Steps at the mixer's own frame time therefore hold what it mixed.
    #[cfg(feature = "audio")]
    fn frames_due(&self, frame_time: Duration, steps: u32) -> u64 {
        use crate::sound::frames_due;
        frames_due(self.start + step_playback(frame_time) * steps) - frames_due(self.start)
    }

    /// The samples in chunks of `len`, the last one shorter when they do not divide
    /// evenly. A chunk that cannot be read is an error rather than the end, as
    /// [`Frames::read`] treats a frame.
    #[cfg(feature = "audio")]
    fn chunks(&self, len: usize) -> std::io::Result<impl Iterator<Item = std::io::Result<Vec<f32>>>> {
        let mut reader = self.file.open()?;
        let mut left = self.samples;
        Ok(std::iter::from_fn(move || {
            if left == 0 { return None; }
            let take = left.min(len as u64) as usize;
            left -= take as u64;
            let mut bytes = vec![0; take * 4];
            Some(reader.read_exact(&mut bytes).map(|()| bytes.as_chunks::<4>().0.iter().map(|sample| f32::from_le_bytes(*sample)).collect()))
        }))
    }
}

/// How long each frame shows, as fractions of a second.
#[derive(Clone, Copy, Debug, PartialEq)]
struct FrameRate {
    /// The frame time exactly, as a reduced fraction of its nanoseconds over a second, for
    /// the MP4's timestamps. The sound counts samples of the same game time, so the two
    /// stay in step over any length (#63).
    exact: (u64, u64),
    /// The fraction closest to the frame time with both terms from 1 to `u32::MAX`, which
    /// rav1e takes as its time base and refuses past those bounds: 5.000000001 s reduces
    /// to 5,000,000,001 / 1,000,000,000. It steers only rav1e's rate control, since the
    /// MP4's timestamps come from `exact`.
    rav1e: (u64, u64),
    /// The fraction closest to the frame time that an animated PNG's delay holds, two
    /// 16-bit numbers. Frame times over 65,535 s play for that long.
    apng: (u16, u16),
}

/// How long a recording at `frame_time` plays each step, picture and sound alike: the
/// frame time, and 1 ms for a frame time of zero.
///
/// A frame time of zero freezes game time, and no fraction of zero plays: an MP4 needs a
/// positive time base, and viewers play a PNG delay of zero as fast as they can or as a
/// default. The sound follows the picture, so a step mixed at another frame time is
/// squeezed into the 1 ms. Counted from the frame time instead, the sound held nothing.
pub(crate) fn step_playback(frame_time: Duration) -> Duration {
    if frame_time.is_zero() { Duration::from_millis(1) } else { frame_time }
}

impl FrameRate {
    fn of(frame_time: Duration) -> Self {
        let nanos = u64::try_from(step_playback(frame_time).as_nanos()).unwrap_or(u64::MAX);
        let common = gcd(nanos, 1_000_000_000);
        let closest = |max: u32| closest_fraction(u128::from(nanos), 1_000_000_000, u128::from(max));
        let (rav1e, apng) = (closest(u32::MAX), closest(u32::from(u16::MAX)));
        Self { exact: (nanos / common, 1_000_000_000 / common), rav1e: (rav1e.0 as u64, rav1e.1 as u64), apng: (apng.0 as u16, apng.1 as u16) }
    }
}

fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 { (a, b) = (b, a % b); }
    a
}

/// The fraction `n / d` closest to `p / q`, with `n` and `d` from 1 to `max` each: the
/// last continued-fraction convergent of `p / q` within those bounds, or the
/// semiconvergent after it when that one is closer, as the theory of best rational
/// approximations gives. A `Duration` holds whole nanoseconds, so 1/60 s arrives as
/// 16,666,667 ns, and this still finds 1/60 for a `max` of 65,535. `q · max³` must fit a
/// `u128`, as it does for a second's nanoseconds and terms of 32 bits, so the products
/// that compare candidates cannot overflow.
fn closest_fraction(p: u128, q: u128, max: u128) -> (u128, u128) {
    if p >= max * q { return (max, 1); }
    if p * max <= q { return (1, max); }
    // `(h1, k1)` is the latest convergent and `(h0, k0)` the one before.
    let (mut h0, mut k0, mut h1, mut k1) = (0u128, 1u128, 1u128, 0u128);
    let (mut num, mut den) = (p, q);
    loop {
        let a = num / den;
        let (h2, k2) = (a * h1 + h0, a * k1 + k0);
        if h2 > max || k2 > max {
            // The first two convergents always fit, so `k1` is at least 1 here, and `h1`
            // is 0 only for the first, `0 / 1`, which bounds nothing.
            let t = (max - h0).checked_div(h1).unwrap_or(max).min((max - k0) / k1);
            let semi = (t * h1 + h0, t * k1 + k0);
            // `|n / d - p / q|` compared as `|n q - p d| / d` across both candidates.
            let off = |(n, d): (u128, u128)| (n * q).abs_diff(p * d);
            let semi_closer = t > 0 && off(semi) * k1 < off((h1, k1)) * semi.1;
            return if semi_closer { semi } else { (h1, k1) };
        }
        (h0, k0, h1, k1) = (h1, k1, h2, k2);
        let rest = num - a * den;
        if rest == 0 { return (h1, k1); }
        (num, den) = (den, rest);
    }
}

fn write_apng(frames: &Frames, rate: FrameRate, out: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let (width, height) = frames.size();
    let mut encoder = png::Encoder::new(BufWriter::new(File::create(out)?), width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_animated(frames.count, 0)?;
    encoder.set_frame_delay(rate.apng.0, rate.apng.1)?;
    let mut writer = encoder.write_header()?;
    for frame in frames.read()? {
        writer.write_image_data(&frame?)?;
    }
    writer.finish()?;
    Ok(())
}

/// Writes `sound` as a 16-bit PCM WAV at `out`, each sample clipped to full scale.
#[cfg(feature = "audio")]
fn write_wav(sound: &Sound, out: &Path) -> Result<(), Box<dyn std::error::Error>> {
    const CHANNELS: u16 = 2;
    const BITS: u16 = 16;
    let rate = crate::sound::RATE;
    let data_len = u32::try_from(sound.samples * 2)?;
    let mut file = BufWriter::new(File::create(out)?);
    file.write_all(b"RIFF")?;
    file.write_all(&(36 + data_len).to_le_bytes())?;
    file.write_all(b"WAVEfmt ")?;
    file.write_all(&16u32.to_le_bytes())?;
    file.write_all(&1u16.to_le_bytes())?;
    file.write_all(&CHANNELS.to_le_bytes())?;
    file.write_all(&rate.to_le_bytes())?;
    file.write_all(&(rate * u32::from(CHANNELS * BITS / 8)).to_le_bytes())?;
    file.write_all(&(CHANNELS * BITS / 8).to_le_bytes())?;
    file.write_all(&BITS.to_le_bytes())?;
    file.write_all(b"data")?;
    file.write_all(&data_len.to_le_bytes())?;
    for chunk in sound.chunks(8192)? {
        for sample in chunk? {
            file.write_all(&((sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16).to_le_bytes())?;
        }
    }
    file.flush()?;
    Ok(())
}

#[cfg(feature = "av1")]
mod av1 {
    use std::{fs::File, io::BufWriter, ops::Range, path::Path};

    use muxide::api::MuxerBuilder;
    #[cfg(feature = "opus")]
    use muxide::api::AudioCodec;
    use muxide::api::VideoCodec;
    use rav1e::{color::*, prelude::*};

    use super::{FrameRate, Frames};

    /// Encodes the recorded `frames` as AV1 into an MP4 at `out`, with their sound as an
    /// Opus track when the `opus` feature is on and they have sound.
    pub(super) fn write_mp4(frames: &Frames, rate: FrameRate, out: &Path) -> Result<(), Box<dyn std::error::Error>> {
        let (width, height) = frames.size();
        let (w, h) = (width as usize, height as usize);
        let encoder = EncoderConfig {
            width: w,
            height: h,
            time_base: Rational::new(rate.rav1e.0, rate.rav1e.1),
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
        let seconds_per_frame = rate.exact.0 as f64 / rate.exact.1 as f64;
        let builder = MuxerBuilder::new(BufWriter::new(File::create(out)?)).video(VideoCodec::Av1, width, height, 1.0 / seconds_per_frame);
        #[cfg(feature = "opus")]
        let (builder, mut sound) = match &frames.sound {
            Some(sound) => (builder.audio(AudioCodec::Opus, crate::sound::RATE, 2), opus::packets(sound)?.into_iter().peekable()),
            None => (builder, Vec::new().into_iter().peekable()),
        };
        let mut muxer = builder.build()?;
        // The muxer takes the tracks interleaved in time order, and no sound before the
        // first video frame, so the sound due by each video packet follows it. The closure
        // mutates only the sound packets it captures with `opus`.
        #[cfg_attr(not(feature = "opus"), allow(unused_mut))]
        let mut drain = |ctx: &mut Context<u8>, muxer: &mut muxide::api::Muxer<BufWriter<File>>| -> Result<(), Box<dyn std::error::Error>> {
            loop {
                match ctx.receive_packet() {
                    Ok(packet) => {
                        let at = packet.input_frameno as f64 * seconds_per_frame;
                        muxer.write_video(at, &packet.data, packet.frame_type == FrameType::KEY)?;
                        #[cfg(feature = "opus")]
                        while let Some((pts, data)) = sound.next_if(|(pts, _)| *pts <= at) { muxer.write_audio(pts, &data)?; }
                    }
                    Err(EncoderStatus::Encoded) => {}
                    Err(EncoderStatus::NeedMoreData | EncoderStatus::LimitReached) => return Ok(()),
                    Err(e) => return Err(format!("rav1e: {e:?}").into()),
                }
            }
        };
        let chroma_width = w.div_ceil(2);
        for rgba in frames.read()? {
            let rgba = rgba?;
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
        #[cfg(feature = "opus")]
        for (pts, data) in sound { muxer.write_audio(pts, &data)?; }
        muxer.finish()?;
        // muxide gives the last video frame the duration of the one before it, and one
        // tick of its 90 kHz clock when there is none, and neither 0.2 nor 0.5 lets a
        // caller set it. A recording of one step of 1 s therefore played for 11 µs, so its
        // file is patched once written. A recording of more steps keeps muxide's duration,
        // which is within a tick of the frame time.
        if frames.count == 1 {
            let mut mp4 = std::fs::read(out)?;
            lengthen_lone_frame(&mut mp4, rate.exact).ok_or("muxide wrote an MP4 whose lone video frame cannot be given its duration")?;
            std::fs::write(out, mp4)?;
        }
        Ok(())
    }

    /// Gives the lone frame of `mp4`'s video track the duration `seconds`, a fraction, in
    /// its sample table, and sets the track's and the movie's durations to match. Every
    /// field keeps its width, so no box changes size. Returns None, leaving `mp4` as it
    /// was, when `mp4` has no video track of one sample.
    fn lengthen_lone_frame(mp4: &mut [u8], seconds: (u64, u64)) -> Option<()> {
        let moov = child(mp4, 0..mp4.len(), b"moov")?;
        let mvhd = child(mp4, moov.clone(), b"mvhd")?;
        let video = boxes(mp4, moov).into_iter().filter(|(kind, _)| kind == b"trak").map(|(_, trak)| trak).find(|trak| {
            let hdlr = child(mp4, trak.clone(), b"mdia").and_then(|mdia| child(mp4, mdia, b"hdlr"));
            // A handler's type follows its version, flags, and 4 bytes of `pre_defined`.
            hdlr.is_some_and(|hdlr| mp4.get(hdlr.start + 8..hdlr.start + 12) == Some(b"vide"))
        })?;
        let tkhd = child(mp4, video.clone(), b"tkhd")?;
        let mdia = child(mp4, video, b"mdia")?;
        let mdhd = child(mp4, mdia.clone(), b"mdhd")?;
        let stts = child(mp4, mdia, b"minf").and_then(|minf| child(mp4, minf, b"stbl")).and_then(|stbl| child(mp4, stbl, b"stts"))?;
        // `stts` holds its version and flags, its entry count, then each entry's sample
        // count and duration.
        if field(mp4, stts.start + 4, 4)? != 1 || field(mp4, stts.start + 8, 4)? != 1 { return None; }
        let ((media_scale, media_duration), (movie_scale, movie_duration)) = (header_times(mp4, mdhd.start), header_times(mp4, mvhd.start));
        // `tkhd` has a track id and 4 reserved bytes between its times and its duration.
        let track_duration = if mp4.get(tkhd.start) == Some(&1) { (tkhd.start + 28, 8) } else { (tkhd.start + 20, 4) };
        // Every field is read before any is set, so a missing one leaves `mp4` as it was.
        let (media_scale, movie_scale) = (field(mp4, media_scale, 4)?.max(1), field(mp4, movie_scale, 4)?);
        let movie_length = field(mp4, movie_duration.0, movie_duration.1)?;
        field(mp4, media_duration.0, media_duration.1)?;
        field(mp4, track_duration.0, track_duration.1)?;
        let ticks = u32::try_from((u128::from(seconds.0) * u128::from(media_scale) + u128::from(seconds.1) / 2) / u128::from(seconds.1)).ok()?;
        // Rounded down into the movie's timescale, as muxide converts.
        let movie_ticks = u64::from(ticks) * movie_scale / media_scale;
        set(mp4, stts.start + 12, 4, u64::from(ticks));
        set(mp4, media_duration.0, media_duration.1, u64::from(ticks));
        set(mp4, track_duration.0, track_duration.1, movie_ticks);
        set(mp4, movie_duration.0, movie_duration.1, movie_length.max(movie_ticks));
        Some(())
    }

    /// Where an `mvhd` or `mdhd` box whose payload starts at `start` holds its 4-byte
    /// timescale, and its duration with its width in bytes. Version 1 widens the times
    /// before them and the duration to 8 bytes.
    fn header_times(mp4: &[u8], start: usize) -> (usize, (usize, usize)) {
        if mp4.get(start) == Some(&1) { (start + 20, (start + 24, 8)) } else { (start + 12, (start + 16, 4)) }
    }

    /// The big-endian number of `width` bytes at `at`, None past the end of `mp4`.
    fn field(mp4: &[u8], at: usize, width: usize) -> Option<u64> {
        Some(mp4.get(at..at.checked_add(width)?)?.iter().fold(0, |value, byte| value << 8 | u64::from(*byte)))
    }

    /// Writes `value` as the big-endian number of `width` bytes at `at`, which [`field`]
    /// has read, so it lies within `mp4`. A value too wide for the field keeps its low
    /// bytes, which a duration of a single frame never needs.
    fn set(mp4: &mut [u8], at: usize, width: usize, value: u64) {
        mp4[at..at + width].copy_from_slice(&value.to_be_bytes()[8 - width..]);
    }

    /// The first box of `kind` directly inside `within` of `mp4`, as its payload's range.
    fn child(mp4: &[u8], within: Range<usize>, kind: &[u8; 4]) -> Option<Range<usize>> {
        boxes(mp4, within).into_iter().find(|(found, _)| found == kind).map(|(_, payload)| payload)
    }

    /// The boxes directly inside `within` of `mp4`, each as its type and its payload's
    /// range, as ISO/IEC 14496-12 lays them out: a 32-bit size and a type, where a size of
    /// 1 puts a 64-bit size after the type and a size of 0 runs to the end. A box that
    /// runs past `within` ends the list.
    fn boxes(mp4: &[u8], within: Range<usize>) -> Vec<([u8; 4], Range<usize>)> {
        let mut found = Vec::new();
        let mut at = within.start;
        while let (Some(size), Some(kind)) = (field(mp4, at, 4), mp4.get(at + 4..at + 8)) {
            let (header, size) = match size {
                1 => (16, field(mp4, at + 8, 8)),
                0 => (8, u64::try_from(within.end - at).ok()),
                size => (8, Some(size)),
            };
            let end = size.and_then(|size| usize::try_from(size).ok()).filter(|&size| size >= header).and_then(|size| at.checked_add(size));
            let Some(end) = end.filter(|&end| end <= within.end) else { break };
            found.push((kind.try_into().expect("four bytes"), at + header..end));
            at = end;
        }
        found
    }

    #[cfg(feature = "opus")]
    mod opus {
        use rusty_opus::{Application, OpusEncoder};

        use crate::{record::Sound, sound::RATE};

        /// Samples per channel in an Opus packet: 20 ms, the length players expect.
        const PACKET: usize = 960;

        /// Opus packets, each with its start in seconds.
        type Packets = Vec<(f64, Vec<u8>)>;

        /// `sound` as Opus packets with their start in seconds. The last packet is padded
        /// with silence to full length.
        pub(in crate::record) fn packets(sound: &Sound) -> Result<Packets, Box<dyn std::error::Error>> {
            let mut encoder = OpusEncoder::new(RATE as i32, 2, Application::Audio)?;
            encoder.bitrate_bps = 128_000;
            let mut packet = [0u8; 4000];
            let mut packets = Vec::new();
            for (index, chunk) in sound.chunks(PACKET * 2)?.enumerate() {
                let mut frame = chunk?;
                frame.resize(PACKET * 2, 0.0);
                let len = encoder.encode(&frame, PACKET, &mut packet)?;
                packets.push(((index * PACKET) as f64 / f64::from(RATE), packet[..len].to_vec()));
            }
            Ok(packets)
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Mixer samples in one step at 60 a second: 800 stereo frames.
    #[cfg(feature = "audio")]
    const STEP: usize = 1600;

    /// Pins #63: the MP4 takes the frame time exactly, and the animated PNG the closest
    /// fraction of two 16-bit numbers, which is exact for the frame times that were exact
    /// before, 2/15 s for 1/7.5 s, and capped at 65,535 s. A frame time of zero plays at
    /// 1 ms a frame, as before. rav1e takes the exact fraction when its terms fit 32 bits,
    /// and the closest that does otherwise: 5.000000001 s is 5 + 1/1,000,000,000, whose
    /// best approximations within the bound are the semiconvergents (5t + 1) / t, closest
    /// at the largest t, 858,993,458.
    #[test]
    fn a_frame_time_becomes_exact_and_closest_fractions() {
        let cases = [
            (Duration::from_secs_f64(1.0 / 60.0), (16_666_667, 1_000_000_000), (1, 60)),
            (Duration::from_secs_f64(1.0 / 30.0), (33_333_333, 1_000_000_000), (1, 30)),
            (Duration::from_secs_f64(1.0 / 144.0), (1_736_111, 250_000_000), (1, 144)),
            (Duration::from_millis(40), (1, 25), (1, 25)),
            (Duration::from_secs_f64(1.0 / 7.5), (133_333_333, 1_000_000_000), (2, 15)),
            (Duration::from_millis(1500), (3, 2), (3, 2)),
            (Duration::from_secs(70), (70, 1), (70, 1)),
            (Duration::from_secs(100_000), (100_000, 1), (u16::MAX, 1)),
            (Duration::from_nanos(1), (1, 1_000_000_000), (1, u16::MAX)),
            (Duration::ZERO, (1, 1000), (1, 1000)),
        ];
        for (frame_time, exact, apng) in cases {
            assert_eq!(FrameRate::of(frame_time), FrameRate { exact, rav1e: exact, apng }, "{frame_time:?}");
        }
        let rate = FrameRate::of(Duration::from_nanos(5_000_000_001));
        assert_eq!((rate.exact, rate.rav1e, rate.apng), ((5_000_000_001, 1_000_000_000), (4_294_967_291, 858_993_458), (5, 1)));
    }

    /// The closest 16-bit fraction is the closest of every fraction with a denominator
    /// up to 65,535, checked by brute force on values whose continued fractions run past
    /// the bounds.
    #[test]
    fn the_closest_fraction_beats_every_other() {
        for (p, q) in [(133_333_333u128, 1_000_000_000u128), (314_159_265, 100_000_000), (16_666_667, 1_000_000_000), (1_234_567, 1_000_000), (999_999_999, 1_000_000_000)] {
            let (n, d) = closest_fraction(p, q, u128::from(u16::MAX));
            let off = |n: u128, d: u128| (n * q).abs_diff(p * d) as f64 / (d * q) as f64;
            let found = off(n, d);
            for d in 1..=u128::from(u16::MAX) {
                // The closest numerator for this denominator rounds `p d / q`.
                let n = ((p * d + q / 2) / q).clamp(1, u128::from(u16::MAX));
                assert!(found <= off(n, d), "{p}/{q}: {n}/{d} beats the found fraction");
            }
        }
    }

    /// Pins #61: a recording's sound streams to its scratch file. Over a minute of steps
    /// at 60 a second, the sound waiting in memory stays below two steps' worth, the file
    /// holds every sample, and dropping the recording removes the file.
    #[cfg(feature = "audio")]
    #[test]
    fn a_long_recording_holds_its_sound_on_disk() {
        let out = crate::out::default_folder();
        std::fs::create_dir_all(&out).unwrap();
        let mut recording = Recording::start("long", &out, &[RecordingFormat::Wav], Duration::from_secs_f64(1.0 / 60.0), Some(Duration::ZERO)).unwrap();
        let step = vec![0.5; STEP];
        for _ in 0..3600 {
            recording.push(None).unwrap();
            recording.frames.keep_sound(&step).unwrap();
            let sound = recording.frames.sound.as_ref().expect("a WAV recording collects sound");
            let held = sound.file.writer.as_ref().expect("an open scratch file").buffer().len();
            assert!(held < 2 * STEP * 4, "{held} bytes of sound held in memory");
        }
        let frames = recording.into_frames().unwrap();
        let sound = frames.sound.as_ref().unwrap();
        assert_eq!(std::fs::metadata(&sound.file.path).unwrap().len(), 3600 * STEP as u64 * 4);
        let path = sound.file.path.clone();
        drop(frames);
        assert!(!path.exists(), "the sound's scratch file outlived its recording");
    }

    /// Pins #73's stretch: each output frame interpolates between the input frames either
    /// side of where it falls and holds the last, a squeeze skips frames, and a step
    /// without sound fills its time with silence.
    #[cfg(feature = "audio")]
    #[test]
    fn a_step_s_sound_stretches_to_its_frames() {
        let step = [1.0, -1.0, 3.0, -3.0];
        assert_eq!(stretch(&step, 4), [1.0, -1.0, 2.0, -2.0, 3.0, -3.0, 3.0, -3.0]);
        assert_eq!(stretch(&[1.0, 1.0, 2.0, 2.0, 3.0, 3.0, 4.0, 4.0], 2), [1.0, 1.0, 3.0, 3.0]);
        assert_eq!(stretch(&[], 3), [0.0; 6]);
        assert_eq!(stretch(&step, 0), [0.0; 0]);
    }

    /// Pins a review finding on #61: two recordings of one name in one folder keep their
    /// frames in files of their own, and the second's start leaves the first's alone.
    #[test]
    fn recordings_of_one_name_keep_their_own_frames() {
        let out = crate::out::default_folder();
        std::fs::create_dir_all(&out).unwrap();
        let start = || Recording::start("twin", &out, &[RecordingFormat::AnimatedPng], Duration::from_secs_f64(1.0 / 60.0), None).unwrap();
        let mut first = start();
        first.frames.pictures.as_mut().expect("an animated PNG keeps frames").write(&[1, 2, 3, 4]).unwrap();
        let second = start();
        let path = |recording: &Recording| recording.frames.pictures.as_ref().unwrap().path.clone();
        assert_ne!(path(&first), path(&second));
        drop(second);
        let first = first.into_frames().unwrap();
        assert_eq!(std::fs::read(&first.pictures.as_ref().unwrap().path).unwrap(), [1, 2, 3, 4], "the second recording touched the first's frames");
    }

    /// Pins #61: only a format that writes sound makes a recording collect it.
    #[cfg(feature = "audio")]
    #[test]
    fn only_a_format_with_sound_collects_it() {
        let out = crate::out::default_folder();
        std::fs::create_dir_all(&out).unwrap();
        let cases = [
            (vec![RecordingFormat::AnimatedPng], false),
            (vec![RecordingFormat::AnimatedPng, RecordingFormat::Wav], true),
            #[cfg(feature = "av1")]
            (vec![RecordingFormat::Mp4], cfg!(feature = "opus")),
        ];
        let frame_time = Duration::from_secs_f64(1.0 / 60.0);
        for (formats, collects) in cases {
            let recording = Recording::start("which", &out, &formats, frame_time, Some(Duration::ZERO)).unwrap();
            assert_eq!(recording.frames.sound.is_some(), collects, "{formats:?}");
        }
        let without_mixer = Recording::start("which", &out, &[RecordingFormat::AnimatedPng, RecordingFormat::Wav], frame_time, None).unwrap();
        assert!(without_mixer.frames.sound.is_none(), "sound collected without a mixer");
    }
}
