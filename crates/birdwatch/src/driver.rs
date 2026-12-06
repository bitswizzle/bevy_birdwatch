use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};

use bevy::{app::PluginsState, prelude::*, time::TimeUpdateStrategy, window::PrimaryWindow};

use crate::{
    lock,
    crop::ShotOptions,
    record::RecordingFormat,
    report::{Call, Report},
    select::{self, Select},
    watchdog::Watchdog,
    DriveError,
};

/// Drives a game's app one frame at a time. Nothing in the game advances unless the
/// driver steps it, and each step advances game time by exactly the frame time.
///
/// Dropping the driver writes `report.json` into [`Driver::out`]: every call made on the
/// driver with the frame it started on, the wall time of every step, and the files
/// written, behind a summary of the run. A call that a panic ended is listed as failed
/// with the error `panicked`, and the panic goes on unchanged.
// Each feature's module adds its methods in an `impl Driver` block of its own, beside the
// code they use, so the fields those modules need are visible to the crate.
pub struct Driver {
    pub(crate) app: App,
    frame: u64,
    out: PathBuf,
    /// Shared with the watchdog, which writes it when a step hangs.
    report: Arc<Mutex<Report>>,
    /// How many driver calls are running, so a call made by another, such as the steps
    /// of `step_until`, is not recorded as a call of its own.
    depth: u32,
    watchdog: Watchdog,
    /// The game time each step advances, which [`Driver::set_frame_time`] changes.
    pub(crate) frame_time: Duration,
    /// The recording running, if any.
    pub(crate) recording: Option<crate::record::Recording>,
    /// The formats every recording of this driver writes.
    pub(crate) recording_formats: Vec<RecordingFormat>,
    /// Where the pointer is, in pixels of a shot, once a pointer action has placed it.
    #[cfg(feature = "picking")]
    pub(crate) pointer_at: Option<Vec2>,
    /// Each finger on the touch screen, by id, at where it is in pixels of a shot.
    pub(crate) fingers: std::collections::BTreeMap<u64, Vec2>,
    /// The picking touch pointers spawned for the fingers.
    #[cfg(feature = "picking")]
    pub(crate) touch_pointers: crate::touch::TouchPointers,
    /// Each probe's value as last read, to record only changes.
    pub(crate) probe_readings: crate::probe::ProbeReadings,
    /// The other drivers of the lockstep that lent this one out, if one did.
    pub(crate) peers: Option<crate::lockstep::Peers>,
    /// The wall-clock pace a driver built with [`DriverBuilder::paced`] keeps.
    pace: Option<Pace>,
    /// The name set with [`DriverBuilder::name`].
    pub(crate) name: Option<String>,
    /// What each shot taken with [`ShotOptions::undrawn`] lacked since `serve` last took
    /// these, for it to warn its client of.
    #[cfg(feature = "serve")]
    pub(crate) undrawn_warnings: Vec<String>,
}

/// Holds a paced driver's game time to wall time: when the driver's first step started,
/// and how much game time it has stepped since.
#[derive(Default)]
struct Pace {
    started: Option<Instant>,
    stepped: Duration,
}

impl Pace {
    /// Notes the start of a step, the first one starting the clock.
    fn start_step(&mut self) {
        self.started.get_or_insert_with(Instant::now);
    }

    /// Counts a finished step of `frame_time` and sleeps until wall time reaches the game
    /// time stepped. A late step sleeps not at all, so the steps after it catch up.
    fn finish_step(&mut self, frame_time: Duration) {
        self.stepped += frame_time;
        let due = self.started.expect("a step started the clock") + self.stepped;
        if let Some(wait) = due.checked_duration_since(Instant::now()) { std::thread::sleep(wait); }
    }
}

/// Options for a [`Driver`], from [`Driver::builder`].
#[derive(Debug)]
pub struct DriverBuilder {
    app: App,
    frame_time: Duration,
    out: Option<PathBuf>,
    watchdog: Duration,
    recording_formats: Vec<RecordingFormat>,
    paced: bool,
    name: Option<String>,
    window: Option<UVec2>,
    scale_factor: Option<f32>,
}

impl DriverBuilder {
    /// Sets the game time each step advances. It is 1/60 s unless set. Zero runs every
    /// schedule on each step with game time frozen. [`Driver::set_frame_time`] changes it
    /// later.
    pub fn frame_time(mut self, frame_time: Duration) -> Self {
        self.frame_time = frame_time;
        self
    }

