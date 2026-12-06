//! Recordings, exercised on Meadow through the public API only.

use std::{fs::File, io::BufReader, path::Path};

use bevy::prelude::*;
use bevy_birdwatch::{headless, Crop, DriveError, Driver, Lockstep, RecordingFormat, Select, ShotOptions};

use meadow::Screen;

mod common;

use common::playing;

/// Every frame of an animated PNG, with its delay as a fraction of a second.
fn apng_frames(path: &Path) -> (Vec<Vec<u8>>, Vec<(u16, u16)>) {
    let mut reader = png::Decoder::new(BufReader::new(File::open(path).unwrap())).read_info().unwrap();
    let count = reader.info().animation_control().expect("an animated PNG").num_frames;
    let (mut frames, mut delays) = (Vec::new(), Vec::new());
    for _ in 0..count {
        let mut buf = vec![0; reader.output_buffer_size().unwrap()];
        reader.next_frame(&mut buf).unwrap();
        let control = reader.info().frame_control().unwrap();
        delays.push((control.delay_num, control.delay_den));
        frames.push(buf);
    }
    (frames, delays)
}

/// What `ffprobe`, from FFmpeg, prints for `path` asked with `args`.
fn ffprobe(path: &Path, args: &[&str]) -> String {
    let probe = std::process::Command::new("ffprobe").args(["-v", "error"]).args(args).arg(path).output().expect("ffprobe, from FFmpeg, to check the recording");
    String::from_utf8_lossy(&probe.stdout).into_owned()
}

/// What `ffprobe` reads in `path`: codec, frames, and frame rate.
fn probe(path: &Path) -> String {
    ffprobe(path, &["-count_frames", "-show_entries", "stream=codec_name,nb_read_frames,avg_frame_rate", "-of", "default=nw=1"])
}

/// Pins recordings: 60 steps make an animated PNG of 60 frames, each shown for one
/// frame time, which ffprobe reads, and frame `k` is what a shot after step `k` shows.
#[test]
fn a_recording_keeps_every_step_s_frame() -> Result<(), DriveError> {
    let mut bw = playing()?;
    bw.step_until_drawn(600)?;
    bw.start_recording("walk")?;
    bw.keyboard().press(KeyCode::KeyD)?;
    bw.step(10)?;
    let tenth = bw.shot()?;
    bw.step(50)?;
    let files = bw.stop_recording()?;
    assert_eq!(files[0], bw.out().join("walk.png"));
    let (frames, delays) = apng_frames(&files[0]);
    assert_eq!(frames.len(), 60);
    assert!(delays.iter().all(|delay| *delay == (1, 60)), "delays: {:?}", &delays[..3]);
    assert!(frames[9] == *tenth.data.as_ref().unwrap(), "frame 10 differs from the shot after step 10");
    assert!(frames[0] != frames[59], "the player moved, so the frames differ");
    let probed = probe(&files[0]);
    assert!(probed.contains("codec_name=apng") && probed.contains("nb_read_frames=60") && probed.contains("avg_frame_rate=60/1"), "ffprobe: {probed}");
    Ok(())
}

/// Pins that a recording keeps each frame as it drew: recorded from the first step, every
/// frame equals a shot taken after the same step, the first frame too, which lacks Bevy's
/// shaders. Both read the frame back, and neither renders it again (#80).
#[test]
fn recorded_frames_are_as_complete_as_shots() -> Result<(), DriveError> {
    let mut bw = Driver::new(meadow::app(headless(DefaultPlugins.build(), default())))?;
    bw.world_mut().resource_mut::<NextState<Screen>>().set(Screen::Playing);
    bw.start_recording("start")?;
    let mut shots = Vec::new();
    for step in 1..=10 {
        bw.step(1)?;
        // The first frames lack pipelines, so the shots take them as they drew.
        let shot = bw.save_shot(&format!("step-{step}"), ShotOptions::default().undrawn())?;
        shots.push(image::open(shot).unwrap().to_rgba8().into_raw());
    }
    let files = bw.stop_recording()?;
    let (frames, _) = apng_frames(&files[0]);
    for (k, (frame, shot)) in frames.iter().zip(&shots).enumerate() {
        assert!(frame == shot, "frame {} differs from the shot after step {}", k + 1, k + 1);
    }
    Ok(())
}

/// Pins the frame rate a frame time gives: the closest fraction an animated PNG's two
/// 16-bit numbers hold, which keeps 1/30 s exact and plays 1/7.5 s at 2/15 s (#63).
#[test]
fn a_recording_plays_at_the_frame_rate() -> Result<(), DriveError> {
    for (frame_time, delay) in [(1.0 / 30.0, (1, 30)), (1.0 / 7.5, (2, 15))] {
        let mut bw = Driver::builder(meadow::app(headless(DefaultPlugins.build(), default()))).frame_time(std::time::Duration::from_secs_f64(frame_time)).build()?;
        bw.step(2)?;
        bw.start_recording("rate")?;
        bw.step(3)?;
        let files = bw.stop_recording()?;
        let (frames, delays) = apng_frames(&files[0]);
        assert_eq!((frames.len(), delays[0]), (3, delay));
    }
    Ok(())
}

