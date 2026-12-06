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
/// The image takes the window's physical size and scale factor once, when the driver is
/// built. A game that resizes its window or changes its scale factor later, even in
/// `Startup`, keeps the image it had: shots keep their size, cameras and UI keep laying
/// out at the image's scale factor, and the driver's `CursorMoved` and fingers keep
/// converting shot pixels at it. The window's cursor takes a shot's pixel as its physical
/// position, so `Window::cursor_position` reads it at the window's own factor.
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

/// The image every primary-window camera draws into during a driven run, with the
/// primary window's physical size and scale factor as they were when it was made.
#[derive(Resource, Clone, Debug)]
pub(crate) struct OffscreenTarget {
    pub(crate) image: Handle<Image>,
    /// The window's scale factor when the image was made. Cameras and UI drawing into
    /// the image lay out at it, as they would on the window's screen (#98), and the
    /// driver's input converts shot pixels at it. Bevy's picking takes positions on the
    /// image in logical pixels, its physical ones divided by this.
    pub(crate) scale_factor: f32,
}

impl OffscreenTarget {
    pub(crate) fn render_target(&self) -> RenderTarget {
        RenderTarget::Image(ImageRenderTarget { handle: self.image.clone(), scale_factor: self.scale_factor })
    }
}

/// The largest side an offscreen image takes on an app without Bevy's renderer: wgpu's
/// `max_texture_dimension_2d` on most desktop GPUs. Bevy's pixel count of a 65536 by 65536
/// image overflows and panics.
const MAX_SIDE_WITHOUT_GPU: u32 = 16384;