    /// Sets the folder shots, recordings, and the report go to, used as given. Unless
    /// set, it is `target/birdwatch/<test name>` in Cargo's target directory, or
    /// `target/birdwatch/run` outside a test. A further default folder for the same name
    /// in one process gets `-2`, `-3` and so on, so drivers never share one.
    pub fn out(mut self, folder: impl Into<PathBuf>) -> Self {
        self.out = Some(folder.into());
        self
    }

    /// Sets how long one step may run before the watchdog writes the report and aborts
    /// the process. It is 60 s unless set, and it also bounds the wait for the renderer
    /// in [`DriverBuilder::build`].
    pub fn watchdog(mut self, limit: Duration) -> Self {
        self.watchdog = limit;
        self
    }

    /// Sets the formats every recording of the driver writes, in the order given, a
    /// format named twice written once. Unless set, it is the animated PNG, with the `av1`
    /// feature the MP4 too, and with the `audio` feature the WAV. See [`RecordingFormat`]
    /// for what each costs.
    pub fn recording_formats(mut self, formats: impl IntoIterator<Item = RecordingFormat>) -> Self {
        self.recording_formats.clear();
        for format in formats {
            if !self.recording_formats.contains(&format) { self.recording_formats.push(format); }
        }
        self
    }

    /// Names the driver, such as `host` or `guest`. A lockstep's stitched recording
    /// labels each view with its driver's name once any of them has one. The driver's
    /// folder does not change.
    pub fn name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// Paces the driver to wall time: after each step it sleeps until the wall time since
    /// its first step reaches the game time it has stepped, so game code that reads the
    /// wall clock, such as a network library's latency simulation, sees the two agree.
    /// Time spent between steps counts, so the steps after a pause, or after a step that
    /// ran late, run unpaced until game time catches up. Pacing cannot speed up a machine
    /// that steps slower than real time. In a lockstep, one paced driver paces them all,
    /// since every lockstep frame steps every driver. The sleep is left out of the
    /// report's step times and is not watched by the watchdog.
    pub fn paced(mut self) -> Self {
        self.paced = true;
        self
    }

    /// Sets the primary window's size to `width` by `height` logical pixels before the
    /// offscreen image is made, so the game's `Window` reads that size and shots are it
    /// times the window's scale factor in pixels. Unless set, the game's own window size
    /// holds. A test picks the size a run renders at here, rather than through a setting
    /// of the game's.
    ///
    /// The size and scale factor are fixed once the driver is built: a game that resizes
    /// its window or changes its scale factor later, even in `Startup`, keeps the
    /// offscreen image it had, at its size and scale factor.
    ///
    /// [`DriverBuilder::build`] fails with [`DriveError::BadWindow`] for a side of 0 or a
    /// physical side past the GPU's largest texture, and with [`DriveError::NoWindow`] on
    /// an app without a primary window.
    pub fn window(mut self, width: u32, height: u32) -> Self {
        self.window = Some(UVec2::new(width, height));
        self
    }

    /// Emulates a screen with the scale factor `factor`, such as 2 for a HiDPI laptop or 3
    /// for a phone, by giving the primary window that scale factor before the offscreen
    /// image is made. The window keeps its logical size, from [`DriverBuilder::window`] or
    /// the game, so UI and text lay out as on that screen, and shots show it at its
    /// physical size: a 640 by 360 window at factor 2 gives 1280 by 720 shots. Unless set,
    /// the factor is 1. A `scale_factor_override` the game sets on its window before the
    /// build wins, as it does on a real screen. One the game sets later changes its
    /// `Window` only, as [`DriverBuilder::window`] says.
    ///
    /// Positions stay in pixels of a shot whatever the factor: a pointer action's, a
    /// [`crate::Candidate`]'s, and a UI node's in `birdwatch ui`. So a position read off a
    /// shot is the one to click.
    ///
    /// [`DriverBuilder::build`] fails with [`DriveError::BadWindow`] for a factor that is
    /// not a finite number above 0, and with [`DriveError::NoWindow`] on an app without a
    /// primary window.
    pub fn scale_factor(mut self, factor: f32) -> Self {
        self.scale_factor = Some(factor);
        self
    }

