//! Sound in driven runs: an offline player in place of Bevy's audio device, which mixes
//! exactly one frame time of samples per step, so a recording keeps the sound in step
//! with its frames on any machine (#37).

use std::{
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};

use bevy::{
    audio::{AudioPlayer, AudioSinkPlayback, Decodable, GlobalVolume, PlaybackMode, PlaybackSettings, SeekError, Source, Volume},
    prelude::*,
};

use crate::lock;

/// The sample rate sounds are mixed at, the rate MP4's Opus tracks always use.
pub(crate) const RATE: u32 = 48_000;

/// The systems that start sounds, which mixing follows.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
struct StartSounds;

/// Registers a game's own sound type for driven runs, where Bevy's `AudioPlugin`, and
/// with it `add_audio_source`, is absent.
pub trait AddRecordedAudioSource {
    /// Registers `T` as an asset and plays every `AudioPlayer<T>` through the driven run's
    /// mixer, as `add_audio_source` plays it through Bevy's device. A game calls it in
    /// place of `add_audio_source` when `AudioPlugin` is absent. Without birdwatch's
    /// `audio` feature in the app, as outside a driven run, it only registers the asset.
    fn add_recorded_audio_source<T: Decodable + Asset>(&mut self) -> &mut Self;
}

impl AddRecordedAudioSource for App {
    fn add_recorded_audio_source<T: Decodable + Asset>(&mut self) -> &mut Self {
        self.init_asset::<T>();
        if self.world().contains_resource::<Mixer>() { self.add_systems(PostUpdate, start::<T>.in_set(StartSounds)); }
        self
    }
}

/// Plays sounds in a driven run: registers Bevy's sound assets with their mixer, and
/// mixes every step's sound for recordings to keep.
pub(crate) fn install(app: &mut App) {
    app.init_resource::<Mixer>()
        .add_systems(PostUpdate, mix.after(StartSounds))
        .add_systems(PostUpdate, (start::<bevy::audio::AudioSource>, start::<bevy::audio::Pitch>).in_set(StartSounds));
}

/// The sound a driven run plays: the sounds playing, and what the last step mixed.
#[derive(Resource, Default)]
pub(crate) struct Mixer {
    /// A sound's decoder is `Send` but not `Sync`, which a resource must be.
    voices: Mutex<Vec<Voice>>,
    /// Stereo frames mixed since the run began.
    mixed: u64,
    /// The last step's sound, interleaved stereo at [`RATE`].
    pub(crate) step: Vec<f32>,
}

/// A sound playing, read at its own rate and speed and resampled to the mixer's.
struct Voice {
    entity: Entity,
    /// The settings the sound started with, whose window each loop pass replays.
    settings: PlaybackSettings,
    /// Removes the sound from its entity in `Remove` mode. Only `start::<T>` names the
    /// entity's `AudioPlayer<T>`, so it hands the mixer this to end every voice alike.
    remove: fn(&mut Commands, Entity),
    source: Box<dyn Iterator<Item = f32> + Send>,
    channels: usize,
    /// The source's sample rate, in frames a second.
    rate: u32,
    /// The input frame at or just before the read position, as a stereo pair.
    behind: [f32; 2],
    /// The input frame after `behind`, or None once the window holds no more.
    ahead: Option<[f32; 2]>,
    /// How far the read position is from `behind` towards `ahead`, in [`RATE`]ths of an
    /// input frame. A step at normal speed adds the source's rate, a whole number, so a
    /// window that lasts a whole number of mixer frames ends on its last one. Adding up
    /// the source's rate over the mixer's as a float found that end a frame late, and a
    /// loop then held one frame every other step.
    phase: u64,
    /// Input frames read from the window, which `limit` bounds.
    read: u64,
    /// Input frames the window holds at most, from `PlaybackSettings::duration`.
    limit: Option<u64>,
    /// Input frames the read position has passed, over every loop pass, for the sink's
    /// position.
    played: u64,
    sink: Arc<Mutex<SinkState>>,
    /// The looping voice played its window out and waits for `start::<T>` to replay it.
    ran_out: bool,
}

