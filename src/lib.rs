//! PROTOTYPE: drive a Bevy app frame by frame, offscreen, from a test or a tool.
//!
//! [`Driver`] owns the `App` and advances it only when asked. Input goes in as Bevy's own
//! messages between frames, the world is open for typed reads, and shots read back the
//! offscreen image without advancing the game.

use std::{
    fs::File,
    io::{BufReader, BufWriter, Read, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use bevy::{
    app::{PluginGroupBuilder, PluginsState},
    camera::{ImageRenderTarget, RenderTarget},
    input::{keyboard::{Key, KeyboardInput, NativeKey}, ButtonState},
    picking::pointer::{Location, PointerAction, PointerButton, PointerId, PointerInput},
    prelude::*,
    render::{
        renderer::RenderDevice,
        render_resource::{PipelineCache, PollType, TextureFormat, TextureUsages},
        view::screenshot::{CapturedScreenshots, Screenshot},
        RenderApp,
    },
    time::TimeUpdateStrategy,
    ui::IsDefaultUiCamera,
    window::{PrimaryWindow, WindowRef},
};

/// Sets default plugins up for a driven run: no OS window, no pipelined rendering, and
/// every primary-window camera retargeted to an offscreen image.
pub fn headless(plugins: PluginGroupBuilder) -> PluginGroupBuilder {
    let mut plugins = plugins;
    if plugins.contains::<bevy::winit::WinitPlugin>() { plugins = plugins.disable::<bevy::winit::WinitPlugin>(); }
    // Pipelined rendering draws frame N while frame N+1 updates, so a shot taken after a
    // step would show the previous frame.
    if plugins.contains::<bevy::render::pipelined_rendering::PipelinedRenderingPlugin>() {
        plugins = plugins.disable::<bevy::render::pipelined_rendering::PipelinedRenderingPlugin>();
    }
    plugins.add(OffscreenPlugin)
}

/// Drives an `App` one frame at a time. Each frame advances game time by exactly 1/60 s.
pub struct Driver {
    app: App,
    frame: u64,
    out: PathBuf,
    recording: Option<Recording>,
    /// Wall time spent waiting for shot readbacks, for the prototype's cost report.
    pub readback: Duration,
    /// Wall time spent re-rendering until pipelines compiled, for the same report.
    pub settling: Duration,
    /// Recorded frames that rendered before their pipelines were ready.
    pub incomplete_frames: u32,
}

/// Frames captured since recording started, as raw RGBA appended to a scratch file.
struct Recording {
    file: BufWriter<File>,
    path: PathBuf,
    size: (u32, u32),
    frames: u32,
}

impl Driver {
    /// Takes a built app (plugins added, not run) and readies it to step. Shots go to `out`.
    pub fn new(mut app: App, out: impl Into<PathBuf>) -> Self {
        while app.plugins_state() == PluginsState::Adding {
            bevy::tasks::tick_global_task_pools_on_main_thread();
        }
        app.finish();
        app.cleanup();
        app.insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_secs_f64(1.0 / 60.0)));
        let out = out.into();
        std::fs::create_dir_all(&out).expect("create the output folder");
        Self { app, frame: 0, out, recording: None, readback: Duration::ZERO, settling: Duration::ZERO, incomplete_frames: 0 }
    }

    /// Frames stepped so far.
    pub fn frame(&self) -> u64 {
        self.frame
    }

    /// PROTOTYPE: the app, for debugging.
    pub fn app(&self) -> &App {
        &self.app
    }

    pub fn world(&self) -> &World {
        self.app.world()
    }

    pub fn world_mut(&mut self) -> &mut World {
        self.app.world_mut()
    }

    /// Runs `n` frames. While recording, each frame is captured as it renders.
    pub fn step(&mut self, n: u32) -> &mut Self {
        for _ in 0..n {
            let shot = self.recording.is_some().then(|| self.request_shot());
            self.app.update();
            self.frame += 1;
            if let Some(entity) = shot {
                let mut image = self.collect(entity);
                // A frame rendered while a pipeline it needs still compiles leaves out
                // whatever that pipeline draws, so it is re-captured once settled.
                if self.pipelines_waiting() > 0 {
                    self.incomplete_frames += 1;
                    image = self.capture();
                }
                let rec = self.recording.as_mut().unwrap();
                rec.size = (image.width(), image.height());
                rec.file.write_all(image.as_raw()).unwrap();
                rec.frames += 1;
            }
            if let Some(exit) = self.app.should_exit() { panic!("app exited at frame {}: {exit:?}", self.frame); }
        }
        self
    }

    /// The current frame as an image, without advancing the game: the render world
    /// re-renders the unchanged main world, once every pipeline it needs has compiled,
    /// with a screenshot attached.
    pub fn capture(&mut self) -> image::RgbaImage {
        self.settle();
        let entity = self.request_shot();
        self.render_again();
        self.collect(entity)
    }

    /// Render pipelines queued and not compiled yet. Bevy compiles them on a task pool and
    /// draws without them meanwhile; a driven frame takes milliseconds rather than 1/60 s,
    /// so early frames come before the sprite pipeline is ready.
    fn pipelines_waiting(&self) -> usize {
        self.app.sub_app(RenderApp).world().resource::<PipelineCache>().waiting_pipelines().count()
    }

    /// Re-renders the current frame until no pipeline waits, so a shot shows everything.
    fn settle(&mut self) {
        let started = Instant::now();
        while self.pipelines_waiting() > 0 {
            if started.elapsed() > Duration::from_secs(10) {
                warn!("{} pipelines still compiling after 10 s; the shot may be incomplete", self.pipelines_waiting());
                return;
            }
            std::thread::sleep(Duration::from_millis(1));
            self.render_again();
        }
        self.settling += started.elapsed();
    }

    /// Runs the render world on the unchanged main world.
    fn render_again(&mut self) {
        // Each render sends its time into a one-slot channel that only the main world's
        // `time_system` empties, so a second render without a main update would panic.
        // The manual time strategy ignores the value, so dropping it changes nothing.
        if let Some(receiver) = self.app.world().get_resource::<bevy::time::TimeReceiver>() { let _ = receiver.0.try_recv(); }
        self.app.update_sub_app_by_label(RenderApp);
    }

    /// Saves the current frame as `<out>/<name>.png` and returns the path.
    pub fn shot(&mut self, name: &str) -> PathBuf {
        let path = self.out.join(format!("{name}.png"));
        self.capture().save(&path).unwrap();
        path
    }

    fn target(&self) -> Handle<Image> {
        self.app.world().resource::<OffscreenTarget>().image.clone()
    }

    fn request_shot(&mut self) -> Entity {
        let target = self.target();
        self.app.world_mut().spawn(Screenshot::image(target)).id()
    }

    /// Waits for `entity`'s screenshot to come back from the GPU and despawns it.
    fn collect(&mut self, entity: Entity) -> image::RgbaImage {
        let started = Instant::now();
        let device = self.app.sub_app(RenderApp).world().resource::<RenderDevice>().clone();
        let receiver = self.app.world().resource::<CapturedScreenshots>().0.clone();
        let image = {
            let receiver = receiver.lock().unwrap();
            loop {
                // Bevy maps the readback buffer inside a task on the async compute pool
                // (`collect_screenshots`, bevy_render 0.19.1), so a single poll can run
                // before the mapping is requested and then nothing would poll again.
                device.poll(PollType::wait_indefinitely()).expect("poll the GPU");
                match receiver.recv_timeout(Duration::from_millis(1)) {
                    Ok((from, image)) if from == entity => break image,
                    Ok(_) => {}
                    Err(_) if started.elapsed() > Duration::from_secs(10) => panic!("no screenshot readback after 10 s"),
                    Err(_) => {}
                }
            }
        };
        self.app.world_mut().despawn(entity);
        self.readback += started.elapsed();
        image.try_into_dynamic().expect("convert the shot").to_rgba8()
    }

    // --- input -------------------------------------------------------------------

    fn primary_window(&mut self) -> Entity {
        self.app.world_mut().query_filtered::<Entity, With<PrimaryWindow>>().single(self.app.world()).unwrap()
    }

    fn key(&mut self, key: KeyCode, state: ButtonState) {
        let window = self.primary_window();
        self.app.world_mut().write_message(KeyboardInput { key_code: key, logical_key: Key::Unidentified(NativeKey::Unidentified), state, text: None, repeat: false, window });
    }

    /// Presses `key`; the game sees it on the next step.
    pub fn press(&mut self, key: KeyCode) -> &mut Self {
        self.key(key, ButtonState::Pressed);
        self
    }

    /// Releases `key`; the game sees it on the next step.
    pub fn release(&mut self, key: KeyCode) -> &mut Self {
        self.key(key, ButtonState::Released);
        self
    }

    /// Holds `key` down for exactly `frames` frames, then releases it on the next step.
    pub fn hold(&mut self, key: KeyCode, frames: u32) -> &mut Self {
        self.press(key).step(frames).release(key)
    }

    fn pointer(&mut self, position: Vec2, action: PointerAction) {
        let window = self.primary_window();
        let target = OffscreenTarget::render_target(self.target()).normalize(Some(window)).unwrap();
        self.app.world_mut().write_message(PointerInput { pointer_id: PointerId::Mouse, location: Location { target, position }, action });
    }

    /// Clicks at a position in logical pixels from the top left: move, press, release,
    /// one frame apart.
    pub fn click_at(&mut self, position: Vec2) -> &mut Self {
        self.pointer(position, PointerAction::Move { delta: Vec2::ZERO });
        self.step(1);
        self.pointer(position, PointerAction::Press(PointerButton::Primary));
        self.step(1);
        self.pointer(position, PointerAction::Release(PointerButton::Primary));
        self.step(1)
    }

    /// Clicks the centre of the UI text reading `label`. Panics with the visible labels
    /// when none matches.
    pub fn click_text(&mut self, label: &str) -> &mut Self {
        let scale = self.app.world_mut().query_filtered::<&Window, With<PrimaryWindow>>().single(self.app.world()).unwrap().scale_factor();
        let mut texts = self.app.world_mut().query::<(&Text, &UiGlobalTransform, &InheritedVisibility)>();
        let mut seen = Vec::new();
        let mut hit = None;
        for (text, at, visible) in texts.iter(self.app.world()) {
            if !visible.get() { continue; }
            if text.0 == label { hit = Some(at.translation / scale); }
            seen.push(text.0.clone());
        }
        let Some(position) = hit else { panic!("no UI text {label:?}; visible: {seen:?}") };
        self.click_at(position)
    }

    /// Clicks where `entity` shows on screen, through the first 2D camera.
    pub fn click_entity(&mut self, entity: Entity) -> &mut Self {
        let world = self.app.world_mut();
        let at = world.get::<GlobalTransform>(entity).expect("entity has a transform").translation();
        let mut cameras = world.query_filtered::<(&Camera, &GlobalTransform), With<Camera2d>>();
        let (camera, view) = cameras.iter(world).next().expect("a 2D camera");
        let position = camera.world_to_viewport(view, at).expect("entity on screen");
        self.click_at(position)
    }

    /// Clicks the entity with this `Name`.
    pub fn click_named(&mut self, name: &str) -> &mut Self {
        let world = self.app.world_mut();
        let entity = world.query::<(Entity, &Name)>().iter(world).find(|(_, n)| n.as_str() == name).map(|(e, _)| e).unwrap_or_else(|| panic!("no entity named {name:?}"));
        self.click_entity(entity)
    }

    // --- recording ---------------------------------------------------------------

    /// Captures every frame stepped from now until [`Driver::stop_recording`].
    pub fn start_recording(&mut self) -> &mut Self {
        let path = self.out.join(".recording.rgba");
        let file = BufWriter::new(File::create(&path).unwrap());
        self.recording = Some(Recording { file, path, size: (0, 0), frames: 0 });
        self
    }

    /// Ends the recording and writes it as an animated PNG at 60 fps, `<out>/<name>.png`.
    pub fn stop_recording(&mut self, name: &str) -> PathBuf {
        let rec = self.recording.take().expect("recording");
        let raw = rec.file.into_inner().unwrap();
        drop(raw);
        let out = self.out.join(format!("{name}.png"));
        write_apng(&rec.path, rec.size, rec.frames, &out);
        #[cfg(feature = "av1")]
        av1::write_mp4(&rec.path, rec.size, rec.frames, &self.out.join(format!("{name}.mp4")));
        std::fs::remove_file(&rec.path).ok();
        out
    }
}