    /// Readies the app to step and returns its driver. Fails when the output folder
    /// cannot be created, when no recording format was chosen, when the window size or
    /// scale factor set cannot apply, and with [`DriveError::BadWindow`] when the primary
    /// window's physical size, set here or by the game, is past the GPU's largest texture
    /// side, or past 16384 pixels on an app without Bevy's renderer.
    ///
    /// It raises the game's [`Time<Virtual>`] `max_delta` to the frame time when that is
    /// lower, so a frame time above Bevy's 250 ms default still advances game time by the
    /// whole frame. A larger `max_delta` the game set stays, and pause and relative speed
    /// scale game time as Bevy does, clamped by `max_delta` as in Bevy.
    pub fn build(self) -> Result<Driver, DriveError> {
        // A driver that recorded in no format would drop every recording without a word,
        // so the mistake surfaces here instead.
        if self.recording_formats.is_empty() { return Err(DriveError::NoRecordingFormat); }
        let mut app = self.app;
        // `WindowPlugin` spawns the primary window as it builds, and `OffscreenPlugin`
        // sizes the image from it in `app.finish()` below, so the window changes here.
        if self.window.is_some() || self.scale_factor.is_some() { emulate_window(app.world_mut(), self.window, self.scale_factor)?; }
        let out = self.out.unwrap_or_else(crate::out::default_folder);
        std::fs::create_dir_all(&out).map_err(|e| DriveError::Io(format!("cannot create {}: {e}", out.display())))?;
        let report = Arc::new(Mutex::new(Report::default()));
        let watchdog = Watchdog::start(self.watchdog, report.clone(), out.clone());
        lock(&report).running = Some(Call::new("new()".into(), 0));
        // `App::run` does this before its runner takes over, and a driver replaces the
        // runner: a renderer becomes ready only once its device is created, which can hang.
        watchdog.watch(|| {
            while app.plugins_state() == PluginsState::Adding {
                bevy::tasks::tick_global_task_pools_on_main_thread();
            }
        });
        lock(&report).running = None;
        app.finish();
        if let Some(crate::headless::UnfitWindow(why)) = app.world_mut().remove_resource() { return Err(DriveError::BadWindow(why)); }
        app.cleanup();
        #[cfg(feature = "picking")]
        crate::touch::retire_touch_pointers_by_entity(&mut app);
        use_frame_time(&mut app, self.frame_time);
        // Bevy's first update only notes the time it ran and advances nothing, so the
        // first step would add no game time. Noting the clock's start here instead makes
        // every step, the first included, advance one frame time.
        if let Some(mut real) = app.world_mut().get_resource_mut::<Time<Real>>() {
            let startup = real.startup();
            real.update_with_instant(startup);
        }
        let mut driver = Driver { app, frame: 0, out, report, depth: 0, watchdog, frame_time: self.frame_time, recording: None, recording_formats: self.recording_formats, #[cfg(feature = "picking")] pointer_at: None, fingers: default(), #[cfg(feature = "picking")] touch_pointers: default(), probe_readings: default(), peers: None, pace: self.paced.then(Pace::default), name: self.name, #[cfg(feature = "serve")] undrawn_warnings: Vec::new() };
        driver.read_probes();
        Ok(driver)
    }
}

/// Gives the primary window `size` in logical pixels, or keeps its own, at the screen
/// scale factor `scale_factor`, or its own. Fails with [`DriveError::BadWindow`] for a
/// side of 0 or a factor that is not a finite number above 0, and with
/// [`DriveError::NoWindow`] when the app has no primary window.
fn emulate_window(world: &mut World, size: Option<UVec2>, scale_factor: Option<f32>) -> Result<(), DriveError> {
    if let Some(size) = size && size.min_element() == 0 { return Err(DriveError::BadWindow(format!("a window of {}x{} has no pixels; give each side at least 1", size.x, size.y))); }
    if let Some(factor) = scale_factor && !(factor.is_finite() && factor > 0.0) { return Err(DriveError::BadWindow(format!("the scale factor {factor} is not a finite number above 0"))); }
    let mut window = world.query_filtered::<&mut Window, With<PrimaryWindow>>().single_mut(world).map_err(|_| DriveError::NoWindow)?;
    let logical = size.map_or_else(|| window.resolution.size(), |size| size.as_vec2());
    // The base factor is the one a screen reports through winit, which a game's
    // `scale_factor_override` takes precedence over, as it would on that screen.
    if let Some(factor) = scale_factor { window.resolution.set_scale_factor(factor); }
    // Rounded as winit rounds a logical size to physical pixels. `WindowResolution::set`
    // truncates instead, so 333 logical pixels at 1.5 would lose the half pixel's column.
    let physical = (logical * window.resolution.scale_factor()).round().as_uvec2().max(UVec2::ONE);
    window.resolution.set_physical_resolution(physical.x, physical.y);
    Ok(())
}

/// Makes each update of `app` advance game time by `frame_time`.
fn use_frame_time(app: &mut App, frame_time: Duration) {
    app.insert_resource(TimeUpdateStrategy::ManualDuration(frame_time));
    // Bevy clamps each frame's virtual time to `max_delta`, 250 ms unless the game set
    // another, to skip time lost to a stall. A driven step loses none, so a longer frame
    // time would lose game time and `FixedUpdate` runs on every step (#56). Bevy's
    // `set_max_delta` panics on zero. Raising the limit only when the frame time exceeds
    // it keeps a zero frame time, which steps with game time frozen, away from it.
    if let Some(mut virtual_time) = app.world_mut().get_resource_mut::<Time<Virtual>>()
        && frame_time > virtual_time.max_delta()
    {
        virtual_time.set_max_delta(frame_time);
    }
}

impl Driver {
    /// Drives `app` with the default options. The app must be built, with its plugins
    /// added, and must not have run.
    pub fn new(app: App) -> Result<Self, DriveError> {
        Self::builder(app).build()
    }