/// Why the primary window could get no offscreen image, left by [`OffscreenPlugin`] for
/// [`crate::DriverBuilder::build`] to fail with.
#[derive(Resource)]
pub(crate) struct UnfitWindow(pub(crate) String);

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
        app.init_resource::<MarkingUiCamera>()
            .add_observer(yield_ui_camera)
            .add_systems(PostUpdate, mark_ui_camera.run_if(windowed).after(retarget_cameras).before(bevy::camera::CameraUpdateSystems));
        // `ShadowLodOrigin` is `bevy_camera`'s, so the marker needs no feature. Without
        // `bevy_light`, only bevy_camera's `check_visibility_ranges` reads it, as a view to
        // measure visibility ranges from, and the marked entity is a camera, which that
        // query takes anyway. bevy_light reads it in `CheckLightVisibility`, which runs
        // after `CheckVisibility`, so marking before that keeps the order without naming a
        // set of bevy_light's.
        app.init_resource::<MarkingShadowLodOrigin>()
            .add_observer(yield_shadow_lod_origin)
            .add_systems(PostUpdate, mark_shadow_lod_origin.run_if(windowed).after(retarget_cameras).before(bevy::camera::visibility::VisibilitySystems::CheckVisibility));
    }

    /// Creates the image once every plugin is built, before the first step, so the first
    /// step's cameras draw into it. `WindowPlugin` spawns the primary window while it
    /// builds, and [`crate::DriverBuilder::build`] sets the size and scale factor it was
    /// given before it finishes the app, so the window's size is known here.
    ///
    /// A window past the GPU's largest texture side gets no image. It leaves an
    /// [`UnfitWindow`] instead, which the build turns into [`crate::DriveError::BadWindow`],
    /// since `finish` cannot fail.
    fn finish(&self, app: &mut App) {
        let world = app.world_mut();
        let Some(window) = world.query_filtered::<&Window, With<PrimaryWindow>>().iter(world).next() else { return };
        let (width, height) = (window.physical_width().max(1), window.physical_height().max(1));
        let scale_factor = window.scale_factor();
        // `RenderPlugin::finish` puts the device in the main world before this runs, since
        // `headless` adds this plugin after the game's.
        let limit = world.get_resource::<bevy::render::renderer::RenderDevice>().map_or(MAX_SIDE_WITHOUT_GPU, |device| device.limits().max_texture_dimension_2d);
        if width > limit || height > limit {
            world.insert_resource(UnfitWindow(format!("the window's physical size, {width}x{height}, is past the GPU's largest texture side of {limit} pixels; give a smaller window or scale factor")));
            return;
        }
        let mut image = Image::new_target_texture(width, height, TextureFormat::Rgba8UnormSrgb, None);
        // A screenshot copies out of the texture, which Bevy's render-target defaults leave out.
        image.texture_descriptor.usage |= TextureUsages::COPY_SRC;
        let Some(mut images) = world.get_resource_mut::<Assets<Image>>() else { return };
        let image = images.add(image);
        world.insert_resource(OffscreenTarget { image, scale_factor });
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

/// Marks the camera [`mark_ui_camera`] gave Bevy's UI marker to. A camera with Bevy's
/// marker and without this one was marked by the game.
#[cfg(feature = "ui")]
#[derive(Component)]
struct ChosenUiCamera;

/// The camera [`mark_ui_camera`] is inserting Bevy's UI marker on, so [`yield_ui_camera`]
/// can tell that insert from the game's. It names the camera rather than holding a flag:
/// a game observer that answers birdwatch's insert by marking another camera inserts
/// inside it, and a flag hid that insert too, leaving two marked cameras, which Bevy
/// rejects, so the UI had no camera for that frame.
#[cfg(feature = "ui")]
#[derive(Resource, Default)]
struct MarkingUiCamera(Option<Entity>);

/// Bevy's UI draws through the highest-order camera on the primary window unless one is
/// marked, and after [`retarget_cameras`] none is on it, so the camera the UI would have
/// chosen gets the marker. Bevy chooses again every frame, so this does too, and a camera
/// spawned with a higher order takes the UI over while the old one still lives. Bevy's
/// choice counts inactive cameras, and so does this one, so a game sees the UI it would
/// see in a window (bevy_ui 0.20, `DefaultUiCamera::get`). A marker the game placed wins,
/// and [`yield_ui_camera`] keeps this from ever moving or removing one.
///
/// It is an exclusive system so that its insert lands while it runs, inside
/// [`MarkingUiCamera`], rather than in a command flush that a game's insert can share.
/// Change ticks could not tell two inserts of one flush apart.
#[cfg(feature = "ui")]
fn mark_ui_camera(world: &mut World) {
    use bevy::ui::IsDefaultUiCamera;
    let Some(image) = world.get_resource::<OffscreenTarget>().map(|target| target.image.clone()) else { return };
    let game_chose = world.query_filtered::<(), (With<Camera>, With<IsDefaultUiCamera>, Without<ChosenUiCamera>)>().iter(world).next().is_some();
    let chosen = if game_chose {
        None
    } else {
        world
            .query::<(Entity, &Camera, &RenderTarget)>()
            .iter(world)
            .filter(|(_, _, render_target)| matches!(render_target, RenderTarget::Image(target) if target.handle == image))
            .max_by_key(|(entity, camera, _)| (camera.order, *entity))
            .map(|(entity, _, _)| entity)
    };
    let before: Vec<(Entity, bool)> = world.query_filtered::<(Entity, Has<IsDefaultUiCamera>), With<ChosenUiCamera>>().iter(world).collect();
    let mut kept = false;
    for (entity, marked) in before {
        if Some(entity) == chosen && marked {
            kept = true;
        } else {
            world.entity_mut(entity).remove::<(IsDefaultUiCamera, ChosenUiCamera)>();
        }
    }
    if let Some(entity) = chosen && !kept {
        world.resource_mut::<MarkingUiCamera>().0 = Some(entity);
        world.entity_mut(entity).insert((IsDefaultUiCamera, ChosenUiCamera));
        world.resource_mut::<MarkingUiCamera>().0 = None;
    }
}

/// Gives way to a UI marker the game inserts on a camera, in the flush that inserts it.
/// On the camera [`mark_ui_camera`] chose, the marker becomes the game's. On any other
/// camera, birdwatch's marker goes, since Bevy rejects two marked cameras and, with none
/// left on the window to fall back to, the UI would have no camera until the next step.
#[cfg(feature = "ui")]
fn yield_ui_camera(insert: On<Insert<bevy::ui::IsDefaultUiCamera>>, marking: Res<MarkingUiCamera>, cameras: Query<(), With<Camera>>, chosen: Query<Entity, With<ChosenUiCamera>>, mut commands: Commands) {
    // Bevy reads the marker on cameras alone, so a marker elsewhere does not count.
    if marking.0 == Some(insert.entity) || !cameras.contains(insert.entity) { return; }
    for entity in &chosen {
        if entity == insert.entity {
            commands.entity(entity).try_remove::<ChosenUiCamera>();
        } else {
            commands.entity(entity).try_remove::<(bevy::ui::IsDefaultUiCamera, ChosenUiCamera)>();
        }
    }
}

/// Sends a screenshot the game takes of the primary window to the offscreen image, since
/// no window surface exists to read.
fn redirect_screenshot(add: On<Add<Screenshot>>, mut screenshots: Query<&mut Screenshot>, target: Option<Res<OffscreenTarget>>, primary: Query<Entity, With<PrimaryWindow>>) {
    let (Some(target), Ok(primary), Ok(mut screenshot)) = (target, primary.single(), screenshots.get_mut(add.entity)) else { return };
    if is_primary(&screenshot.0, primary) {
        screenshot.0 = target.render_target();
    }
}

/// Marks the camera [`mark_shadow_lod_origin`] gave Bevy's `ShadowLodOrigin` to. An entity
/// with Bevy's marker and without this one was marked by the game.
#[derive(Component)]
struct ChosenShadowLodOrigin;

/// The camera [`mark_shadow_lod_origin`] is inserting Bevy's `ShadowLodOrigin` on, while
/// it does, so [`yield_shadow_lod_origin`] can tell that insert from the game's.
///
/// It names the camera rather than holding a flag because a game's observer of that
/// insert runs inside it, and its own insert on another entity lands in the same flush.
/// A flag hid that insert too, and both markers stayed, so Bevy's lowest-entity rule could
/// take birdwatch's over the game's.
#[derive(Resource, Default)]
struct MarkingShadowLodOrigin(Option<Entity>);

/// Point and spot light shadows take their level-of-detail origin from the lowest entity
/// marked `ShadowLodOrigin`, else from the lowest camera on any window, else from the
/// lowest camera at all, with a warning (bevy_light 0.20, `get_shadow_lod_origin`). After
/// [`retarget_cameras`] no camera is on the primary window, so Bevy would fall through to
/// the last rule and could pick a camera that renders to a texture (#77). This marks the
/// camera the second rule would have picked in a window: the lowest among the cameras on
/// the offscreen image and those still on a window. When that camera is still on a window,
/// Bevy picks it unaided and nothing is marked. Bevy chooses again every frame, so this
/// does too, and a marker the game placed on any entity wins: this never moves or removes
/// one, and [`yield_shadow_lod_origin`] gives way to it.
///
/// It is an exclusive system for the reason `mark_ui_camera` is one: its insert lands
/// inside [`MarkingShadowLodOrigin`], apart from any insert of the game's.
fn mark_shadow_lod_origin(world: &mut World) {
    use bevy::camera::ShadowLodOrigin;
    let Some(image) = world.get_resource::<OffscreenTarget>().map(|target| target.image.clone()) else { return };
    let game_chose = world.query_filtered::<(), (With<ShadowLodOrigin>, Without<ChosenShadowLodOrigin>)>().iter(world).next().is_some();
    let chosen = if game_chose {
        None
    } else {
        world
            .query_filtered::<(Entity, &RenderTarget), With<Camera>>()
            .iter(world)
            .filter_map(|(entity, render_target)| match render_target {
                RenderTarget::Window(_) => Some((entity, false)),
                RenderTarget::Image(target) if target.handle == image => Some((entity, true)),
                _ => None,
            })
            .min_by_key(|(entity, _)| *entity)
            .and_then(|(entity, offscreen)| offscreen.then_some(entity))
    };
    let before: Vec<(Entity, bool)> = world.query_filtered::<(Entity, Has<ShadowLodOrigin>), With<ChosenShadowLodOrigin>>().iter(world).collect();
    let mut kept = false;
    for (entity, marked) in before {
        if Some(entity) == chosen && marked {
            kept = true;
        } else {
            world.entity_mut(entity).remove::<(ShadowLodOrigin, ChosenShadowLodOrigin)>();
        }
    }
    if let Some(entity) = chosen && !kept {
        world.resource_mut::<MarkingShadowLodOrigin>().0 = Some(entity);
        world.entity_mut(entity).insert((ShadowLodOrigin, ChosenShadowLodOrigin));
        world.resource_mut::<MarkingShadowLodOrigin>().0 = None;
    }
}

/// Gives way to a `ShadowLodOrigin` the game inserts, in the flush that inserts it. Bevy
/// takes the lowest marked entity, so birdwatch's marker on a lower camera would win over
/// the game's until the next step. On the camera [`mark_shadow_lod_origin`] chose, the
/// marker becomes the game's, so a later choice never takes it away.
fn yield_shadow_lod_origin(insert: On<Insert<bevy::camera::ShadowLodOrigin>>, marking: Res<MarkingShadowLodOrigin>, chosen: Query<Entity, With<ChosenShadowLodOrigin>>, mut commands: Commands) {
    if marking.0 == Some(insert.entity) { return; }
    for entity in &chosen {
        if entity == insert.entity {
            commands.entity(entity).try_remove::<ChosenShadowLodOrigin>();
        } else {
            commands.entity(entity).try_remove::<(bevy::camera::ShadowLodOrigin, ChosenShadowLodOrigin)>();
        }
    }
}