/// Pins misuse: a second start and a stop without a start are errors, and a driver that
/// drops mid-recording still writes it.
#[test]
fn recording_misuse_and_drops() -> Result<(), DriveError> {
    let mut bw = playing()?;
    assert_eq!(bw.stop_recording().unwrap_err(), DriveError::NotRecording);
    bw.start_recording("dropped")?;
    assert_eq!(bw.start_recording("again").unwrap_err(), DriveError::AlreadyRecording);
    bw.step(4)?;
    let out = bw.out().to_path_buf();
    drop(bw);
    assert_eq!(apng_frames(&out.join("dropped.png")).0.len(), 4);
    let report = common::report(&out);
    let files: Vec<&str> = report["summary"]["files"].as_array().unwrap().iter().map(|f| f.as_str().unwrap()).collect();
    assert!(files.iter().any(|f| f.ends_with("dropped.png")), "{files:?}");
    Ok(())
}

/// Pins the `av1` feature: the recording also comes as AV1 video in an MP4 that
/// `ffprobe` reads.
#[cfg(feature = "av1")]
#[test]
fn a_recording_also_writes_av1_video() -> Result<(), DriveError> {
    let mut bw = playing()?;
    bw.start_recording("flight")?;
    bw.keyboard().hold(KeyCode::KeyW, 60)?;
    let files = bw.stop_recording()?;
    let mp4 = files.iter().find(|f| f.extension().is_some_and(|e| e == "mp4")).expect("an MP4");
    let probed = probe(mp4);
    assert!(probed.contains("codec_name=av1") && probed.contains("nb_read_frames=60") && probed.contains("avg_frame_rate=60/1"), "ffprobe: {probed}");
    Ok(())
}

/// Pins #63: an MP4 at a frame time that is not one over a whole number of seconds keeps
/// game time exactly. 75 frames of 1/7.5 s last 10 s, within one 20 ms Opus packet, and
/// with the `opus` feature its sound ends with it. At the millisecond the video lasted
/// 9.975 s.
#[cfg(any(feature = "av1", feature = "opus"))]
#[test]
fn an_mp4_keeps_exact_time() -> Result<(), DriveError> {
    let app = meadow::app(headless(DefaultPlugins.build(), default()));
    let mut bw = Driver::builder(app).frame_time(std::time::Duration::from_secs_f64(1.0 / 7.5)).recording_formats([RecordingFormat::Mp4]).build()?;
    bw.step(2)?;
    bw.start_recording("slow")?;
    bw.step(75)?;
    let files = bw.stop_recording()?;
    let streams = ffprobe(&files[0], &["-show_entries", "stream=codec_name,duration", "-of", "csv=p=0"]);
    let duration = |codec: &str| -> Option<f64> { streams.lines().find_map(|line| line.strip_prefix(codec)?.strip_prefix(',')?.parse().ok()) };
    let video = duration("av1").unwrap_or_else(|| panic!("no AV1 track: {streams}"));
    assert!((video - 10.0).abs() <= 0.02, "the video lasts {video} s: {streams}");
    #[cfg(feature = "opus")]
    {
        let sound = duration("opus").unwrap_or_else(|| panic!("no Opus track: {streams}"));
        assert!((sound - video).abs() <= 0.02, "the sound lasts {sound} s and the video {video} s");
    }
    Ok(())
}

/// Pins #11's rule that a driver must record in some format: an empty choice fails when
/// it is built.
#[test]
fn a_driver_needs_a_recording_format() {
    let built = Driver::builder(meadow::app(headless(DefaultPlugins.build(), default()))).recording_formats([]).build();
    assert_eq!(built.unwrap_err(), DriveError::NoRecordingFormat);
}

/// Pins #11: a driver set to MP4 only writes the MP4 and no animated PNG, which with real
/// game art runs to hundreds of MB.
#[cfg(feature = "av1")]
#[test]
fn a_driver_can_record_mp4_only() -> Result<(), DriveError> {
    use bevy_birdwatch::RecordingFormat;
    let mut bw = Driver::builder(meadow::app(headless(DefaultPlugins.build(), default()))).recording_formats([RecordingFormat::Mp4]).build()?;
    bw.step(2)?;
    bw.start_recording("only")?;
    bw.step(10)?;
    let files = bw.stop_recording()?;
    assert_eq!(files, [bw.out().join("only.mp4")]);
    assert!(!bw.out().join("only.png").exists());
    let probed = probe(&files[0]);
    assert!(probed.contains("codec_name=av1") && probed.contains("nb_read_frames=10"), "ffprobe: {probed}");
    Ok(())
}

/// A lockstep of a render-less server and two rendered meadows named `names`, the second
/// playing, so their views differ, each drawn.
fn lockstep_of_two_views(formats: &[RecordingFormat], names: [Option<&str>; 2]) -> Result<Lockstep, DriveError> {
    lockstep_of_views([formats, formats], names)
}

/// A lockstep as [`lockstep_of_two_views`] builds it, each view recording in its own
/// `formats`.
fn lockstep_of_views(formats: [&[RecordingFormat]; 2], names: [Option<&str>; 2]) -> Result<Lockstep, DriveError> {
    let mut server = App::new();
    server.add_plugins(MinimalPlugins);
    let view = |formats: &[RecordingFormat], name: Option<&str>| {
        let builder = Driver::builder(meadow::app(headless(DefaultPlugins.build(), default()))).recording_formats(formats.iter().copied());
        match name { Some(name) => builder.name(name), None => builder }.build()
    };
    let mut game = Lockstep::new([Driver::new(server)?, view(formats[0], names[0])?, view(formats[1], names[1])?]);
    game.driver(2).world_mut().resource_mut::<NextState<Screen>>().set(Screen::Playing);
    // A driver that never stepped has no frame to shoot.
    game.step(3)?;
    for rendered in [1, 2] { game.driver(rendered).step_until_drawn(600)?; }
    Ok(game)
}