    /// Options for driving `app`. See [`Driver::new`] for what the app must be.
    pub fn builder(app: App) -> DriverBuilder {
        DriverBuilder { app, frame_time: Duration::from_secs_f64(1.0 / 60.0), out: None, watchdog: Duration::from_secs(60), recording_formats: RecordingFormat::defaults(), paced: false, name: None, window: None, scale_factor: None }
    }

    /// Sets the game time each step advances from the next step on, as
    /// [`DriverBuilder::frame_time`] sets it at the start, such as 1 ms to look at a
    /// quick animation step by step. It raises `Time<Virtual>`'s `max_delta` as
    /// [`DriverBuilder::build`] does, so a frame time above 250 ms still advances whole.
    ///
    /// Steps stay steps: [`Driver::step`] and the `max_frames` of [`Driver::step_until`]
    /// count frames, so a slowed game takes more of them to cover the same game time. A
    /// running recording keeps the frame rate it started with, one frame per step, so the
    /// steps after a change play slower or faster than game time. Their sound is
    /// stretched or squeezed to the recording's frame time, pitch included, so it stays
    /// in step with the frames.
    pub fn set_frame_time(&mut self, frame_time: Duration) -> &mut Self {
        self.call(|| format!("set_frame_time({frame_time:?})"), |driver| {
            use_frame_time(&mut driver.app, frame_time);
            driver.frame_time = frame_time;
            Ok(())
        })
        .ok();
        self
    }

    /// Steps taken so far.
    pub fn frame(&self) -> u64 {
        self.frame
    }

    /// The folder this driver writes its files to.
    pub fn out(&self) -> &Path {
        &self.out
    }

    /// The game's world, to read its state with the game's own types.
    pub fn world(&self) -> &World {
        self.app.world()
    }

    /// The game's world, to change its state between steps. The report notes the access
    /// at the current frame, since the test may change the game through it.
    pub fn world_mut(&mut self) -> &mut World {
        self.call(|| "world_mut()".into(), |_| Ok(())).ok();
        self.app.world_mut()
    }

    /// Advances the game `n` frames. Fails when the app asks to exit, at the step it did,
    /// and while recording, when keeping a step's frame fails as [`Driver::shot`] can, or
    /// its scratch file cannot be written.
    pub fn step(&mut self, n: u32) -> Result<&mut Self, DriveError> {
        self.call(|| format!("step({n})"), |driver| driver.step_frames(n))?;
        Ok(self)
    }

    /// Steps until `condition` holds and returns how many steps that took, 0 when it
    /// already holds. Fails after `max_frames` steps without it holding, with
    /// [`DriveError::NeverHeld`] naming the line of this call, and when a step fails as
    /// [`Driver::step`] can.
    #[track_caller]
    pub fn step_until(&mut self, max_frames: u32, mut condition: impl FnMut(&mut World) -> bool) -> Result<u32, DriveError> {
        let caller = std::panic::Location::caller();
        self.call(|| format!("step_until({max_frames})"), |driver| step_until(driver, max_frames, caller, |driver| condition(driver.app.world_mut()), |driver| driver.step_frames(1)))
    }

