use std::sync::atomic::{AtomicBool, Ordering};

use bevy::{
    app::PluginGroupBuilder,
    camera::{ImageRenderTarget, RenderTarget},
    prelude::*,
    render::{
        render_resource::{TextureFormat, TextureUsages},
        view::screenshot::Screenshot,
        RenderPlugin,
    },
    window::{PrimaryWindow, WindowRef},
};

/// Set once the first driven app in this process keeps its `LogPlugin`.
static LOGGER_CLAIMED: AtomicBool = AtomicBool::new(false);

/// Prepares a game's default plugins for a driven run, and returns them for the game to
/// build its app with. `render` is the game's `RenderPlugin`, or `RenderPlugin::default()`
/// for a game that sets none, and takes the place of any `RenderPlugin` in `plugins`.
///
/// The run compiles render pipelines synchronously, as `render` with
/// `synchronous_pipeline_compilation` set, so a step draws with every pipeline its frame
/// needs once their shaders have loaded, and a shot reads back a complete frame. The game
/// passes its `RenderPlugin` here because a plugin group cannot be read: setting one in
/// `plugins` would drop the game's own settings, such as its wgpu backends.
///
/// The run gets no OS window, no pipelined rendering, no gamepads plugged into the machine
/// (with the `gilrs` feature), and no audio device (with the `audio` feature): sounds play
/// through birdwatch's mixer instead, which recordings keep. A game that adds a sound type
/// of its own registers it with [`crate::AddRecordedAudioSource`] when `AudioPlugin` is
/// absent, rather than with `add_audio_source`, whose playback needs the audio device's
/// resource and would fail the first step without it. Every camera that would draw to the
/// primary window draws into an offscreen image of the window's size instead, and
/// screenshots of the primary window read that image. A plugin the game left out is
/// skipped.
///
/// Only the first driven app in a process keeps its `LogPlugin`, since the global logger
/// can be set once. Later apps log through it.
pub fn headless(plugins: PluginGroupBuilder, render: RenderPlugin) -> PluginGroupBuilder {
    let mut plugins = plugins;
    // Bevy draws each frame without the pipelines still compiling on its task pool, and a
    // driven step takes milliseconds, so frames drawn asynchronously lacked pipelines for
    // about 90 steps of a 3D scene (#80).
    if plugins.contains::<RenderPlugin>() { plugins = plugins.set(RenderPlugin { synchronous_pipeline_compilation: true, ..render }); }
    #[cfg(feature = "winit")]
    { plugins = without::<bevy::winit::WinitPlugin>(plugins); }
    // Pipelined rendering draws frame N while frame N + 1 updates, so a shot taken after
    // a step would show the frame before it.
    plugins = without::<bevy::render::pipelined_rendering::PipelinedRenderingPlugin>(plugins);
    #[cfg(feature = "gilrs")]
    { plugins = without::<bevy::gilrs::GilrsPlugin>(plugins); }
    #[cfg(feature = "audio")]
    if plugins.contains::<bevy::audio::AudioPlugin>() {
        plugins = plugins.add_after::<bevy::audio::AudioPlugin>(NoAudioDevicePlugin).disable::<bevy::audio::AudioPlugin>();
    }
    // A second LogPlugin in one process logs an error that it could not set the global
    // logger. Tests on parallel threads race here, so the claim is atomic.
    if plugins.contains::<bevy::log::LogPlugin>() && LOGGER_CLAIMED.swap(true, Ordering::SeqCst) {
        plugins = plugins.disable::<bevy::log::LogPlugin>();
    }
    plugins.add(OffscreenPlugin)
}

/// `plugins` with `P` disabled, or unchanged when the game left `P` out, since
/// `PluginGroupBuilder::disable` panics on a plugin the group does not hold.
fn without<P: Plugin>(plugins: PluginGroupBuilder) -> PluginGroupBuilder {
    if plugins.contains::<P>() { plugins.disable::<P>() } else { plugins }
}

/// The image every primary-window camera draws into during a driven run.
#[derive(Resource, Clone, Debug)]
pub(crate) struct OffscreenTarget {
    pub(crate) image: Handle<Image>,
}