/// Why a voice ends.
#[derive(Clone, Copy)]
enum Ending {
    /// It played its window out, which a looping voice replays.
    PlayedOut,
    /// It was stopped, or its window holds no frames, which leaves nothing to replay.
    Silenced,
}

impl Voice {
    /// How far the voice has read into its sound since it started.
    fn position(&self) -> Duration {
        let frames = self.played as f64 + self.phase as f64 / f64::from(RATE);
        Duration::from_secs_f64(frames / f64::from(self.rate))
    }

    /// The next input frame as a stereo pair: mono doubled, and channels past the second
    /// dropped. None once the source or its duration ends.
    fn next_frame(&mut self) -> Option<[f32; 2]> {
        if self.limit.is_some_and(|limit| self.read >= limit) { return None; }
        let left = self.source.next()?;
        let right = if self.channels > 1 { self.source.next()? } else { left };
        for _ in 2..self.channels { self.source.next()?; }
        self.read += 1;
        Some([left, right])
    }

    /// Reads the window's first two frames, so the first output frame is its first
    /// sample. Returns false when the window holds no frames.
    fn prime(&mut self) -> bool {
        let Some(first) = self.next_frame() else { return false };
        self.behind = first;
        self.ahead = self.next_frame();
        true
    }

    /// Adds this voice's next `frames` stereo frames into `out` at `gain`, and returns
    /// whether the read position passed the window's last frame. Past the last frame
    /// the voice holds it, as rodio's resampler does, so a window of `n` frames lasts
    /// `n` frames of its own rate.
    fn mix_into(&mut self, out: &mut [f32], speed: f32, gain: f32) -> bool {
        // Other speeds round to a [`RATE`]th of a frame, far finer than anyone can hear.
        let step = (f64::from(speed.max(0.0)) * f64::from(self.rate)).round() as u64;
        for frame in out.as_chunks_mut::<2>().0 {
            let ahead = self.ahead.unwrap_or(self.behind);
            let t = self.phase as f32 / RATE as f32;
            frame[0] += (self.behind[0] + (ahead[0] - self.behind[0]) * t) * gain;
            frame[1] += (self.behind[1] + (ahead[1] - self.behind[1]) * t) * gain;
            self.phase += step;
            while self.phase >= u64::from(RATE) {
                self.phase -= u64::from(RATE);
                self.played += 1;
                let Some(next) = self.ahead else {
                    // The position stops at the window's end, wherever this step would
                    // have read to.
                    self.phase = 0;
                    return true;
                };
                self.behind = next;
                self.ahead = self.next_frame();
            }
        }
        false
    }

    /// Ends the voice as Bevy ends a sound whose sink empties: the sink reports empty,
    /// and the entity despawns in `Despawn` mode and loses its sound in `Remove` mode,
    /// as `bevy_audio`'s `cleanup_finished_audio` does. A looping voice that played out
    /// instead waits for `start::<T>` to replay it, since Bevy's `repeat_infinite`
    /// never empties. Returns whether the mixer keeps the voice.
    fn end(&mut self, commands: &mut Commands, ending: Ending) -> bool {
        if matches!((ending, self.settings.mode), (Ending::PlayedOut, PlaybackMode::Loop)) {
            self.ran_out = true;
            return true;
        }
        lock(&self.sink).empty = true;
        match self.settings.mode {
            PlaybackMode::Despawn => commands.entity(self.entity).despawn(),
            PlaybackMode::Remove => (self.remove)(commands, self.entity),
            PlaybackMode::Once | PlaybackMode::Loop => {}
        }
        false
    }
}