fn frames(raw: &Path, (w, h): (u32, u32)) -> impl Iterator<Item = Vec<u8>> {
    let mut reader = BufReader::new(File::open(raw).unwrap());
    std::iter::from_fn(move || {
        let mut frame = vec![0; (w * h * 4) as usize];
        reader.read_exact(&mut frame).ok().map(|()| frame)
    })
}

fn write_apng(raw: &Path, size: (u32, u32), count: u32, out: &Path) {
    let mut encoder = png::Encoder::new(BufWriter::new(File::create(out).unwrap()), size.0, size.1);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_animated(count, 0).unwrap();
    encoder.set_frame_delay(1, 60).unwrap();
    let mut writer = encoder.write_header().unwrap();
    for frame in frames(raw, size) {
        writer.write_image_data(&frame).unwrap();
    }
    writer.finish().unwrap();
}

#[cfg(feature = "av1")]
mod av1 {
    use std::{fs::File, io::BufWriter, path::Path};

    use muxide::api::{MuxerBuilder, VideoCodec};
    use rav1e::{color::*, prelude::*};

    /// Encodes the raw RGBA frames as AV1 at 60 fps into an MP4 at `out`.
    pub fn write_mp4(raw: &Path, (w, h): (u32, u32), _count: u32, out: &Path) {
        let started = std::time::Instant::now();
        let encoder = EncoderConfig {
            width: w as usize,
            height: h as usize,
            time_base: Rational::new(1, 60),
            bit_depth: 8,
            chroma_sampling: ChromaSampling::Cs420,
            pixel_range: PixelRange::Limited,
            color_description: Some(ColorDescription { color_primaries: ColorPrimaries::BT709, transfer_characteristics: TransferCharacteristics::BT709, matrix_coefficients: MatrixCoefficients::BT709 }),
            speed_settings: SpeedSettings::from_preset(10),
            // rav1e parallelises across tiles; with its defaults a 720p frame used one
            // core and encoded at 7 fps in a release build, against 95 fps with these.
            tiles: 16,
            low_latency: true,
            ..Default::default()
        };
        let mut ctx: Context<u8> = Config::new().with_encoder_config(encoder).with_threads(0).new_context().expect("rav1e context");
        let mut muxer = MuxerBuilder::new(BufWriter::new(File::create(out).unwrap())).video(VideoCodec::Av1, w, h, 60.0).build().expect("mp4 muxer");
        let drain = |ctx: &mut Context<u8>, muxer: &mut muxide::api::Muxer<BufWriter<File>>| loop {
            match ctx.receive_packet() {
                Ok(packet) => muxer.write_video(packet.input_frameno as f64 / 60.0, &packet.data, packet.frame_type == FrameType::KEY).expect("mux a packet"),
                Err(EncoderStatus::Encoded) => {}
                Err(EncoderStatus::NeedMoreData | EncoderStatus::LimitReached) => break,
                Err(e) => panic!("rav1e: {e:?}"),
            }
        };
        for rgba in super::frames(raw, (w, h)) {
            let mut frame = ctx.new_frame();
            let (y, u, v) = to_yuv420(&rgba, w as usize, h as usize);
            frame.planes[0].copy_from_raw_u8(&y, w as usize, 1);
            frame.planes[1].copy_from_raw_u8(&u, w as usize / 2, 1);
            frame.planes[2].copy_from_raw_u8(&v, w as usize / 2, 1);
            ctx.send_frame(frame).expect("send a frame");
            drain(&mut ctx, &mut muxer);
        }
        ctx.flush();
        drain(&mut ctx, &mut muxer);
        let stats = muxer.finish_with_stats().expect("finish the mp4");
        println!("av1: {} frames, {} KB in {:?}", stats.video_frames, stats.bytes_written / 1024, started.elapsed());
    }