    /// Steps until every render pipeline the frame the last step rendered needed is ready,
    /// and returns how many steps that took, 0 when all were. A [`Driver::shot`] of that
    /// frame then shows everything it draws. Step once after spawning what the shot should
    /// show: a frame that has not rendered it yet needs no pipeline for it.
    ///
    /// Bevy does not say which pipelines a frame used, so every pipeline the game queued
    /// counts: one whose shader failed to compile keeps every later frame from counting as
    /// drawn, whether the frame uses it or not.
    ///
    /// Fails with [`DriveError::Undrawn`] at once when a shader failed to compile, naming
    /// why, since no later frame can draw it, and after `max_frames` steps with pipelines
    /// still waiting. Fails on an app without Bevy's renderer or one not built with
    /// [`crate::headless`], and when a step fails as [`Driver::step`] can.
    #[track_caller]
    pub fn step_until_drawn(&mut self, max_frames: u32) -> Result<u32, DriveError> {
        let caller = std::panic::Location::caller();
        // Bevy loads shaders in wall time and takes them in only as the game steps, so the
        // frame that first needs a shader may lack it. On Metal the clear colour lands
        // before the sprite shaders do, so checking for any drawn pixel passed on a frame
        // that held only the background.
        self.call(
            || format!("step_until_drawn({max_frames})"),
            |driver| {
                crate::shot::check_renderer(&driver.app)?;
                for taken in 0..=max_frames {
                    // Before the first step nothing has drawn, and nothing has asked for a
                    // pipeline.
                    if driver.frame > 0 {
                        match crate::shot::lacking(&driver.app) {
                            None => return Ok(taken),
                            // A shader the game replaced since it failed reaches the renderer,
                            // and requeues its pipelines, only with the next step, so one
                            // step goes by before a failure counts as for good.
                            Some(DriveError::Undrawn { failed, waiting }) if !failed.is_empty() && (taken > 0 || max_frames == 0) => return Err(DriveError::Undrawn { waiting, failed }),
                            Some(lacking) if taken == max_frames => return Err(lacking),
                            Some(_) => {}
                        }
                    }
                    if taken < max_frames { driver.step_frames(1)?; }
                }
                // Only an app that never stepped gets here, with no steps allowed.
                Err(DriveError::NeverHeld { max_frames, caller })
            },
        )
    }

    /// An image of the frame the last step rendered, read back without rendering again or
    /// advancing the game, so a shot changes nothing the game sees. A step draws with
    /// every render pipeline its frame needs once their shaders have loaded. The frame
    /// that first needs a shader whose file was still loading lacks it, in practice the
    /// first step's, and a shot of it fails: [`Driver::step_until_drawn`] steps past such
    /// frames. Changes made through [`Driver::world_mut`] since the last step show only
    /// after the next one.
    ///
    /// Fails with [`DriveError::Undrawn`] when the frame drew without some render
    /// pipeline, which [`Driver::save_shot`] with [`ShotOptions::undrawn`] takes anyway.
    /// Fails before the first step, since nothing has rendered yet, on an app without
    /// Bevy's renderer, or one not built with [`crate::headless`].
    pub fn shot(&mut self) -> Result<Image, DriveError> {
        self.call(|| "shot()".into(), |driver| driver.take_shot(false))
    }

    /// Saves a shot of the current frame as `<name>.png` in [`Driver::out`] and returns its
    /// path. A `name` with an extension keeps it. `options` crop and enlarge the shot
    /// first, and [`ShotOptions::default`] keeps it whole.
    ///
    /// Fails as [`Driver::shot`] does, when a crop does not fit the shot, and when the file
    /// cannot be written.
    pub fn save_shot(&mut self, name: &str, options: ShotOptions) -> Result<PathBuf, DriveError> {
        self.call(
            || format!("save_shot({name:?}{})", options.describe()),
            |driver| {
                let path = driver.png_path(name);
                driver.write_shot(&path, options)?;
                Ok(path)
            },
        )
    }