/// What game code sets on a [`RecordedAudioSink`], and what the mixer reports back.
#[derive(Debug)]
struct SinkState {
    volume: Volume,
    speed: f32,
    paused: bool,
    muted: bool,
    stopped: bool,
    position: Duration,
    empty: bool,
}

/// Controls a sound a driven run plays, as Bevy's `AudioSink` controls one on a device.
/// The driven run's mixer inserts it on each `AudioPlayer` it starts. Game code written
/// against Bevy's `AudioSinkPlayback` trait controls both kinds of sink.
#[derive(Component, Clone, Debug)]
pub struct RecordedAudioSink(Arc<Mutex<SinkState>>);

impl RecordedAudioSink {
    fn state(&self) -> MutexGuard<'_, SinkState> {
        lock(&self.0)
    }
}

impl AudioSinkPlayback for RecordedAudioSink {
    fn volume(&self) -> Volume {
        self.state().volume
    }

    fn set_volume(&mut self, volume: Volume) {
        self.state().volume = volume;
    }

    fn speed(&self) -> f32 {
        self.state().speed
    }

    fn set_speed(&self, speed: f32) {
        self.state().speed = speed;
    }

    fn play(&self) {
        self.state().paused = false;
    }

    /// How far the sound has read into its window, from its start position and over
    /// every loop pass, as rodio's position counts what passed it. Pausing and a speed of
    /// zero hold it still. It changes once a step, when the mixer plays the step.
    fn position(&self) -> Duration {
        self.state().position
    }

    /// Seeking is not supported: the mixer reads each sound once, front to back.
    fn try_seek(&self, _pos: Duration) -> Result<(), SeekError> {
        Err(SeekError::NotSupported { underlying_source: "bevy_birdwatch::RecordedAudioSink" })
    }

    fn pause(&self) {
        self.state().paused = true;
    }

    fn is_paused(&self) -> bool {
        self.state().paused
    }

    fn stop(&self) {
        self.state().stopped = true;
    }

    fn empty(&self) -> bool {
        self.state().empty
    }

    fn is_muted(&self) -> bool {
        self.state().muted
    }

    fn mute(&mut self) {
        self.state().muted = true;
    }

    fn unmute(&mut self) {
        self.state().muted = false;
    }
}

/// Starts each `AudioPlayer<T>` once its sound has loaded, and replays the window of each
/// looping one that played out. Only this system can read `T`'s assets, so the mixer
/// leaves replays to it, a step after the pass ended.
fn start<T: Decodable + Asset>(mut commands: Commands, assets: Res<Assets<T>>, mixer: Res<Mixer>, new: Query<(Entity, &AudioPlayer<T>, &PlaybackSettings), Without<RecordedAudioSink>>, playing: Query<&AudioPlayer<T>, With<RecordedAudioSink>>) {
    let mut voices = lock(&mixer.voices);
    for (entity, player, settings) in &new {
        let Some(sound) = assets.get(&player.0) else { continue };
        let sink = Arc::new(Mutex::new(SinkState { volume: settings.volume, speed: settings.speed, paused: settings.paused, muted: settings.muted, stopped: false, position: Duration::ZERO, empty: false }));
        // The sink goes in first, so that a voice ending at once removes it again.
        commands.entity(entity).insert(RecordedAudioSink(sink.clone()));
        let mut voice = voice(entity, sound, settings, sink);
        if voice.prime() { voices.push(voice) } else { voice.end(&mut commands, Ending::Silenced); }
    }
    voices.retain_mut(|voice| {
        if !voice.ran_out { return true; }
        let Ok(player) = playing.get(voice.entity) else { return true };
        let Some(sound) = assets.get(&player.0) else { return true };
        let mut again = self::voice(voice.entity, sound, &voice.settings, voice.sink.clone());
        again.played = voice.played;
        *voice = again;
        voice.prime() || voice.end(&mut commands, Ending::Silenced)
    });
}

