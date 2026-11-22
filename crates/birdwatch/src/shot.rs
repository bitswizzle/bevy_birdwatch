//! Shots: images of the current frame, taken without advancing the game.
//!
//! A shot renders the unchanged main world once more through the render sub-app with a
//! screenshot attached, then waits for the GPU readback.

use std::time::{Duration, Instant};

use bevy::{
    camera::visibility::{CascadesVisibleEntities, CubemapVisibleEntities, VisibleMeshEntities},
    ecs::{change_detection::Tick, component::Mutable},
    prelude::*,
    render::{
        render_resource::{CachedPipelineState, PipelineCache, PollType},
        renderer::RenderDevice,
        view::screenshot::{Captured, CapturedScreenshots, Screenshot, ScreenshotCaptured},
        RenderApp,
    },
};

use crate::{headless::OffscreenTarget, DriveError};

/// How long a shot waits for the GPU to return its image.
const READBACK_LIMIT: Duration = Duration::from_secs(10);

/// How long a shot waits for render pipelines to compile before it is taken anyway.
const SETTLE_LIMIT: Duration = Duration::from_secs(10);

/// How long a shot waits while no render pipeline changes state. Compiles were seen to
/// stall for the full limit until the game stepped again, which a shot cannot do.
const SETTLE_PATIENCE: Duration = Duration::from_millis(500);

/// Takes a shot of the frame `app` last rendered, warning when it may miss what render
/// pipelines that are not ready draw.
pub(crate) fn take(app: &mut App) -> Result<Image, DriveError> {
    check_renderer(app)?;
    match settle(app) {
        Settled::Complete => {}
        Settled::WaitsForShaders(n) => warn!("{n} render pipelines wait for shaders that load only when the game steps; the shot may miss what they draw, and step_until_drawn steps until they have"),
        Settled::GaveUp(n) => warn!("{n} render pipelines did not finish compiling; the shot may miss what they draw, and step_until_drawn steps until they have"),
    }
    shoot(app)
}

/// Takes a shot of the frame `app` last rendered again, once its render pipelines have
/// settled, without warning: a recording re-shoots early frames this way, and every one
/// of them would warn while shaders load.
pub(crate) fn retake(app: &mut App) -> Result<Image, DriveError> {
    settle(app);
    shoot(app)
}

/// Renders the frame once more with a screenshot attached and returns the image.
fn shoot(app: &mut App) -> Result<Image, DriveError> {
    let entity = request(app)?;
    render_again(app);
    receive(app, entity)
}

/// `shot`'s pixels as 8-bit RGBA, the form PNGs and recordings keep.
pub(crate) fn rgba(shot: Image) -> Result<image::RgbaImage, DriveError> {
    Ok(shot.try_into_dynamic().map_err(|e| DriveError::Io(format!("cannot convert a shot to RGBA: {e}")))?.to_rgba8())
}

/// Fails unless `app` renders into an offscreen image a shot can read.
pub(crate) fn check_renderer(app: &App) -> Result<(), DriveError> {
    if app.get_sub_app(RenderApp).is_none() { return Err(DriveError::NoRenderer); }
    if app.world().contains_resource::<OffscreenTarget>() { return Ok(()); }
    // `headless` makes the offscreen image only for a primary window.
    Err(if app.is_plugin_added::<crate::headless::OffscreenPlugin>() { DriveError::NoWindow } else { DriveError::NotHeadless })
}

/// Asks for a shot of the next frame `app` renders, and returns the entity to receive it
/// with.
pub(crate) fn request(app: &mut App) -> Result<Entity, DriveError> {
    let target = app.world().get_resource::<OffscreenTarget>().ok_or(DriveError::NotHeadless)?.render_target();
    Ok(app.world_mut().spawn(Screenshot(target)).id())
}

/// The shot `entity` asked for, once rendered.
pub(crate) fn receive(app: &mut App, entity: Entity) -> Result<Image, DriveError> {
    let image = collect(app, entity);
    // Also after a timeout, so a late readback finds no entity and never reaches the game
    // as one of its own screenshots.
    app.world_mut().despawn(entity);
    image
}

/// Whether the frame `app` last rendered may lack something a shot taken now would show:
/// some render pipeline it needed was not ready. A pipeline that failed for a shader the
/// same render then received is still waiting, and starts on the next render, so any
/// waiting pipeline counts. A recording on a slow CI runner lost exactly such a pipeline
/// when only compiling ones counted.
pub(crate) fn frame_incomplete(app: &App) -> bool {
    !waiting_pipelines(app).is_empty()
}