    /// The colour of the pixel `x` pixels from the left and `y` from the top of a shot of
    /// the current frame, the pixels a pointer action's position names, as 8-bit sRGB
    /// RGBA, the values a saved shot holds.
    ///
    /// Fails as [`Driver::shot`] does, an undrawn frame included, and with
    /// [`DriveError::BadCrop`] for a pixel past the shot.
    pub fn pixel(&mut self, x: u32, y: u32) -> Result<[u8; 4], DriveError> {
        self.call(
            || format!("pixel({x}, {y})"),
            |driver| {
                let shot = crate::shot::rgba(driver.take_shot(false)?)?;
                let outside = || DriveError::BadCrop { region: URect::new(x, y, x.saturating_add(1), y.saturating_add(1)), shot: UVec2::new(shot.width(), shot.height()) };
                shot.get_pixel_checked(x, y).map(|pixel| pixel.0).ok_or_else(outside)
            },
        )
    }

    /// The colours of a shot of the current frame, cropped as `options` say: each RGBA
    /// channel's mean, spread, and range, such as to check that a region is the colour it
    /// should be, or how strong a texture shows. [`ShotOptions::default`] measures the
    /// whole shot. The options' scale is ignored, so the pixels counted are the shot's, and
    /// [`ShotOptions::undrawn`] measures a frame that lacked a render pipeline.
    ///
    /// Fails as [`Driver::shot`] does, and when a crop does not fit the shot.
    pub fn measure(&mut self, options: ShotOptions) -> Result<crate::diff::Measure, DriveError> {
        let options = ShotOptions { scale: std::num::NonZeroU32::MIN, ..options };
        self.call(
            || format!("measure({})", options.describe().trim_start_matches(", ")),
            |driver| {
                let framed = options.apply(crate::shot::rgba(driver.take_shot(options.undrawn)?)?)?;
                // A crop that holds no pixel already failed in `apply`.
                Ok(crate::diff::measure(&framed).expect("a framed shot holds a pixel"))
            },
        )
    }

    /// Takes a shot, frames it as `options` say, and saves it as a PNG at `path`, listed in
    /// the report once.
    fn write_shot(&mut self, path: &Path, options: ShotOptions) -> Result<(), DriveError> {
        let rgba = options.apply(crate::shot::rgba(self.take_shot(options.undrawn)?)?)?;
        rgba.save(path).map_err(|e| crate::error::cannot_write(path, e))?;
        self.note_files(&[path.to_path_buf()]);
        Ok(())
    }

    /// Where a file named `name` goes in [`Driver::out`], as a PNG unless `name` has an
    /// extension.
    pub(crate) fn png_path(&self, name: &str) -> PathBuf {
        let path = self.out.join(name);
        if path.extension().is_some() { path } else { path.with_extension("png") }
    }

    /// Saves the frame as it stands as `failure.png`, replacing an earlier one, so the
    /// file shows the run's last failure (#29). A driver without a renderer saves none, and
    /// a failure shot that fails is dropped: the failure it would show already has its
    /// error, which the caller gets unchanged. A shot that timed out is not tried again,
    /// since a second would wait as long.
    fn save_failure_shot(&mut self, error: Option<&DriveError>) {
        if matches!(error, Some(DriveError::NoRenderer | DriveError::ShotTimeout(_))) || crate::shot::check_renderer(&self.app).is_err() { return; }
        let path = self.out.join("failure.png");
        // A failure is worth seeing even on a frame that lacked a pipeline, which may be
        // the failure itself.
        let _ = self.write_shot(&path, ShotOptions::default().undrawn());
    }

    /// A shot, watched like a step, since it waits on the GPU. `undrawn` takes a frame
    /// that lacked a render pipeline rather than failing.
    pub(crate) fn take_shot(&mut self, undrawn: bool) -> Result<Image, DriveError> {
        #[cfg(feature = "serve")]
        if undrawn && self.frame > 0 && let Some(lacking) = crate::shot::lacking(&self.app) { self.undrawn_warnings.push(lacking.to_string()); }
        let (app, rendered) = (&self.app, self.frame > 0);
        self.watchdog.watch(|| crate::shot::take(app, rendered, undrawn))
    }

    /// The name set with [`DriverBuilder::name`], if any.
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// The one entity `selector` matches. Fails listing the candidates when it matches
    /// none, or several without [`Select::nth`].
    pub fn find(&mut self, selector: impl Into<Select>) -> Result<Entity, DriveError> {
        let selector = selector.into();
        self.call(|| format!("find({selector})"), |driver| {
            let entity = select::find(driver.app.world_mut(), &selector)?;
            driver.report().resolved(entity.to_string());
            Ok(entity)
        })
    }