/// A voice reading the window `settings` set in `sound` for `entity`: from
/// `start_position`, for `duration`, as Bevy plays `skip_duration(start_position)` then
/// `take_duration(duration)`.
fn voice<T: Decodable + Asset>(entity: Entity, sound: &T, settings: &PlaybackSettings, sink: Arc<Mutex<SinkState>>) -> Voice {
    let decoder = sound.decoder();
    let channels = usize::from(decoder.channels().get());
    let rate = decoder.sample_rate().get();
    // `as` because rodio's sample type is `f32`, or `f64` with its `64bit` feature.
    #[allow(clippy::unnecessary_cast)]
    let mut source = Box::new(decoder.map(|sample| sample as f32));
    // Skipped past the source's own frames, so `limit` counts from the start position.
    // The frames round down, as rodio's `skip_duration` rounds them.
    if let Some(start) = settings.start_position {
        let frames = start.as_nanos() * u128::from(rate) / 1_000_000_000;
        let samples = usize::try_from(frames * channels as u128).unwrap_or(usize::MAX);
        source.by_ref().take(samples).for_each(drop);
    }
    // The limit keeps the samples rodio's `take_duration` keeps: it takes a sample while
    // more than one sample's time is left, with that time truncated to whole
    // nanoseconds. A sample of a frame cut short drops with its frame.
    let limit = settings.duration.map(|duration| {
        let per_sample = (1_000_000_000 / (u128::from(rate) * channels as u128)).max(1);
        let samples = duration.as_nanos().saturating_sub(1) / per_sample;
        u64::try_from(samples / channels as u128).unwrap_or(u64::MAX)
    });
    Voice {
        entity,
        settings: *settings,
        remove: remove_sound::<T>,
        source,
        channels,
        rate,
        behind: [0.0; 2],
        ahead: None,
        phase: 0,
        read: 0,
        limit,
        played: 0,
        sink,
        ran_out: false,
    }
}

/// Removes a sound of type `T` from `entity`, as Bevy's `Remove` mode does once it ends.
fn remove_sound<T: Decodable + Asset>(commands: &mut Commands, entity: Entity) {
    commands.entity(entity).remove::<(AudioPlayer<T>, PlaybackSettings, RecordedAudioSink)>();
}

/// The stereo frames at [`RATE`] that `elapsed` real time holds, rounded down. The mixer
/// mixes up to it each step, and a recording that counts its own time with it lines up
/// with the mixer whenever the two agree on the time.
///
/// It counts in whole nanoseconds, so a step's share carries its remainder into the
/// next, and N ms hold exactly 48·N frames. Seconds as an `f64` fell short: 9 ms read
/// as 0.009 s gave 431.99… frames, floored to 431.
pub(crate) fn frames_due(elapsed: Duration) -> u64 {
    u64::try_from(elapsed.as_nanos() * u128::from(RATE) / 1_000_000_000).unwrap_or(u64::MAX)
}

/// Mixes the sounds playing into the step's share of samples: the real time a driven run
/// stepped, which is its frame time, at [`RATE`], so steps of 1/60 s get 800 frames each.
/// Rounding carries over, so other frame times average exactly. A sound that plays out
/// or is stopped ends here, as [`Voice::end`] describes.
fn mix(mut commands: Commands, time: Res<Time<Real>>, global: Res<GlobalVolume>, mut mixer: ResMut<Mixer>, alive: Query<(), With<RecordedAudioSink>>) {
    let due = frames_due(time.elapsed());
    let frames = usize::try_from(due.saturating_sub(mixer.mixed)).unwrap_or(0);
    let mixer = &mut *mixer;
    mixer.mixed += frames as u64;
    mixer.step.clear();
    mixer.step.resize(frames * 2, 0.0);
    let voices = mixer.voices.get_mut().unwrap_or_else(|poisoned| poisoned.into_inner());
    voices.retain_mut(|voice| {
        if !alive.contains(voice.entity) { return false; }
        let sink = lock(&voice.sink);
        if sink.stopped {
            drop(sink);
            return voice.end(&mut commands, Ending::Silenced);
        }
        if voice.ran_out || sink.paused { return true; }
        let gain = if sink.muted { 0.0 } else { sink.volume.to_linear() * global.volume.to_linear() };
        let speed = sink.speed;
        drop(sink);
        let played_out = voice.mix_into(&mut mixer.step, speed, gain);
        lock(&voice.sink).position = voice.position();
        !played_out || voice.end(&mut commands, Ending::PlayedOut)
    });
}