/// Pins a lockstep recording (#23): a server without a renderer and two rendered drivers
/// record ten steps into one animated PNG in the first driver's folder, the two views side
/// by side with a 2-pixel divider, each half the frame its own driver showed, and no
/// per-driver files.
#[test]
fn a_lockstep_records_its_views_side_by_side() -> Result<(), DriveError> {
    let mut game = lockstep_of_two_views(&[RecordingFormat::AnimatedPng], [None, None])?;
    game.start_recording("match")?;
    game.step(10)?;
    let files = game.stop_recording()?;
    assert_eq!(files, [game[0].out().join("match.png")]);
    for view in [1, 2] { assert!(!game[view].out().join("match.png").exists(), "view {view} wrote its own file"); }
    let left = game.driver(1).shot()?;
    let shots = [left, game.driver(2).shot()?];
    let (frames, _) = apng_frames(&files[0]);
    assert_eq!(frames.len(), 10);
    let last = frames.last().unwrap();
    assert_eq!(last.len(), 2562 * 720 * 4, "two 1280-pixel views and a 2-pixel divider");
    assert_ne!(shots[0].data, shots[1].data, "the views differ");
    for (view, shot) in shots.iter().enumerate() {
        let shot = shot.data.as_ref().unwrap();
        for row in 0..720 {
            let stitched = &last[(row * 2562 + view * 1282) * 4..][..1280 * 4];
            assert!(stitched == &shot[row * 1280 * 4..][..1280 * 4], "row {row} of view {view} differs from its driver's shot");
        }
    }
    Ok(())
}

/// Pins a lockstep recording's MP4 (#23): ffprobe reads it as AV1 at the stitched size,
/// with every step's frame.
#[cfg(feature = "av1")]
#[test]
fn a_lockstep_records_one_mp4() -> Result<(), DriveError> {
    let mut game = lockstep_of_two_views(&[RecordingFormat::Mp4], [None, None])?;
    game.start_recording("match")?;
    game.step(10)?;
    let files = game.stop_recording()?;
    assert_eq!(files, [game[0].out().join("match.mp4")]);
    assert_eq!(ffprobe(&files[0], &["-show_entries", "stream=width,height", "-of", "csv=p=0"]).trim(), "2562,720");
    let probed = probe(&files[0]);
    assert!(probed.contains("codec_name=av1") && probed.contains("nb_read_frames=10"), "ffprobe: {probed}");
    Ok(())
}

/// Pins a lockstep dropped while recording (#23): it writes the stitched video before its
/// drivers drop, so no driver writes one of its own.
#[test]
fn a_dropped_lockstep_writes_its_recording() -> Result<(), DriveError> {
    let mut game = lockstep_of_two_views(&[RecordingFormat::AnimatedPng], [None, None])?;
    game.start_recording("dropped")?;
    game.step(3)?;
    let folders: Vec<_> = (0..3).map(|i| game[i].out().to_path_buf()).collect();
    drop(game);
    assert!(folders[0].join("dropped.png").exists(), "the lockstep wrote no stitched video");
    for view in [1, 2] { assert!(!folders[view].join("dropped.png").exists(), "view {view} wrote its own file"); }
    Ok(())
}

/// Pins labels (#25): drivers named `left` and `right` get a 24-pixel bar above their
/// views with white text in it, and under its bar each view is its driver's shot.
#[test]
fn named_views_get_labels() -> Result<(), DriveError> {
    let mut game = lockstep_of_two_views(&[RecordingFormat::AnimatedPng], [Some("left"), Some("right")])?;
    game.start_recording("labelled")?;
    game.step(3)?;
    let files = game.stop_recording()?;
    let left = game.driver(1).shot()?;
    let shots = [left, game.driver(2).shot()?];
    let (frames, _) = apng_frames(&files[0]);
    let last = frames.last().unwrap();
    assert_eq!(last.len(), 2562 * 744 * 4, "two 1280-pixel views under 24-pixel bars, and a divider");
    for (view, shot) in shots.iter().enumerate() {
        let shot = shot.data.as_ref().unwrap();
        let bar_has_white = (0..24).any(|row| (0..1280).any(|col| last[(row * 2562 + view * 1282 + col) * 4..][..3] == [255, 255, 255]));
        assert!(bar_has_white, "view {view}'s bar shows no label");
        for row in 0..720 {
            let stitched = &last[((row + 24) * 2562 + view * 1282) * 4..][..1280 * 4];
            assert!(stitched == &shot[row * 1280 * 4..][..1280 * 4], "row {row} of view {view} differs from its driver's shot");
        }
    }
    Ok(())
}

/// The `index`th tile of a burst sheet `columns` wide, of shots `width` by `height` with
/// 8-pixel gutters, as RGBA pixels.
fn tile(sheet: &image::RgbaImage, columns: u32, (width, height): (u32, u32), index: u32) -> Vec<u8> {
    let (x, y) = (8 + (index % columns) * (width + 8), 8 + (index / columns) * (height + 8));
    image::imageops::crop_imm(sheet, x, y, width, height).to_image().into_raw()
}