    /// BT.709 limited-range Y'CbCr, chroma averaged over 2x2 blocks.
    fn to_yuv420(rgba: &[u8], w: usize, h: usize) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let mut y = vec![0u8; w * h];
        let (mut u, mut v) = (vec![0u8; w * h / 4], vec![0u8; w * h / 4]);
        for row in 0..h {
            for col in 0..w {
                let p = &rgba[(row * w + col) * 4..];
                let (r, g, b) = (p[0] as f32, p[1] as f32, p[2] as f32);
                y[row * w + col] = (16.0 + (0.2126 * r + 0.7152 * g + 0.0722 * b) * 219.0 / 255.0).round() as u8;
            }
        }
        for row in 0..h / 2 {
            for col in 0..w / 2 {
                let (mut r, mut g, mut b) = (0.0, 0.0, 0.0);
                for (dy, dx) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
                    let p = &rgba[((row * 2 + dy) * w + col * 2 + dx) * 4..];
                    r += p[0] as f32 / 4.0;
                    g += p[1] as f32 / 4.0;
                    b += p[2] as f32 / 4.0;
                }
                u[row * w / 2 + col] = (128.0 + (-0.1146 * r - 0.3854 * g + 0.5 * b) * 224.0 / 255.0).round() as u8;
                v[row * w / 2 + col] = (128.0 + (0.5 * r - 0.4542 * g - 0.0458 * b) * 224.0 / 255.0).round() as u8;
            }
        }
        (y, u, v)
    }
}