    /// Every entity `selector` matches, in entity order. Fails only when its
    /// [`Select::within`] ancestor is not one entity.
    pub fn find_all(&mut self, selector: impl Into<Select>) -> Result<Vec<Entity>, DriveError> {
        let selector = selector.into();
        self.call(|| format!("find_all({selector})"), |driver| select::find_all(driver.app.world_mut(), &selector))
    }

    /// Lists `files` in the report as written by this run.
    pub(crate) fn note_files(&self, files: &[PathBuf]) {
        // A file written again under the same name is listed once.
        let mut report = self.report();
        for file in files.iter().map(|file| file.display().to_string()) {
            if !report.summary.files.contains(&file) { report.summary.files.push(file.clone()); }
            report.written.push(file);
        }
    }

    pub(crate) fn report(&self) -> MutexGuard<'_, Report> {
        lock(&self.report)
    }

    /// Runs `body` as the driver call `name` describes, and records it in the report
    /// unless another call is running it.
    pub(crate) fn call<T>(&mut self, name: impl Fn() -> String, body: impl FnOnce(&mut Self) -> Result<T, DriveError>) -> Result<T, DriveError> {
        run_call(self, name, body)
    }

    /// Starts the driver call `name` describes, recorded in the report unless another call
    /// is running. Every call must end with [`Driver::end_call`], also when a panic
    /// unwinds through it, or every later call counts as nested and goes unrecorded.
    /// [`run_call`] pairs them for a call that one function spans. A lockstep's loan spans
    /// a call over the loan's life, so the loan begins it and its `Drop` ends it.
    pub(crate) fn begin_call(&mut self, name: impl FnOnce() -> String) {
        if self.depth == 0 { self.report().running = Some(Call::new(name(), self.frame)); }
        self.depth += 1;
    }

    /// Ends the call [`Driver::begin_call`] started, as `end` says. A call that returned
    /// an error also saves a failure shot.
    pub(crate) fn end_call(&mut self, end: CallEnd<'_>) {
        self.depth -= 1;
        if self.depth > 0 { return; }
        match end {
            CallEnd::Returned(error) => {
                // The report's guard drops with this statement, before the shot, which can
                // wait on the GPU while the watchdog needs the report to name a hung call.
                self.report().finish_running(error.map(ToString::to_string));
                if error.is_some() { self.save_failure_shot(error); }
            }
            // A call a panic ended runs while the panic unwinds, where a second panic aborts
            // the process. A failure shot reads back from the GPU and panics again when the
            // panic came from the readback, so the call only notes the failure. The driver
            // shoots the frame if it drops during the panic.
            CallEnd::Panicked => self.report().finish_running(Some(PANICKED.into())),
        }
    }

    pub(crate) fn step_frames(&mut self, n: u32) -> Result<(), DriveError> {
        for _ in 0..n {
            // A driver a lockstep lent out steps every driver with each of its frames, so
            // an action on it keeps the lockstep in step (#17).
            let Some(peers) = self.peers.take() else {
                self.step_frame()?;
                continue;
            };
            let mut lent = PeersBack { driver: &mut *self, peers: Some(peers) };
            let PeersBack { driver, peers } = &mut lent;
            peers.as_mut().expect("the peers stay until the guard drops").step_around(driver)?;
        }
        Ok(())
    }

    /// Advances this driver's game one frame, without its lockstep peers.
    pub(crate) fn step_frame(&mut self) -> Result<(), DriveError> {
        if let Some(pace) = &mut self.pace { pace.start_step(); }
        let started = Instant::now();
        let app = &mut self.app;
        self.watchdog.watch(|| app.update());
        self.frame += 1;
        #[cfg(feature = "picking")]
        self.retire_touch_pointers();
        // Keeping the frame waits on the GPU, which can hang like a step, so the watchdog
        // covers it.
        // A frame that cannot be kept fails the step only after the rest of it, so the
        // report, the probes, and an exit the game asked for still count this frame.
        let kept = {
            let _watched = self.watchdog.guard();
            crate::shot::note_lacking_shaders(&mut self.app);
            if self.recording.is_some() { self.keep_frame() } else { Ok(()) }
        };
        {
            let mut report = self.report();
            report.record_step(self.frame, started.elapsed().as_secs_f32() * 1000.0, self.frame_time);
        }
        if let Some(pace) = &mut self.pace { pace.finish_step(self.frame_time); }
        // Probes run game code, so the watchdog covers them, and they read before the
        // exit check, so the report shows the state the game exited in.
        {
            let _watched = self.watchdog.guard();
            self.read_probes();
        }
        if let Some(exit) = self.app.should_exit() {
            let code = match exit { AppExit::Success => 0, AppExit::Error(code) => code.get() };
            return Err(DriveError::AppExited { frame: self.frame, code });
        }
        kept
    }
}