/// Pins #30: a burst of six shots ten steps apart tiles into one 3 by 2 sheet with 8-pixel
/// gutters, its first tile the frame before the burst stepped and its last the frame it
/// ended on. A centre crop keeps each shot's centre, and #74's region crop enlarged 3
/// times tiles six 300 by 510 tiles, the first of them that region of the frame before.
#[test]
fn a_burst_tiles_its_shots_into_one_sheet() -> Result<(), DriveError> {
    let mut bw = playing()?;
    bw.step_until_drawn(600)?;
    let first = bw.shot()?;
    bw.keyboard().press(KeyCode::KeyD)?;
    let path = bw.save_burst("walk", 10, 6, ShotOptions::default())?;
    let last = bw.shot()?;
    assert_eq!(path, bw.out().join("walk.png"));
    let sheet = image::open(&path).unwrap().to_rgba8();
    assert_eq!(sheet.dimensions(), (3 * 1280 + 4 * 8, 2 * 720 + 3 * 8));
    assert!(tile(&sheet, 3, (1280, 720), 0) == *first.data.as_ref().unwrap(), "the first tile is not the frame before the burst");
    assert!(tile(&sheet, 3, (1280, 720), 5) == *last.data.as_ref().unwrap(), "the last tile is not the frame the burst ended on");
    assert!(tile(&sheet, 3, (1280, 720), 0) != tile(&sheet, 3, (1280, 720), 5), "the player walked, so the tiles differ");
    let cropped = image::open(bw.save_burst("crop", 5, 2, ShotOptions::default().crop(Crop::Centre(UVec2::new(640, 360))))?).unwrap().to_rgba8();
    assert_eq!(cropped.dimensions(), (2 * 640 + 3 * 8, 360 + 2 * 8));
    let before = image::open(bw.save_shot("before-door", ShotOptions::default())?).unwrap().to_rgba8();
    let door = ShotOptions::default().crop(Crop::region(310, 495, 100, 170)).scale(3);
    let doors = image::open(bw.save_burst("door", 5, 6, door)?).unwrap().to_rgba8();
    assert_eq!(doors.dimensions(), (932, 1044), "3 by 2 tiles of 300 by 510 with 8-pixel gutters");
    let first = tile(&doors, 3, (300, 510), 0);
    let expected: Vec<u8> = (0..510).flat_map(|y| (0..300).map(move |x| (x, y))).flat_map(|(x, y)| before.get_pixel(310 + x / 3, 495 + y / 3).0).collect();
    assert!(first == expected, "the first tile is not the region of the frame before, enlarged");
    Ok(())
}

/// The samples of a 16-bit stereo WAV, left channel only, as -1 to 1.
fn wav_left(bytes: &[u8]) -> Vec<f32> {
    assert_eq!(&bytes[..4], b"RIFF", "not a WAV");
    let data = bytes.windows(4).position(|w| w == b"data").expect("a data chunk") + 8;
    bytes[data..].as_chunks::<4>().0.iter().map(|frame| f32::from(i16::from_le_bytes([frame[0], frame[1]])) / 32767.0).collect()
}

/// Records meadow from the menu through a click on PLAY, which sounds a 440 Hz tone, in
/// `format`, and returns the file's path.
fn record_the_play_tone(format: RecordingFormat) -> Result<std::path::PathBuf, DriveError> {
    let mut bw = Driver::builder(meadow::app(headless(DefaultPlugins.build(), default()))).recording_formats([format]).build()?;
    bw.step(3)?;
    bw.start_recording("tone")?;
    bw.step(5)?;
    // A click is three steps, and Bevy's picking clicks on the release, the third.
    bw.click(Select::id("play"))?;
    bw.step(30)?;
    let files = bw.stop_recording()?;
    assert_eq!(files.len(), 1);
    Ok(files[0].clone())
}

/// Pins #37: a recording keeps the sound the run plays in step with its frames. The tone
/// PLAY sounds starts with the frame of the click, the recording's eighth: the WAV is
/// exactly silent for the seven frames before, 800 samples each at 48 kHz and 60 frames a
/// second, and carries 440 Hz after. The sound depends on frames alone, so two runs write
/// the same bytes.
#[test]
fn a_recording_keeps_the_sound_in_step_with_its_frames() -> Result<(), DriveError> {
    let bytes = std::fs::read(record_the_play_tone(RecordingFormat::Wav)?).unwrap();
    let left = wav_left(&bytes);
    assert_eq!(left.len(), 38 * 800, "one frame time of samples per step");
    assert!(left[..7 * 800].iter().all(|s| *s == 0.0), "sound before the click");
    let tone = &left[7 * 800..7 * 800 + 9600];
    assert!(tone.iter().any(|s| s.abs() > 0.1), "no tone after the click");
    let crossings = rising(tone);
    assert!((86..=90).contains(&crossings), "{crossings} rising crossings in 0.2 s, not about 88 for 440 Hz");
    assert!(bytes == std::fs::read(record_the_play_tone(RecordingFormat::Wav)?).unwrap(), "two runs wrote different sound");
    Ok(())
}

/// Rising zero crossings in `samples`, about a tone's frequency per second of them.
fn rising(samples: &[f32]) -> usize {
    samples.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count()
}

