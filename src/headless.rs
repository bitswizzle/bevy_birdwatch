use std::sync::atomic::{AtomicBool, Ordering};

use bevy::{
    app::PluginGroupBuilder,
    camera::{ImageRenderTarget, RenderTarget},
    prelude::*,
    render::{
        render_resource::{TextureFormat, TextureUsages},
        view::screenshot::Screenshot,
    },
    window::{PrimaryWindow, WindowRef},
};

/// Set once the first driven app in this process keeps its `LogPlugin`.
static LOGGER_CLAIMED: AtomicBool = AtomicBool::new(false);

/// Prepares a game's default plugins for a driven run, and returns them for the game to
/// build its app with.
///
/// The run gets no OS window, no pipelined rendering, no gamepads plugged into the machine
/// (with the `gilrs` feature), and no sound (with the `audio` feature). Every camera that would draw to the primary
/// window draws into an offscreen image of the window's size instead, and screenshots
/// of the primary window read that image. A plugin the game left out is skipped.
///
/// Only the first driven app in a process keeps its `LogPlugin`, since the global logger
/// can be set once. Later apps log through it.
pub fn headless(plugins: PluginGroupBuilder) -> PluginGroupBuilder {
    let mut plugins = plugins;
    #[cfg(feature = "winit")]
    { plugins = without::<bevy::winit::WinitPlugin>(plugins); }
    // Pipelined rendering draws frame N while frame N + 1 updates, so a shot taken after
    // a step would show the frame before it.
    plugins = without::<bevy::render::pipelined_rendering::PipelinedRenderingPlugin>(plugins);
    #[cfg(feature = "gilrs")]
    { plugins = without::<bevy::gilrs::GilrsPlugin>(plugins); }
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
struct OffscreenPlugin;

impl Plugin for OffscreenPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(PostUpdate, retarget_cameras.before(bevy::camera::CameraUpdateSystems))
            .add_observer(redirect_screenshot);
        #[cfg(feature = "ui")]
        app.add_systems(PostUpdate, mark_ui_camera.after(retarget_cameras).before(bevy::camera::CameraUpdateSystems));
        // Bevy starts queued sounds in its private `AudioPlaybackSystems` set, which
        // bevy_audio 0.19 orders after transform propagation, so muting before propagation
        // mutes before the frame's sounds start.
        #[cfg(feature = "audio")]
        app.add_systems(PostUpdate, silence.before(bevy::transform::TransformSystems::Propagate));
    }

    /// Creates the image once every plugin is built, before the first step, so a driver
    /// can shoot or record from frame 0. `WindowPlugin` spawns the primary window while it
    /// builds, so the window's size is known here.
    fn finish(&self, app: &mut App) {
        let world = app.world_mut();
        #[cfg(feature = "audio")]
        if let Some(mut volume) = world.get_resource_mut::<bevy::audio::GlobalVolume>() { volume.volume = bevy::audio::Volume::SILENT; }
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

/// Keeps a driven run silent: it plays beside other work and shows no window, so nothing
/// it plays should reach the speakers. Muting through the global volume keeps Bevy's
/// audio running, so the game's own audio code works, and a game that sets the volume,
/// such as from its settings, is muted again before Bevy starts the frame's sounds. Replacing
/// `AudioPlugin` in the group instead would drop the game's own audio settings.
#[cfg(feature = "audio")]
fn silence(volume: Option<ResMut<bevy::audio::GlobalVolume>>) {
    let Some(mut volume) = volume else { return };
    if volume.is_changed() && volume.volume != bevy::audio::Volume::SILENT { volume.volume = bevy::audio::Volume::SILENT; }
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

/// Bevy's UI draws through the highest-order camera on the primary window unless one is
/// marked, and after [`retarget_cameras`] none is on it, so the camera the UI would have
/// chosen gets the marker. A camera the game marked itself keeps it.
#[cfg(feature = "ui")]
fn mark_ui_camera(mut commands: Commands, target: Res<OffscreenTarget>, cameras: Query<(Entity, &Camera, &RenderTarget)>, marked: Query<(), With<bevy::ui::IsDefaultUiCamera>>) {
    if !marked.is_empty() { return; }
    let on_target = |render_target: &RenderTarget| matches!(render_target, RenderTarget::Image(image) if image.handle == target.image);
    let chosen = cameras.iter().filter(|(_, _, render_target)| on_target(render_target)).max_by_key(|(entity, camera, _)| (camera.order, *entity));
    if let Some((entity, _, _)) = chosen { commands.entity(entity).insert(bevy::ui::IsDefaultUiCamera); }
}

/// Sends a screenshot the game takes of the primary window to the offscreen image, since
/// no window surface exists to read.
fn redirect_screenshot(add: On<Add, Screenshot>, mut screenshots: Query<&mut Screenshot>, target: Option<Res<OffscreenTarget>>, primary: Query<Entity, With<PrimaryWindow>>) {
    let (Some(target), Ok(primary), Ok(mut screenshot)) = (target, primary.single(), screenshots.get_mut(add.entity)) else { return };
    if is_primary(&screenshot.0, primary) {
        screenshot.0 = target.render_target();
    }
}