#[cfg(test)]
mod tests {
    use std::num::NonZero;

    use bevy::{asset::AssetPlugin, time::TimeUpdateStrategy};

    use super::*;

    /// A synthetic sound: `data`, interleaved by `channels`, at `rate`.
    #[derive(Asset, TypePath, Clone)]
    struct Samples {
        rate: u32,
        channels: u16,
        data: Vec<f32>,
    }

    struct SamplesDecoder {
        rate: u32,
        channels: u16,
        data: std::vec::IntoIter<f32>,
    }

    impl Iterator for SamplesDecoder {
        type Item = f32;

        fn next(&mut self) -> Option<f32> {
            self.data.next()
        }
    }

    impl Source for SamplesDecoder {
        fn current_span_len(&self) -> Option<usize> {
            None
        }

        fn channels(&self) -> NonZero<u16> {
            NonZero::new(self.channels).unwrap()
        }

        fn sample_rate(&self) -> NonZero<u32> {
            NonZero::new(self.rate).unwrap()
        }

        fn total_duration(&self) -> Option<Duration> {
            None
        }
    }

    impl Decodable for Samples {
        type Decoder = SamplesDecoder;

        fn decoder(&self) -> SamplesDecoder {
            SamplesDecoder { rate: self.rate, channels: self.channels, data: self.data.clone().into_iter() }
        }
    }

    /// Mixer frames in one step of [`app`].
    const STEP: usize = 480;