/// Pins #37's sink: game code controls a playing sound through Bevy's
/// `AudioSinkPlayback`, as on a device. Doubling its speed doubles its pitch, and pausing
/// it silences it.
#[test]
fn a_recorded_sound_answers_its_sink() -> Result<(), DriveError> {
    use bevy::audio::{AudioPlayer, AudioSinkPlayback, Pitch, PlaybackSettings};
    use bevy_birdwatch::RecordedAudioSink;
    let mut bw = Driver::builder(meadow::app(headless(DefaultPlugins.build(), default()))).recording_formats([RecordingFormat::Wav]).build()?;
    bw.step(1)?;
    let pitch = bw.world_mut().resource_mut::<Assets<bevy::audio::Pitch>>().add(Pitch::new(440.0, std::time::Duration::from_secs(2)));
    let sound = bw.world_mut().spawn((AudioPlayer(pitch), PlaybackSettings::ONCE)).id();
    bw.start_recording("sink")?;
    bw.step(12)?;
    bw.world().get::<RecordedAudioSink>(sound).expect("a sink on the playing sound").set_speed(2.0);
    bw.step(12)?;
    bw.world().get::<RecordedAudioSink>(sound).unwrap().pause();
    bw.step(12)?;
    let left = wav_left(&std::fs::read(&bw.stop_recording()?[0]).unwrap());
    let fifth = 9600;
    assert!((86..=90).contains(&rising(&left[..fifth])), "{} crossings at normal speed", rising(&left[..fifth]));
    assert!((174..=178).contains(&rising(&left[fifth..2 * fifth])), "{} crossings at double speed", rising(&left[fifth..2 * fifth]));
    assert!(left[2 * fifth..].iter().all(|s| *s == 0.0), "sound while paused");
    Ok(())
}

/// Pins #37's Opus track: with the `opus` feature, the MP4 carries the sound, which ffprobe
/// reads as Opus lasting as long as the video, 38 frames at 60 a second.
#[cfg(feature = "opus")]
#[test]
fn an_mp4_carries_the_sound_as_opus() -> Result<(), DriveError> {
    let mp4 = record_the_play_tone(RecordingFormat::Mp4)?;
    let streams = ffprobe(&mp4, &["-show_entries", "stream=codec_name,duration", "-of", "csv=p=0"]);
    let audio = streams.lines().find(|line| line.starts_with("opus,")).unwrap_or_else(|| panic!("no Opus track: {streams}"));
    let seconds: f64 = audio.trim_start_matches("opus,").parse().unwrap();
    assert!((seconds - 38.0 / 60.0).abs() < 0.03, "the Opus track lasts {seconds} s: {streams}");
    Ok(())
}

/// The scratch files in `out`, hidden files a recording keeps there while it runs, sorted,
/// each as `.<recording>.<kind>`: the part between, which keeps recordings of one name
/// apart, is left out.
fn scratch_files(out: &Path) -> Vec<String> {
    let names = std::fs::read_dir(out).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).filter(|name| name.starts_with('.'));
    let mut kinds: Vec<String> = names
        .map(|name| {
            let parts: Vec<&str> = name.split('.').collect();
            format!(".{}.{}", parts[1], parts[parts.len() - 1])
        })
        .collect();
    kinds.sort();
    kinds
}

/// Pins #61: a recording streams its sound to a scratch file only when one of its formats
/// writes sound, and leaves no scratch file behind once stopped or dropped.
#[test]
fn a_recording_collects_sound_only_for_a_format_that_writes_it() -> Result<(), DriveError> {
    let cases = [(vec![RecordingFormat::AnimatedPng], vec![".clip.frames"]), (vec![RecordingFormat::AnimatedPng, RecordingFormat::Wav], vec![".clip.frames", ".clip.sound"])];
    for (formats, scratch) in cases {
        let mut bw = Driver::builder(meadow::app(headless(DefaultPlugins.build(), default()))).recording_formats(formats.iter().copied()).build()?;
        bw.step(1)?;
        bw.start_recording("clip")?;
        bw.step(2)?;
        assert_eq!(scratch_files(bw.out()), scratch, "while recording {formats:?}");
        bw.stop_recording()?;
        assert_eq!(scratch_files(bw.out()), Vec::<String>::new(), "after stopping {formats:?}");
        bw.start_recording("dropped")?;
        bw.step(1)?;
        let out = bw.out().to_path_buf();
        drop(bw);
        assert_eq!(scratch_files(&out), Vec::<String>::new(), "after dropping {formats:?}");
    }
    Ok(())
}

/// The sound of `mp4`'s audio track, decoded by `ffmpeg` to 16-bit mono.
#[cfg(feature = "opus")]
fn decoded_sound(mp4: &Path) -> Vec<i16> {
    let decoded = std::process::Command::new("ffmpeg").args(["-v", "error", "-i"]).arg(mp4).args(["-map", "0:a", "-ac", "1", "-f", "s16le", "-"]).output().expect("ffmpeg, to decode the sound");
    assert!(decoded.status.success(), "ffmpeg: {}", String::from_utf8_lossy(&decoded.stderr));
    decoded.stdout.as_chunks::<2>().0.iter().map(|sample| i16::from_le_bytes(*sample)).collect()
}