/// The state of every render pipeline not compiled yet, by id: `true` for one compiling
/// on the task pool, `false` for one waiting for its shaders.
fn waiting_pipelines(app: &App) -> Vec<(usize, bool)> {
    app.get_sub_app(RenderApp).map_or_else(Vec::new, |render| waiting_pipelines_in(render.world()))
}

/// [`waiting_pipelines`] of a render world.
fn waiting_pipelines_in(render: &World) -> Vec<(usize, bool)> {
    let cache = render.resource::<PipelineCache>();
    let pipelines: Vec<_> = cache.pipelines().collect();
    let mut waiting: Vec<(usize, bool)> = cache
        .waiting_pipelines()
        .map(|id| (id, pipelines.get(id).is_some_and(|p| matches!(p.state, CachedPipelineState::Creating(_)))))
        .collect();
    waiting.sort_unstable();
    waiting
}

/// How settling ended.
enum Settled {
    /// No render pipeline waits.
    Complete,
    /// This many pipelines wait for shaders that load only when the game steps.
    WaitsForShaders(usize),
    /// This many pipelines were still compiling at the limit, or made no progress.
    GaveUp(usize),
}

/// Re-renders the current frame until no render pipeline it needs is still compiling,
/// so a shot shows everything the frame draws. Bevy compiles pipelines on a task pool and
/// draws without them meanwhile, and a driven frame takes milliseconds rather than 1/60 s,
/// so early frames come before the sprite pipeline is ready.
///
/// A pipeline whose shaders have not loaded cannot progress here: shaders reach the
/// render world through the main world's asset systems, which run only when the game
/// steps. Settling stops once only such pipelines are left through two re-renders in a
/// row. One is not enough: a pipeline that failed for a shader the last render received
/// goes back to the queue on the next render and starts compiling on the one after.
fn settle(app: &mut App) -> Settled {
    let started = Instant::now();
    let mut waiting = waiting_pipelines(app);
    let mut changed = Instant::now();
    let mut idle_renders = 0;
    while !waiting.is_empty() {
        if started.elapsed() > SETTLE_LIMIT || changed.elapsed() > SETTLE_PATIENCE { return Settled::GaveUp(waiting.len()); }
        if waiting.iter().any(|(_, compiling)| *compiling) { std::thread::sleep(Duration::from_millis(1)); }
        render_again(app);
        let now = waiting_pipelines(app);
        let compiling = now.iter().any(|(_, compiling)| *compiling);
        idle_renders = if now == waiting && !compiling { idle_renders + 1 } else { 0 };
        if idle_renders == 2 { return Settled::WaitsForShaders(now.len()); }
        if now != waiting { changed = Instant::now(); }
        waiting = now;
    }
    Settled::Complete
}

/// How long a driver being dropped waits for its render pipelines to finish compiling.
const DROP_LIMIT: Duration = Duration::from_secs(2);

/// Waits, up to [`DROP_LIMIT`], until no render pipeline is compiling, so the app can be
/// dropped. Dropping an app while its pipelines compile on the task pool crashed the
/// process at exit with NVIDIA's driver.
///
/// It checks the compile tasks without rendering, since a render runs Bevy's upscaling
/// pass, which blocks until its blit pipeline compiles. The wait is capped because a
/// pipeline whose shaders have not loaded fails and starts again on every check, and its
/// shaders load only when the game steps. Such a compile never reaches the GPU driver,
/// so ending the process during one is safe.
pub(crate) fn finish_compiling(app: &mut App) {
    let Some(render) = app.get_sub_app_mut(RenderApp) else { return };
    let started = Instant::now();
    while waiting_pipelines_in(render.world()).iter().any(|(_, compiling)| *compiling) && started.elapsed() < DROP_LIMIT {
        std::thread::sleep(Duration::from_millis(1));
        render.world_mut().resource_mut::<PipelineCache>().process_queue();
    }
}

/// Runs the render sub-app on the unchanged main world.
fn render_again(app: &mut App) {
    // Each render sends its time into a one-slot channel that only the main world's
    // `time_system` empties, so a second render without a main update would panic. The
    // manual time strategy ignores the value, so dropping it changes nothing.
    if let Some(time) = app.world().get_resource::<bevy::time::TimeReceiver>() { let _ = time.0.try_recv(); }
    let marks = LightMarks::set(app.world_mut());
    app.update_sub_app_by_label(RenderApp);
    marks.undo(app.world_mut());
}