impl OffscreenTarget {
    pub(crate) fn render_target(&self) -> RenderTarget {
        RenderTarget::Image(ImageRenderTarget { handle: self.image.clone(), scale_factor: 1.0 })
    }
}

/// Renders the primary window's cameras into an [`OffscreenTarget`]; [`headless`] adds it.
pub(crate) struct OffscreenPlugin;

impl Plugin for OffscreenPlugin {
    fn build(&self, app: &mut App) {
        // An app without a primary window, such as a dedicated server built from
        // `DefaultPlugins`, gets no offscreen image, and has no camera to redirect.
        let windowed = resource_exists::<OffscreenTarget>;
        app.add_systems(PostUpdate, retarget_cameras.run_if(windowed).before(bevy::camera::CameraUpdateSystems))
            .add_observer(redirect_screenshot)
            .add_systems(PreUpdate, crate::shot::await_shaders.after(bevy::asset::handle_internal_asset_events).before(bevy::asset::AssetTrackingSystems));
        if let Some(render) = app.get_sub_app_mut(bevy::render::RenderApp) {
            render.add_systems(bevy::render::Render, crate::shot::run_pipeline_queue_again.in_set(bevy::render::RenderSystems::Render).before(bevy::render::renderer::render_system));
        }
        #[cfg(feature = "ui")]
        app.add_systems(PostUpdate, mark_ui_camera.run_if(windowed).after(retarget_cameras).before(bevy::camera::CameraUpdateSystems));
    }

    /// Creates the image once every plugin is built, before the first step, so the first
    /// step's cameras draw into it. `WindowPlugin` spawns the primary window while it
    /// builds, so the window's size is known here.
    fn finish(&self, app: &mut App) {
        let world = app.world_mut();
        let Some(window) = world.query_filtered::<&Window, With<PrimaryWindow>>().iter(world).next() else { return };
        let (width, height) = (window.physical_width().max(1), window.physical_height().max(1));
        let mut image = Image::new_target_texture(width, height, TextureFormat::Rgba8UnormSrgb, None);
        // A screenshot copies out of the texture, which Bevy's render-target defaults leave out.
        image.texture_descriptor.usage |= TextureUsages::COPY_SRC;
        let Some(mut images) = world.get_resource_mut::<Assets<Image>>() else { return };
        let image = images.add(image);
        world.insert_resource(OffscreenTarget { image });
    }
}

/// Stands in for Bevy's `AudioPlugin` in a driven run, registering what it does except the
/// device: the sound assets and their loader, the global volume, and the spatial scale.
/// Sounds play through birdwatch's own mixer instead, which recordings keep (#37).
///
/// `AudioPlugin` opens the default output device as it builds, and in a stripped
/// environment PipeWire's ALSA plugin could deadlock there (#16). Its device resource and
/// playback set are private to bevy_audio, so they cannot be swapped for silent ones, and
/// the plugin goes instead. Game code that reads Bevy's `AudioSink` finds none, as on a
/// machine without speakers, and finds a `RecordedAudioSink` in its place.
#[cfg(feature = "audio")]
struct NoAudioDevicePlugin;

#[cfg(feature = "audio")]
impl Plugin for NoAudioDevicePlugin {
    fn build(&self, app: &mut App) {
        use bevy::audio::{AudioLoader, AudioPlugin, AudioSource, DefaultSpatialScale, Pitch};
        let defaults = AudioPlugin::default();
        app.insert_resource(defaults.global_volume)
            .insert_resource(DefaultSpatialScale(defaults.default_spatial_scale))
            .init_asset::<AudioSource>()
            .init_asset::<Pitch>()
            .init_asset_loader::<AudioLoader>();
        crate::sound::install(app);
    }
}

/// Whether `target` is the primary window.
fn is_primary(target: &RenderTarget, primary: Entity) -> bool {
    match target {
        RenderTarget::Window(WindowRef::Primary) => true,
        RenderTarget::Window(WindowRef::Entity(window)) => *window == primary,
        _ => false,
    }
}