/// Pins #61's stitched sound: a lockstep's MP4 carries its first view's sound, read from
/// that view's scratch file. Only the first view plays a tone, so a silent track would
/// mean another view's sound, or none.
#[cfg(feature = "opus")]
#[test]
fn a_lockstep_mp4_carries_the_first_view_s_sound() -> Result<(), DriveError> {
    use bevy::audio::{AudioPlayer, Pitch, PlaybackSettings};
    let mut game = lockstep_of_two_views(&[RecordingFormat::Mp4], [None, None])?;
    {
        let mut first = game.driver(1);
        let tone = first.world_mut().resource_mut::<Assets<Pitch>>().add(Pitch::new(440.0, std::time::Duration::from_secs(2)));
        first.world_mut().spawn((AudioPlayer(tone), PlaybackSettings::ONCE));
    }
    game.start_recording("match")?;
    game.step(30)?;
    let files = game.stop_recording()?;
    let sound = decoded_sound(&files[0]);
    let seconds = sound.len() as f64 / 48_000.0;
    assert!((seconds - 0.5).abs() < 0.03, "the sound lasts {seconds} s, not the video's 0.5 s");
    let loudest = sound.iter().map(|sample| sample.unsigned_abs()).max().unwrap_or(0);
    assert!(loudest > 3000, "the first view's tone is missing, the loudest sample is {loudest}");
    for view in [1, 2] { assert_eq!(scratch_files(game[view].out()), Vec::<String>::new(), "view {view} kept a scratch file"); }
    Ok(())
}

/// A dedicated server's app: `MinimalPlugins` with no renderer, and with `sound` Bevy's
/// assets and `AudioPlugin`, which `headless` swaps for birdwatch's mixer.
fn server(sound: bool) -> App {
    let mut app = App::new();
    if sound {
        let plugins = MinimalPlugins.build().add(bevy::asset::AssetPlugin::default()).add(bevy::audio::AudioPlugin::default());
        app.add_plugins(headless(plugins, default()));
    } else {
        app.add_plugins(MinimalPlugins);
    }
    app
}

/// Pins #62: a `MinimalPlugins` server without a renderer records its sound as a WAV
/// alone, one frame time of samples per step, 800 stereo frames at 60 a second, and its
/// tone sounds in it.
#[test]
fn a_server_without_a_renderer_records_its_sound() -> Result<(), DriveError> {
    use bevy::audio::{AudioPlayer, Pitch, PlaybackSettings};
    let mut bw = Driver::builder(server(true)).recording_formats([RecordingFormat::Wav]).build()?;
    bw.step(2)?;
    let tone = bw.world_mut().resource_mut::<Assets<Pitch>>().add(Pitch::new(440.0, std::time::Duration::from_secs(2)));
    bw.world_mut().spawn((AudioPlayer(tone), PlaybackSettings::ONCE));
    bw.start_recording("server")?;
    bw.step(12)?;
    let files = bw.stop_recording()?;
    assert_eq!(files, [bw.out().join("server.wav")]);
    let left = wav_left(&std::fs::read(&files[0]).unwrap());
    assert_eq!(left.len(), 12 * 800, "one frame time of samples per step");
    assert!((86..=90).contains(&rising(&left)), "{} crossings in 0.2 s, not about 88 for 440 Hz", rising(&left));
    Ok(())
}

/// Pins #62: a recording that writes only the WAV keeps no frames on a rendered app
/// either, so its only scratch file holds the sound.
#[test]
fn a_wav_only_recording_keeps_no_frames() -> Result<(), DriveError> {
    let mut bw = Driver::builder(meadow::app(headless(DefaultPlugins.build(), default()))).recording_formats([RecordingFormat::Wav]).build()?;
    bw.step(1)?;
    bw.start_recording("sound")?;
    bw.step(3)?;
    assert_eq!(scratch_files(bw.out()), [".sound.sound"]);
    let files = bw.stop_recording()?;
    assert_eq!(wav_left(&std::fs::read(&files[0]).unwrap()).len(), 3 * 800);
    Ok(())
}

/// Pins #62's failures: the WAV alone on an app without birdwatch's mixer has nothing to
/// keep and fails to start, while a picture format still needs a renderer, and a
/// recording of no step still writes nothing.
#[test]
fn a_recording_needs_something_to_keep() -> Result<(), DriveError> {
    let mut silent = Driver::builder(server(false)).recording_formats([RecordingFormat::Wav]).build()?;
    let error = silent.start_recording("nothing").unwrap_err();
    assert_eq!(error, DriveError::NoSound);
    assert!(error.to_string().contains("no sound"), "{error}");
    assert!(scratch_files(silent.out()).is_empty(), "a failed start left {:?}", scratch_files(silent.out()));
    let mut unrendered = Driver::builder(server(true)).recording_formats([RecordingFormat::AnimatedPng, RecordingFormat::Wav]).build()?;
    assert_eq!(unrendered.start_recording("picture").unwrap_err(), DriveError::NoRenderer);
    for formats in [vec![RecordingFormat::AnimatedPng, RecordingFormat::Wav], vec![RecordingFormat::Wav]] {
        let mut bw = Driver::builder(meadow::app(headless(DefaultPlugins.build(), default()))).recording_formats(formats.iter().copied()).build()?;
        bw.start_recording("empty")?;
        assert_eq!(bw.stop_recording()?, Vec::<std::path::PathBuf>::new(), "{formats:?}");
    }
    Ok(())
}