/// Lights' lists of the meshes they shadow, marked changed for one render of the
/// unchanged main world, with the change ticks they had before.
///
/// bevy_pbr's `extract_lights` extracts only lights with a changed component, and strips
/// the lists of shadowed meshes from the render entity of every light it did not extract.
/// The shadow pass then panics on any directional, point or spot light that casts
/// shadows (#76). A step changes these lists, through bevy_light's
/// `check_dir_light_mesh_visibility` and `check_point_light_mesh_visibility`, so marking
/// them changed lets the render extract the lights as the step's render did.
///
/// The marks are undone after the render. Bevy leaves the lists of a point or spot light
/// unchanged when it casts no shadows or no camera sees it, so a mark that stayed would
/// reach a game's `Changed` filters on the next step as a change no step made.
struct LightMarks {
    /// The tick the marks were made at.
    at: Tick,
    cascades: Vec<(Entity, Tick)>,
    cubemaps: Vec<(Entity, Tick)>,
    spots: Vec<(Entity, Tick)>,
}

impl LightMarks {
    /// Marks every light's lists changed. The last extraction's `SystemState` advanced the
    /// main world's tick past the one it ran at, so a mark at the current tick is newer.
    fn set(world: &mut World) -> Self {
        let marks = Self { at: world.change_tick(), cascades: mark::<CascadesVisibleEntities>(world), cubemaps: mark::<CubemapVisibleEntities>(world), spots: mark::<VisibleMeshEntities>(world) };
        // A write during the render, such as from a game's own extract function, then
        // gets a later tick than the marks, so `undo` keeps it as a change of its own.
        world.increment_change_tick();
        marks
    }

    /// Gives every list its change tick from before the marks, unless the render changed
    /// it since, which would be a change of its own.
    fn undo(self, world: &mut World) {
        unmark::<CascadesVisibleEntities>(world, self.at, self.cascades);
        unmark::<CubemapVisibleEntities>(world, self.at, self.cubemaps);
        unmark::<VisibleMeshEntities>(world, self.at, self.spots);
    }
}

/// Marks every `C` changed, and returns each one's change tick from before.
fn mark<C: Component<Mutability = Mutable>>(world: &mut World) -> Vec<(Entity, Tick)> {
    world.query::<(Entity, &mut C)>().iter_mut(world).map(|(entity, mut c)| {
        let before = c.last_changed();
        c.set_changed();
        (entity, before)
    }).collect()
}

/// Gives each `C` in `marked` its change tick from before, if its last change is still
/// the mark made `at`.
fn unmark<C: Component<Mutability = Mutable>>(world: &mut World, at: Tick, marked: Vec<(Entity, Tick)>) {
    let mut query = world.query::<&mut C>();
    for (entity, before) in marked {
        if let Ok(mut c) = query.get_mut(world, entity) && c.last_changed() == at { c.set_last_changed(before); }
    }
}

/// Waits for the readback of the screenshot on `entity`. Readbacks of screenshots the
/// game took itself reach the game's observers, as Bevy's `trigger_screenshots` would
/// have delivered them on the next step.
fn collect(app: &mut App, entity: Entity) -> Result<Image, DriveError> {
    let started = Instant::now();
    let device = app.sub_app(RenderApp).world().resource::<RenderDevice>().clone();
    let receiver = app.world().resource::<CapturedScreenshots>().0.clone();
    loop {
        // Bevy maps the readback buffer inside a task on the async compute pool
        // (`collect_screenshots`), so one poll can run before the mapping is requested,
        // and nothing would poll again.
        let _ = device.poll(PollType::wait_indefinitely());
        let received = crate::lock(&receiver).recv_timeout(Duration::from_millis(1));
        match received {
            Ok((from, image)) if from == entity => return Ok(image),
            Ok((from, image)) => {
                let world = app.world_mut();
                if let Ok(mut taken) = world.get_entity_mut(from) { taken.insert(Captured); }
                world.trigger(ScreenshotCaptured { entity: from, image });
                world.flush();
            }
            Err(_) if started.elapsed() > READBACK_LIMIT => return Err(DriveError::ShotTimeout(READBACK_LIMIT)),
            Err(_) => {}
        }
    }
}