    /// An app with the mixer and no audio device, stepping 10 ms, [`STEP`] mixer frames,
    /// per update. Its first update, which advances no time, has already run.
    fn app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()));
        app.init_asset::<bevy::audio::AudioSource>().init_asset::<bevy::audio::Pitch>().init_resource::<GlobalVolume>();
        app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(10)));
        install(&mut app);
        app.add_recorded_audio_source::<Samples>();
        app.update();
        app
    }

    /// A mono sound at `rate`.
    fn mono(rate: u32, data: &[f32]) -> Samples {
        Samples { rate, channels: 1, data: data.to_vec() }
    }

    /// A 48 kHz mono ramp whose frame `i` holds `i + 1`, so every mixed value names the
    /// source frame it came from, and silence stays distinct from frame 0.
    fn ramp(frames: usize) -> Samples {
        mono(48_000, &(1..=frames).map(|i| i as f32).collect::<Vec<_>>())
    }

    /// Values `first..=last` of a [`ramp`].
    fn ramp_values(first: usize, last: usize) -> Vec<f32> {
        (first..=last).map(|i| i as f32).collect()
    }

    fn play(app: &mut App, sound: Samples, settings: PlaybackSettings) -> Entity {
        let handle = app.world_mut().resource_mut::<Assets<Samples>>().add(sound);
        app.world_mut().spawn((AudioPlayer(handle), settings)).id()
    }

    /// Steps `app` once and returns the left channel the step mixed.
    fn step(app: &mut App) -> Vec<f32> {
        app.update();
        let left: Vec<f32> = app.world().resource::<Mixer>().step.iter().step_by(2).copied().collect();
        assert_eq!(left.len(), STEP, "a 10 ms step mixes {STEP} frames");
        left
    }

    fn sink(app: &App, entity: Entity) -> RecordedAudioSink {
        app.world().get::<RecordedAudioSink>(entity).expect("a sink on the sound").clone()
    }

    /// Asserts that `mixed` is `expected` followed by silence, and names the first frame
    /// that differs instead of printing every frame.
    #[track_caller]
    fn assert_mixed(mixed: &[f32], expected: &[f32], context: &str) {
        let sounding = mixed.iter().rposition(|sample| *sample != 0.0).map_or(0, |last| last + 1);
        if let Some(frame) = (0..mixed.len().max(expected.len())).find(|&i| mixed.get(i) != Some(expected.get(i).unwrap_or(&0.0))) {
            panic!(
                "{context}: frame {frame} is {:?}, expected {:?}. {sounding} frames sound, expected {}",
                mixed.get(frame),
                expected.get(frame).unwrap_or(&0.0),
                expected.len()
            );
        }
    }

    /// Pins #58: a sound plays every frame it holds, at any rate. The mixer reads the
    /// source at its read position, interpolating linearly between the frames on either
    /// side and holding the last frame, and ends once that position passes the last frame.
    #[test]
    fn a_short_sound_plays_every_frame() {
        let cases: [(u32, &[f32], &[f32]); 9] = [
            (48_000, &[], &[]),
            (48_000, &[0.25], &[0.25]),
            (48_000, &[0.25, 0.75], &[0.25, 0.75]),
            (48_000, &[0.25, 0.5, 0.75], &[0.25, 0.5, 0.75]),
            (24_000, &[0.25], &[0.25, 0.25]),
            (24_000, &[0.25, 0.75], &[0.25, 0.5, 0.75, 0.75]),
            (96_000, &[0.25, 0.75], &[0.25]),
            (96_000, &[0.25, 0.5, 0.75], &[0.25, 0.75]),
            (96_000, &[0.25, 0.5, 0.75, 1.0], &[0.25, 0.75]),
        ];
        for (rate, data, expected) in cases {
            let mut app = app();
            play(&mut app, mono(rate, data), PlaybackSettings::ONCE);
            assert_mixed(&step(&mut app), expected, &format!("{data:?} at {rate} Hz"));
            assert_mixed(&step(&mut app), &[], &format!("{data:?} at {rate} Hz, the step after"));
        }
    }

    /// Pins #58 across steps: a sound longer than a step continues into the next step
    /// where the last left off, and its last frame plays.
    #[test]
    fn a_sound_across_steps_plays_every_frame() {
        let mut app = app();
        play(&mut app, ramp(1000), PlaybackSettings::ONCE);
        let left: Vec<f32> = (0..3).flat_map(|_| step(&mut app)).collect();
        assert_mixed(&left, &ramp_values(1, 1000), "a 1000-frame sound");
    }

    /// Pins #59: as in Bevy, which plays `skip_duration(start_position)` then
    /// `take_duration(duration)`, the duration counts from the start position.
    #[test]
    fn a_duration_counts_from_the_start_position() {
        let mut app = app();
        let window = PlaybackSettings::ONCE.with_start_position(Duration::from_millis(5)).with_duration(Duration::from_millis(2));
        play(&mut app, ramp(1000), window);
        assert_mixed(&step(&mut app), &ramp_values(241, 336), "frames 240 to 335");
    }

    /// Pins #59: a looping sound repeats its window, start position and duration both,
    /// on the step after each pass ends, and its sink never reports empty.
    #[test]
    fn a_loop_repeats_its_window() {
        let from_2_ms = PlaybackSettings::LOOP.with_start_position(Duration::from_millis(2));
        let cases = [("from 2 ms", from_2_ms, ramp_values(97, 480)), ("from 2 ms for 1 ms", from_2_ms.with_duration(Duration::from_millis(1)), ramp_values(97, 144))];
        for (window, settings, expected) in cases {
            let mut app = app();
            let sound = play(&mut app, ramp(480), settings);
            let passes: Vec<(Vec<f32>, bool)> = (0..3).map(|_| (step(&mut app), sink(&app, sound).empty())).collect();
            for (pass, (_, empty)) in passes.iter().enumerate() {
                assert!(!empty, "an empty sink after pass {pass} of a loop {window}");
            }
            for (pass, (mixed, _)) in passes.iter().enumerate() {
                assert_mixed(mixed, &expected, &format!("pass {pass} of a loop {window}"));
            }
        }
    }

    /// Pins a review finding on #59: a loop whose window lasts a whole number of steps
    /// fills every step. A 441-frame window at 44.1 kHz lasts exactly one 10 ms step, and
    /// adding up the read position in floating point used to find its end one frame
    /// late, so every other step held a single frame.
    #[test]
    fn a_loop_of_one_step_fills_every_step() {
        let mut app = app();
        play(&mut app, Samples { rate: 44_100, ..ramp(441) }, PlaybackSettings::LOOP);
        for pass in 0..4 {
            let mixed = step(&mut app);
            let sounding = mixed.iter().filter(|sample| **sample != 0.0).count();
            assert_eq!(sounding, STEP, "frames sounding in pass {pass}");
            assert_eq!(mixed[0], 1.0, "the first frame of pass {pass}");
        }
    }

    /// Pins a review finding on #60: a sound that ends reports its window's length as its
    /// position, not how far past the end its last step would have read. Two frames at
    /// four times the speed read past the end in the first output frame.
    #[test]
    fn the_position_stops_at_the_end() {
        let mut app = app();
        let sound = play(&mut app, ramp(2), PlaybackSettings::ONCE.with_speed(4.0));
        step(&mut app);
        assert_eq!(sink(&app, sound).position(), Duration::from_secs_f64(2.0 / 48_000.0));
    }

    /// A duration keeps as many samples as rodio's `take_duration`, which Bevy plays: one
    /// sample of 20833 ns for 40 µs at 48 kHz, since it stops once the time left is no
    /// more than a sample.
    #[test]
    fn a_duration_keeps_the_samples_rodio_keeps() {
        let cases = [(40_000, &[0.25][..]), (41_667, &[0.25, 0.5]), (20_833, &[])];
        for (nanos, expected) in cases {
            let mut app = app();
            play(&mut app, mono(48_000, &[0.25, 0.5, 0.75]), PlaybackSettings::ONCE.with_duration(Duration::from_nanos(nanos)));
            assert_mixed(&step(&mut app), expected, &format!("a duration of {nanos} ns"));
        }
    }

    /// What became of a sound's entity.
    #[derive(Debug, PartialEq)]
    enum Left {
        /// The entity is gone.
        Despawned,
        /// The entity stays without its sound.
        Removed,
        /// The entity keeps its sound, whose sink reports empty or not.
        Playing { empty: bool },
    }

    fn left(app: &App, entity: Entity) -> Left {
        let Ok(entity) = app.world().get_entity(entity) else { return Left::Despawned };
        match (entity.get::<AudioPlayer<Samples>>(), entity.get::<RecordedAudioSink>()) {
            (None, None) => Left::Removed,
            (Some(_), Some(sink)) => Left::Playing { empty: sink.empty() },
            (player, sink) => panic!("a sound with player {} and sink {}", player.is_some(), sink.is_some()),
        }
    }

    /// Plays `sound` in `settings`, steps three times, and returns what became of it.
    fn end_of(sound: Samples, settings: PlaybackSettings) -> Left {
        let mut app = app();
        let entity = play(&mut app, sound, settings);
        for _ in 0..3 { step(&mut app); }
        left(&app, entity)
    }

    /// Pins #60: a sound without frames, or with a duration of zero, ends at once as
    /// Bevy ends a sound whose sink empties. Its sink reports empty, and its entity
    /// despawns in `Despawn` mode and loses its sound in `Remove` mode.
    #[test]
    fn a_sound_without_frames_ends_at_once() {
        for (settings, expected) in [
            (PlaybackSettings::ONCE, Left::Playing { empty: true }),
            (PlaybackSettings::LOOP, Left::Playing { empty: true }),
            (PlaybackSettings::DESPAWN, Left::Despawned),
            (PlaybackSettings::REMOVE, Left::Removed),
        ] {
            assert_eq!(end_of(ramp(0), settings), expected, "an empty sound in {:?} mode", settings.mode);
        }
        assert_eq!(end_of(ramp(480), PlaybackSettings::DESPAWN.with_duration(Duration::ZERO)), Left::Despawned, "a zero duration");
    }

    /// A sound that plays out ends as Bevy ends a sound whose sink empties.
    #[test]
    fn a_played_out_sound_ends() {
        for (settings, expected) in [
            (PlaybackSettings::ONCE, Left::Playing { empty: true }),
            (PlaybackSettings::DESPAWN, Left::Despawned),
            (PlaybackSettings::REMOVE, Left::Removed),
        ] {
            assert_eq!(end_of(ramp(100), settings), expected, "{:?} mode", settings.mode);
        }
    }

    /// Pins #60: a stopped sound falls silent and ends as Bevy ends one, whose sink
    /// empties when stopped. A looping sound does not restart.
    #[test]
    fn a_stopped_sound_ends() {
        for (settings, expected) in [
            (PlaybackSettings::ONCE, Left::Playing { empty: true }),
            (PlaybackSettings::LOOP, Left::Playing { empty: true }),
            (PlaybackSettings::DESPAWN, Left::Despawned),
            (PlaybackSettings::REMOVE, Left::Removed),
        ] {
            let mut app = app();
            let entity = play(&mut app, ramp(48_000), settings);
            step(&mut app);
            sink(&app, entity).stop();
            for _ in 0..2 { assert_mixed(&step(&mut app), &[], &format!("a stopped sound in {:?} mode", settings.mode)); }
            assert_eq!(left(&app, entity), expected, "a stopped sound in {:?} mode", settings.mode);
        }
    }

    /// Pins a review finding on #62: whole milliseconds hold 48 frames each, counted from
    /// any start, and other times carry what they leave over.
    #[test]
    fn frames_due_counts_whole_nanoseconds() {
        for ms in 0..100 {
            assert_eq!(frames_due(Duration::from_millis(ms)), 48 * ms, "{ms} ms");
        }
        assert_eq!(frames_due(Duration::from_nanos(20_833)), 0, "under a frame");
        assert_eq!(frames_due(Duration::from_nanos(20_834)), 1, "one frame");
        let sixtieth = Duration::from_secs_f64(1.0 / 60.0);
        assert_eq!(frames_due(sixtieth * 3) - frames_due(sixtieth * 2), 800, "a 1/60 s step");
    }

    /// The sink's position is how far the mixer has read into the sound, which pausing
    /// and a speed of zero hold still. It counts from the start position, as rodio's,
    /// which Bevy's sink reports, counts from the start of the source Bevy hands it.
    #[test]
    fn the_position_is_what_played() {
        let mut app = app();
        let sound = play(&mut app, ramp(48_000), PlaybackSettings::ONCE.with_start_position(Duration::from_millis(5)));
        step(&mut app);
        assert_eq!(sink(&app, sound).position(), Duration::from_millis(10));
        sink(&app, sound).pause();
        step(&mut app);
        assert_eq!(sink(&app, sound).position(), Duration::from_millis(10), "paused");
        sink(&app, sound).play();
        sink(&app, sound).set_speed(0.0);
        step(&mut app);
        assert_eq!(sink(&app, sound).position(), Duration::from_millis(10), "at speed zero");
        sink(&app, sound).set_speed(0.5);
        step(&mut app);
        assert_eq!(sink(&app, sound).position(), Duration::from_millis(15), "at half speed");
    }
}