/// Pins #73: a recording keeps the frame rate it started with when the frame time changes
/// on its way. Started at 1/60 s and slowed to 1/600 s halfway, it keeps one frame per
/// step, every frame at 1/60 s, and its WAV lasts exactly as long as its frames. The
/// slowed half's sound is the game's 0.02 s stretched over 0.2 s, so its 440 Hz tone
/// sounds at 44 Hz.
#[test]
fn a_slowed_recording_plays_in_slow_motion() -> Result<(), DriveError> {
    use bevy::audio::{AudioPlayer, Pitch, PlaybackSettings};
    let app = meadow::app(headless(DefaultPlugins.build(), default()));
    let mut bw = Driver::builder(app).recording_formats([RecordingFormat::AnimatedPng, RecordingFormat::Wav]).build()?;
    bw.step(1)?;
    let tone = bw.world_mut().resource_mut::<Assets<Pitch>>().add(Pitch::new(440.0, std::time::Duration::from_secs(2)));
    bw.world_mut().spawn((AudioPlayer(tone), PlaybackSettings::ONCE));
    bw.start_recording("slow")?;
    bw.step(12)?;
    bw.set_frame_time(std::time::Duration::from_secs_f64(1.0 / 600.0));
    bw.step(12)?;
    let files = bw.stop_recording()?;
    let (frames, delays) = apng_frames(&files[0]);
    assert_eq!(frames.len(), 24, "one frame per step");
    assert!(delays.iter().all(|delay| *delay == (1, 60)), "delays: {delays:?}");
    let left = wav_left(&std::fs::read(&files[1]).unwrap());
    assert_eq!(left.len(), 24 * 800, "the sound lasts as long as the frames");
    let (normal, slowed) = left.split_at(12 * 800);
    assert!((86..=90).contains(&rising(normal)), "{} crossings at 1/60 s", rising(normal));
    assert!((7..=10).contains(&rising(slowed)), "{} crossings in the slowed half, not about 9 for 44 Hz", rising(slowed));
    Ok(())
}

/// The stereo frames of a 16-bit stereo WAV.
fn wav_frames(path: &Path) -> usize {
    wav_left(&std::fs::read(path).unwrap()).len()
}

/// Pins a review finding on #61: two drivers that record under one name into one folder
/// keep their sound apart. Their scratch files shared a path, so the second start emptied
/// the first's sound, and the second stop wrote a WAV of no samples.
#[test]
fn recordings_of_one_name_in_one_folder_keep_their_own_sound() -> Result<(), DriveError> {
    let out = std::env::temp_dir().join(format!("birdwatch-one-folder-{}", std::process::id()));
    let driver = || Driver::builder(server(true)).out(&out).recording_formats([RecordingFormat::Wav]).build();
    let (mut first, mut second) = (driver()?, driver()?);
    first.start_recording("clip")?;
    first.step(3)?;
    second.start_recording("clip")?;
    second.step(2)?;
    first.step(1)?;
    assert_eq!(wav_frames(&first.stop_recording()?[0]), 4 * 800, "the first driver's sound");
    assert_eq!(wav_frames(&second.stop_recording()?[0]), 2 * 800, "the second driver's sound");
    drop((first, second));
    std::fs::remove_dir_all(&out).ok();
    Ok(())
}

/// Pins a review finding on #62: a lockstep recording whose stitched output writes
/// pictures needs frames from every view, and a view whose driver records only the WAV
/// keeps none. Its start fails and starts no recording, where the stop used to fail after
/// both views had recorded.
#[test]
fn a_lockstep_recording_needs_frames_from_every_view() -> Result<(), DriveError> {
    let mut game = lockstep_of_views([&[RecordingFormat::AnimatedPng], &[RecordingFormat::Wav]], [None, None])?;
    assert_eq!(game.start_recording("match").unwrap_err(), DriveError::ViewKeepsNoFrames { driver: 2 });
    for view in [1, 2] { assert!(scratch_files(game[view].out()).is_empty(), "view {view} kept {:?}", scratch_files(game[view].out())); }
    assert_eq!(game.stop_recording().unwrap_err(), DriveError::NotRecording);
    // A stitched WAV needs only the first view's sound.
    let mut sound_first = lockstep_of_views([&[RecordingFormat::Wav], &[RecordingFormat::AnimatedPng]], [None, None])?;
    sound_first.start_recording("match")?;
    sound_first.step(2)?;
    assert_eq!(wav_frames(&sound_first.stop_recording()?[0]), 2 * 800);
    Ok(())
}

/// Pins a review finding on #61: a stitched recording ends with its shortest view, and so
/// does its sound. The first view kept one step more, as when its app exited during a
/// lockstep step and the view after it did not step, and the WAV held that step's sound
/// too.
#[test]
fn a_stitched_recording_s_sound_ends_with_its_frames() -> Result<(), DriveError> {
    let formats = [RecordingFormat::AnimatedPng, RecordingFormat::Wav];
    let mut game = lockstep_of_views([&formats, &formats], [None, None])?;
    game.start_recording("match")?;
    game.step(2)?;
    game.driver(1).world_mut().write_message(AppExit::Success);
    assert!(matches!(game.step(1).unwrap_err(), DriveError::AppExited { .. }));
    let files = game.stop_recording()?;
    assert_eq!(apng_frames(&files[0]).0.len(), 2, "the shorter view's frames");
    assert_eq!(wav_frames(&files[1]), 2 * 800, "the sound of the stitched frames");
    Ok(())
}