/// Puts a lent driver's lockstep peers back once its step returns or unwinds. The peers
/// hold every other driver of the lockstep and its links, so a game system that panicked
/// during the step would otherwise drop them, and the lockstep would lose its drivers.
struct PeersBack<'a> {
    driver: &'a mut Driver,
    peers: Option<crate::lockstep::Peers>,
}

impl Drop for PeersBack<'_> {
    fn drop(&mut self) {
        self.driver.peers = self.peers.take();
    }
}

/// The error the report gives a call that a panic ended.
const PANICKED: &str = "panicked";

/// How a driver call ended, for [`Driver::end_call`].
#[derive(Clone, Copy)]
pub(crate) enum CallEnd<'a> {
    /// The call returned, failed with the error when it has one.
    Returned(Option<&'a DriveError>),
    /// A panic unwound through the call. It fails with [`PANICKED`].
    Panicked,
}

/// What a call runs on: one driver, or a lockstep, which records its calls as one call in
/// every driver's report.
pub(crate) trait CallTarget {
    /// The drivers whose reports record the call.
    fn drivers(&mut self) -> &mut [Driver];
}

impl CallTarget for Driver {
    fn drivers(&mut self) -> &mut [Driver] {
        std::slice::from_mut(self)
    }
}

/// Runs `body` on `target` as the call `name` describes, begun and ended in the report of
/// each of its drivers. A panic in `body` ends the call too, failed with [`PANICKED`], and
/// goes on unwinding with its own payload, since the test or the code that catches it
/// decides what it means.
pub(crate) fn run_call<S: CallTarget, T>(target: &mut S, name: impl Fn() -> String, body: impl FnOnce(&mut S) -> Result<T, DriveError>) -> Result<T, DriveError> {
    for driver in target.drivers() { driver.begin_call(&name); }
    let mut scope = CallScope { target, running: true };
    let result = body(scope.target);
    scope.running = false;
    for driver in scope.target.drivers() { driver.end_call(CallEnd::Returned(result.as_ref().err())); }
    result
}

/// Ends the call [`run_call`] began when a panic unwinds through it.
struct CallScope<'a, S: CallTarget> {
    target: &'a mut S,
    /// Whether the call still runs. Only a panic unwinding through the call drops the
    /// scope while it does.
    running: bool,
}

impl<S: CallTarget> Drop for CallScope<'_, S> {
    fn drop(&mut self) {
        // `std::thread::panicking` would also hold for a call made during another panic's
        // unwind, such as one in a `Drop`, which returned normally.
        if !self.running { return; }
        for driver in self.target.drivers() { driver.end_call(CallEnd::Panicked); }
    }
}

/// Steps `state` with `step` until `holds` does, and returns how many steps that took,
/// checking before the first. Fails after `max_frames` steps without it holding, naming
/// `caller` as the call that waited.
pub(crate) fn step_until<S: ?Sized>(state: &mut S, max_frames: u32, caller: &'static std::panic::Location<'static>, mut holds: impl FnMut(&mut S) -> bool, mut step: impl FnMut(&mut S) -> Result<(), DriveError>) -> Result<u32, DriveError> {
    for taken in 0..=max_frames {
        if holds(state) { return Ok(taken); }
        if taken < max_frames { step(state)?; }
    }
    Err(DriveError::NeverHeld { max_frames, caller })
}

impl Drop for Driver {
    fn drop(&mut self) {
        // The panicking test may have failed on what the frame shows, so the shot comes
        // before anything else changes the app. A panic that escaped this `drop` while the
        // first one unwinds would abort the process, and the shot panics again when the
        // first panic came from its readback, so a shot that panics is dropped.
        if std::thread::panicking() {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.save_failure_shot(None)));
        }
        let app = &mut self.app;
        self.watchdog.watch(|| crate::shot::finish_compiling(app));
        self.finish_recording_on_drop();
        let mut report = self.report();
        if std::thread::panicking() { report.mark_panicked(); }
        report.write(&self.out);
    }
}

impl std::fmt::Debug for Driver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Driver").field("frame", &self.frame).field("out", &self.out).finish_non_exhaustive()
    }
}