/// Points each primary-window camera at the offscreen image.
fn retarget_cameras(target: Res<OffscreenTarget>, primary: Single<Entity, With<PrimaryWindow>>, mut cameras: Query<&mut RenderTarget, With<Camera>>) {
    for mut render_target in &mut cameras {
        if is_primary(&render_target, *primary) { *render_target = target.render_target(); }
    }
}

/// Marks the camera [`mark_ui_camera`] gave Bevy's UI marker to, so it can tell its own
/// choice from one the game made.
#[cfg(feature = "ui")]
#[derive(Component)]
struct ChosenUiCamera;

/// The cameras that hold Bevy's UI marker, and [`ChosenUiCamera`] where birdwatch chose
/// them. Bevy reads the marker on cameras alone, so a marker elsewhere does not count.
#[cfg(feature = "ui")]
type UiMarkedCameras<'w, 's> = Query<'w, 's, (Ref<'static, bevy::ui::IsDefaultUiCamera>, Option<Ref<'static, ChosenUiCamera>>), With<Camera>>;

/// Bevy's UI draws through the highest-order camera on the primary window unless one is
/// marked, and after [`retarget_cameras`] none is on it, so the camera the UI would have
/// chosen gets the marker. Bevy chooses again every frame, so this does too, and a camera
/// spawned with a higher order takes the UI over while the old one still lives. Bevy's
/// choice counts inactive cameras, and so does this one, so a game sees the UI it would
/// see in a window (bevy_ui 0.20, `DefaultUiCamera::get`).
///
/// A marker the game placed wins, and this never moves or removes it. The game can place
/// one on the camera this chose, which leaves the camera with both markers. The game's
/// insert then changed the UI marker after this placed [`ChosenUiCamera`], so the change
/// ticks tell the two apart.
#[cfg(feature = "ui")]
fn mark_ui_camera(
    mut commands: Commands,
    target: Res<OffscreenTarget>,
    ticks: bevy::ecs::system::SystemChangeTick,
    cameras: Query<(Entity, &Camera, &RenderTarget)>,
    marked: UiMarkedCameras,
    chosen_before: Query<(Entity, Option<Ref<bevy::ui::IsDefaultUiCamera>>, Ref<ChosenUiCamera>)>,
) {
    use bevy::ui::IsDefaultUiCamera;
    let placed_by_game = |marker: &Ref<IsDefaultUiCamera>, chosen: Option<&Ref<ChosenUiCamera>>| {
        chosen.is_none_or(|chosen| marker.last_changed().is_newer_than(chosen.last_changed(), ticks.this_run()))
    };
    let game_chose = marked.iter().any(|(marker, chosen)| placed_by_game(&marker, chosen.as_ref()));
    let on_target = |render_target: &RenderTarget| matches!(render_target, RenderTarget::Image(image) if image.handle == target.image);
    let chosen = if game_chose { None } else { cameras.iter().filter(|(_, _, render_target)| on_target(render_target)).max_by_key(|(entity, camera, _)| (camera.order, *entity)).map(|(entity, _, _)| entity) };
    let mut kept = false;
    for (entity, marker, before) in &chosen_before {
        let game_marked = marker.as_ref().is_some_and(|marker| placed_by_game(marker, Some(&before)));
        if Some(entity) == chosen && marker.is_some() {
            kept = true;
        } else if game_marked {
            commands.entity(entity).remove::<ChosenUiCamera>();
        } else {
            commands.entity(entity).remove::<(IsDefaultUiCamera, ChosenUiCamera)>();
        }
    }
    if let Some(entity) = chosen && !kept { commands.entity(entity).insert((IsDefaultUiCamera, ChosenUiCamera)); }
}

/// Sends a screenshot the game takes of the primary window to the offscreen image, since
/// no window surface exists to read.
fn redirect_screenshot(add: On<Add<Screenshot>>, mut screenshots: Query<&mut Screenshot>, target: Option<Res<OffscreenTarget>>, primary: Query<Entity, With<PrimaryWindow>>) {
    let (Some(target), Ok(primary), Ok(mut screenshot)) = (target, primary.single(), screenshots.get_mut(add.entity)) else { return };
    if is_primary(&screenshot.0, primary) {
        screenshot.0 = target.render_target();
    }
}