/// Pins a review finding on #63: a recording started at a frame time of zero plays each
/// step for 1 ms, and its sound lasts as long. Three steps after the clock went back to
/// 1/60 s kept 3 ms of frames and no sound.
#[test]
fn a_recording_at_frame_time_zero_keeps_1_ms_of_sound_per_step() -> Result<(), DriveError> {
    let mut bw = Driver::builder(server(true)).frame_time(std::time::Duration::ZERO).recording_formats([RecordingFormat::Wav]).build()?;
    bw.step(1)?;
    bw.start_recording("frozen")?;
    bw.set_frame_time(std::time::Duration::from_secs_f64(1.0 / 60.0));
    bw.step(3)?;
    assert_eq!(wav_frames(&bw.stop_recording()?[0]), 3 * 48);
    Ok(())
}

/// Pins a review finding on #62: a recording holds 48 stereo frames of sound per
/// millisecond exactly. Nine steps of 1 ms held 431, since the time counted in floating
/// point fell short of 9 ms.
#[test]
fn a_recording_holds_48_frames_of_sound_per_millisecond() -> Result<(), DriveError> {
    let mut bw = Driver::builder(server(true)).frame_time(std::time::Duration::from_millis(1)).recording_formats([RecordingFormat::Wav]).build()?;
    bw.start_recording("short")?;
    bw.step(9)?;
    assert_eq!(wav_frames(&bw.stop_recording()?[0]), 9 * 48);
    Ok(())
}

/// Pins a review finding on #11's error handling: a format that cannot be written does not
/// stop the others. A folder in the animated PNG's place fails the stop, and the WAV is
/// still written and listed in the report.
#[test]
fn a_format_that_fails_leaves_the_others_written() -> Result<(), DriveError> {
    let mut bw = Driver::builder(meadow::app(headless(DefaultPlugins.build(), default()))).recording_formats([RecordingFormat::AnimatedPng, RecordingFormat::Wav]).build()?;
    bw.step(1)?;
    bw.start_recording("clip")?;
    bw.step(3)?;
    std::fs::create_dir_all(bw.out().join("clip.png")).unwrap();
    let error = bw.stop_recording().unwrap_err();
    assert!(error.to_string().contains("clip.png"), "{error}");
    assert_eq!(wav_frames(&bw.out().join("clip.wav")), 3 * 800);
    assert!(scratch_files(bw.out()).is_empty(), "{:?}", scratch_files(bw.out()));
    let out = bw.out().to_path_buf();
    drop(bw);
    let report = common::report(&out);
    let files: Vec<&str> = report["summary"]["files"].as_array().unwrap().iter().map(|f| f.as_str().unwrap()).collect();
    assert!(files.iter().any(|f| f.ends_with("clip.wav")), "{files:?}");
    assert!(!files.iter().any(|f| f.ends_with("clip.png")), "{files:?}");
    Ok(())
}

/// The duration of `mp4`'s track of `codec`, in seconds, as ffprobe reads it.
#[cfg(any(feature = "av1", feature = "opus"))]
fn track_seconds(mp4: &Path, codec: &str) -> f64 {
    let streams = ffprobe(mp4, &["-show_entries", "stream=codec_name,duration", "-of", "csv=p=0"]);
    streams.lines().find_map(|line| line.strip_prefix(codec)?.strip_prefix(',')?.parse().ok()).unwrap_or_else(|| panic!("no {codec} track: {streams}"))
}

/// Pins a review finding on #63: a frame time whose exact fraction of a second has terms
/// past rav1e's 32-bit limit still records. At 5.000000001 s rav1e refused the time base.
#[cfg(any(feature = "av1", feature = "opus"))]
#[test]
fn an_mp4_records_at_a_frame_time_rav1e_cannot_hold_exactly() -> Result<(), DriveError> {
    let app = meadow::app(headless(DefaultPlugins.build(), default()));
    let mut bw = Driver::builder(app).frame_time(std::time::Duration::from_nanos(5_000_000_001)).recording_formats([RecordingFormat::Mp4]).build()?;
    bw.step(1)?;
    bw.start_recording("long")?;
    bw.step(2)?;
    let files = bw.stop_recording()?;
    let probed = probe(&files[0]);
    assert!(probed.contains("codec_name=av1") && probed.contains("nb_read_frames=2"), "ffprobe: {probed}");
    let video = track_seconds(&files[0], "av1");
    assert!((video - 10.0).abs() <= 0.001, "the video lasts {video} s");
    Ok(())
}

/// Pins a review finding on the MP4: a recording of one step plays that step for its frame
/// time. The muxer gave the last frame one 90 kHz tick when no frame followed it, so a
/// step of 1 s made a video of 11 µs, beside 1 s of sound with the `opus` feature.
#[cfg(any(feature = "av1", feature = "opus"))]
#[test]
fn an_mp4_of_one_step_lasts_its_frame_time() -> Result<(), DriveError> {
    let app = meadow::app(headless(DefaultPlugins.build(), default()));
    let mut bw = Driver::builder(app).frame_time(std::time::Duration::from_secs(1)).recording_formats([RecordingFormat::Mp4]).build()?;
    bw.step(1)?;
    bw.start_recording("one")?;
    bw.step(1)?;
    let files = bw.stop_recording()?;
    let format = ffprobe(&files[0], &["-show_entries", "format=duration", "-of", "csv=p=0"]);
    let video = track_seconds(&files[0], "av1");
    assert!((video - 1.0).abs() <= 0.001, "the video lasts {video} s, the file {format}");
    assert!((format.trim().parse::<f64>().unwrap() - 1.0).abs() <= 0.03, "the file lasts {format} s");
    Ok(())
}
