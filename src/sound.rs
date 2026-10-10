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
    source: Box<dyn Iterator<Item = f32> + Send>,
    channels: usize,
    /// The source's rate over the mixer's.
    rate_ratio: f64,
    /// The input frames on either side of the read position, as stereo pairs.
    behind: [f32; 2],
    ahead: [f32; 2],
    /// How far the read position is from `behind` towards `ahead`, from 0 to 1.
    phase: f64,
    /// Input frames read, for the sink's position.
    read: u64,
    /// Input frames to read at most, from `PlaybackSettings::duration`.
    limit: Option<u64>,
    mode: PlaybackMode,
    sink: Arc<Mutex<SinkState>>,
    /// The source ran out, and the voice waits for its entity to restart or remove it.
    ended: bool,
}

impl Voice {
    /// The source's sample rate, in frames a second.
    fn source_rate(&self) -> f64 {
        self.rate_ratio * f64::from(RATE)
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

    /// Adds this voice's next `frames` stereo frames into `out` at `gain`, and returns
    /// whether its source ran out.
    fn mix_into(&mut self, out: &mut [f32], speed: f32, gain: f32) -> bool {
        let step = f64::from(speed.max(0.0)) * self.rate_ratio;
        for frame in out.as_chunks_mut::<2>().0 {
            let t = self.phase as f32;
            frame[0] += (self.behind[0] + (self.ahead[0] - self.behind[0]) * t) * gain;
            frame[1] += (self.behind[1] + (self.ahead[1] - self.behind[1]) * t) * gain;
            self.phase += step;
            while self.phase >= 1.0 {
                self.phase -= 1.0;
                self.behind = self.ahead;
                match self.next_frame() {
                    Some(next) => self.ahead = next,
                    None => return true,
                }
            }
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

/// The state, also when a panic poisoned its lock: a sink's settings stay readable.
fn lock(state: &Mutex<SinkState>) -> MutexGuard<'_, SinkState> {
    state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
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

/// Starts each `AudioPlayer<T>` once its sound has loaded, restarts the looping ones that
/// ran out, and removes the audio of the ones played in `Remove` mode. Only this system
/// can read `T`'s assets, so the mixer leaves those to it.
fn start<T: Decodable + Asset>(mut commands: Commands, assets: Res<Assets<T>>, mixer: Res<Mixer>, new: Query<(Entity, &AudioPlayer<T>, &PlaybackSettings), Without<RecordedAudioSink>>, playing: Query<&AudioPlayer<T>, With<RecordedAudioSink>>) {
    let mut voices = mixer.voices.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    for (entity, player, settings) in &new {
        let Some(sound) = assets.get(&player.0) else { continue };
        let sink = Arc::new(Mutex::new(SinkState { volume: settings.volume, speed: settings.speed, paused: settings.paused, muted: settings.muted, stopped: false, position: Duration::ZERO, empty: false }));
        let mut voice = voice(entity, sound, settings, sink.clone());
        if let Some(start) = settings.start_position {
            let skip = (start.as_secs_f64() * voice.source_rate()) as u64;
            for _ in 0..skip { if voice.next_frame().is_none() { break; } }
        }
        prime(&mut voice);
        voices.push(voice);
        commands.entity(entity).insert(RecordedAudioSink(sink));
    }
    voices.retain_mut(|voice| {
        if !voice.ended { return true; }
        let Ok(player) = playing.get(voice.entity) else { return true };
        match voice.mode {
            PlaybackMode::Loop => match assets.get(&player.0) {
                Some(sound) => {
                    let settings = PlaybackSettings { duration: voice.limit.map(|frames| Duration::from_secs_f64(frames as f64 / voice.source_rate())), ..default() };
                    let mut again = self::voice(voice.entity, sound, &settings, voice.sink.clone());
                    again.mode = PlaybackMode::Loop;
                    prime(&mut again);
                    *voice = again;
                    true
                }
                None => true,
            },
            PlaybackMode::Remove => {
                commands.entity(voice.entity).remove::<(AudioPlayer<T>, PlaybackSettings, RecordedAudioSink)>();
                false
            }
            PlaybackMode::Once | PlaybackMode::Despawn => true,
        }
    });
}

/// A voice reading `sound` from its start for `entity`.
fn voice<T: Decodable>(entity: Entity, sound: &T, settings: &PlaybackSettings, sink: Arc<Mutex<SinkState>>) -> Voice {
    let decoder = sound.decoder();
    let channels = usize::from(decoder.channels().get());
    let rate_ratio = f64::from(decoder.sample_rate().get()) / f64::from(RATE);
    // `as` because rodio's sample type is `f32`, or `f64` with its `64bit` feature.
    #[allow(clippy::unnecessary_cast)]
    let source = Box::new(decoder.map(|sample| sample as f32));
    // The limit counts input frames, at the source's own rate.
    let limit = settings.duration.map(|duration| (duration.as_secs_f64() * rate_ratio * f64::from(RATE)).round() as u64);
    Voice { entity, source, channels, rate_ratio, behind: [0.0; 2], ahead: [0.0; 2], phase: 0.0, read: 0, limit, mode: settings.mode, sink, ended: false }
}

/// Reads a voice's first input frame, so its first output frame is its first sample.
fn prime(voice: &mut Voice) {
    match voice.next_frame() {
        Some(first) => {
            voice.behind = first;
            voice.ahead = voice.next_frame().unwrap_or([0.0; 2]);
        }
        None => voice.ended = true,
    }
}

/// Mixes the sounds playing into the step's share of samples: the real time a driven run
/// stepped, which is its frame time, at [`RATE`], so steps of 1/60 s get 800 frames each.
/// Rounding carries over, so other frame times average exactly. A sound that ran out
/// despawns its entity in `Despawn` mode, and waits for its `start` system otherwise.
fn mix(mut commands: Commands, time: Res<Time<Real>>, global: Res<GlobalVolume>, mut mixer: ResMut<Mixer>, alive: Query<(), With<RecordedAudioSink>>) {
    let due = (time.elapsed().as_secs_f64() * f64::from(RATE)).floor() as u64;
    let frames = usize::try_from(due.saturating_sub(mixer.mixed)).unwrap_or(0);
    let mixer = &mut *mixer;
    mixer.mixed += frames as u64;
    mixer.step.clear();
    mixer.step.resize(frames * 2, 0.0);
    let voices = mixer.voices.get_mut().unwrap_or_else(|poisoned| poisoned.into_inner());
    voices.retain_mut(|voice| {
        if !alive.contains(voice.entity) { return false; }
        let mut sink = lock(&voice.sink);
        if sink.stopped {
            sink.empty = true;
            return false;
        }
        if voice.ended || sink.paused { return true; }
        let gain = if sink.muted { 0.0 } else { sink.volume.to_linear() * global.volume.to_linear() };
        let speed = sink.speed;
        drop(sink);
        let ran_out = voice.mix_into(&mut mixer.step, speed, gain);
        let mut sink = lock(&voice.sink);
        sink.position = Duration::from_secs_f64(voice.read as f64 / voice.source_rate());
        if !ran_out { return true; }
        voice.ended = true;
        sink.empty = true;
        if matches!(voice.mode, PlaybackMode::Despawn) {
            commands.entity(voice.entity).despawn();
            return false;
        }
        true
    });
}