// --- offscreen ---------------------------------------------------------------------

/// The image the primary window's cameras draw into during a driven run.
#[derive(Resource, Clone, Debug)]
pub struct OffscreenTarget {
    pub image: Handle<Image>,
}

impl OffscreenTarget {
    fn render_target(image: Handle<Image>) -> RenderTarget {
        RenderTarget::Image(ImageRenderTarget { handle: image, scale_factor: 1.0 })
    }
}

/// Retargets every primary-window camera to an [`OffscreenTarget`] the window's size.
pub struct OffscreenPlugin;

impl Plugin for OffscreenPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(PreStartup, create_target).add_systems(PostUpdate, retarget_cameras.before(bevy::camera::CameraUpdateSystems));
    }
}

fn create_target(mut commands: Commands, mut images: ResMut<Assets<Image>>, window: Single<&Window, With<PrimaryWindow>>) {
    let (width, height) = (window.physical_width().max(1), window.physical_height().max(1));
    let mut image = Image::new_target_texture(width, height, TextureFormat::Rgba8UnormSrgb, None);
    image.texture_descriptor.usage |= TextureUsages::COPY_SRC;
    commands.insert_resource(OffscreenTarget { image: images.add(image) });
}

fn retarget_cameras(mut commands: Commands, target: Res<OffscreenTarget>, primary: Single<Entity, With<PrimaryWindow>>, mut cameras: Query<(Entity, &Camera, &mut RenderTarget, Has<IsDefaultUiCamera>)>) {
    let mut chosen: Option<(isize, Entity)> = None;
    let mut marked = false;
    for (entity, camera, mut render_target, ui) in &mut cameras {
        let on_window = match &*render_target {
            RenderTarget::Window(WindowRef::Primary) => true,
            RenderTarget::Window(WindowRef::Entity(w)) => *w == *primary,
            _ => false,
        };
        if on_window { *render_target = OffscreenTarget::render_target(target.image.clone()); }
        marked |= ui;
        if on_window && chosen.is_none_or(|c| (camera.order, entity) > c) { chosen = Some((camera.order, entity)); }
    }
    if let (false, Some((_, entity))) = (marked, chosen) { commands.entity(entity).insert(IsDefaultUiCamera); }
}
