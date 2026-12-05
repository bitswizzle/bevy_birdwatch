//! Shots: images of the frame the last step rendered, read back from the offscreen image
//! without rendering again (#80).
//!
//! A shot never runs Bevy's render sub-app. Bevy's render code assumes every render
//! follows a game update: a render of the unchanged world stripped lights of their
//! shadows (#76), completed GPU readbacks into the game, and blended TAA history once
//! more. Steps draw complete frames instead, since [`crate::headless`] compiles render
//! pipelines synchronously and each step waits for the shader files its frame lacked.

use std::time::{Duration, Instant};

use bevy::{
    asset::{AssetId, LoadState, RecursiveDependencyLoadState, RenderAssetUsages},
    prelude::*,
    render::{
        render_asset::RenderAssets,
        render_resource::{
            BufferDescriptor, BufferUsages, CachedPipelineState, CommandEncoderDescriptor, Extent3d, MapMode, PipelineCache, PipelineDescriptor, PollType, TexelCopyBufferInfo, TexelCopyBufferLayout, TextureDimension, TextureUsages,
        },
        renderer::{RenderDevice, RenderQueue},
        texture::GpuImage,
        view::ViewTargetAttachments,
        RenderApp,
    },
    shader::{Shader, ShaderCacheError},
};

use crate::{headless::OffscreenTarget, DriveError};

/// How long a shot waits for the GPU to return its image.
const READBACK_LIMIT: Duration = Duration::from_secs(10);

/// How long a step waits for the shader files the frame before it lacked.
const SHADER_LIMIT: Duration = Duration::from_secs(10);

/// Reads back the frame `app` last rendered. `rendered` says whether any step has
/// rendered yet. Fails with [`DriveError::Undrawn`] when that frame lacked a render
/// pipeline, unless `undrawn` accepts such a frame, which then logs a warning.
pub(crate) fn take(app: &App, rendered: bool, undrawn: bool) -> Result<Image, DriveError> {
    check_renderer(app)?;
    if !rendered { return Err(DriveError::NothingRendered); }
    if let Some(lacking) = lacking(app) {
        if !undrawn { return Err(lacking); }
        warn!("{lacking}");
    }
    read_back(app)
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

/// Copies the frame the last step rendered into a buffer, and returns its pixels once the
/// GPU has written them.
///
/// The frame is read from the texture the cameras drew into, which Bevy's
/// `ViewTargetAttachments` keeps until the next frame's views are prepared. It is the
/// offscreen image, except on a frame the game took a screenshot of: Bevy then draws
/// into a texture of the screenshot's and copies it back only once its screenshot shader
/// is ready, so the offscreen image could still hold the frame before (#80).
pub(crate) fn read_back(app: &App) -> Result<Image, DriveError> {
    let offscreen = app.world().resource::<OffscreenTarget>();
    let render = app.sub_app(RenderApp).world();
    let Some(gpu) = render.resource::<RenderAssets<GpuImage>>().get(offscreen.image.id()) else { return Err(DriveError::NothingRendered) };
    let drawn = offscreen.render_target().normalize(None).and_then(|target| render.resource::<ViewTargetAttachments>().get(&target)).map(|attachment| attachment.view.texture());
    let texture = drawn.unwrap_or(&gpu.texture);
    // A game may put an output attachment of its own in place, and wgpu rejects a copy out
    // of one made without `COPY_SRC` while the buffer still maps.
    if !texture.usage().contains(TextureUsages::COPY_SRC) {
        return Err(DriveError::Io("the frame drew into an output attachment the game made without TextureUsages::COPY_SRC, so it cannot be read back; give it that usage in driven runs".into()));
    }
    let device = render.resource::<RenderDevice>();
    let size = texture.size();
    let format = texture.format();
    let pixel = format.block_copy_size(None).ok_or_else(|| DriveError::Io(format!("cannot read back a shot of format {format:?}")))? as usize;
    let row = size.width as usize * pixel;
    // wgpu copies rows only at multiples of 256 bytes, so each row is padded in the buffer.
    let padded_row = RenderDevice::align_copy_bytes_per_row(row);
    let buffer = device.create_buffer(&BufferDescriptor { label: Some("birdwatch shot"), size: (padded_row * size.height as usize) as u64, usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST, mapped_at_creation: false });
    let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor { label: Some("birdwatch shot") });
    let layout = TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(padded_row as u32), rows_per_image: None };
    encoder.copy_texture_to_buffer(texture.as_image_copy(), TexelCopyBufferInfo { buffer: &buffer, layout }, size);
    render.resource::<RenderQueue>().submit([encoder.finish()]);

    let (sender, receiver) = std::sync::mpsc::channel();
    buffer.slice(..).map_async(MapMode::Read, move |result| { let _ = sender.send(result); });
    let started = Instant::now();
    let mapped = loop {
        // The mapping completes only while the device is polled.
        let _ = device.poll(PollType::Poll);
        match receiver.recv_timeout(Duration::from_millis(1)) {
            Ok(result) => break result,
            Err(_) if started.elapsed() > READBACK_LIMIT => return Err(DriveError::ShotTimeout(READBACK_LIMIT)),
            Err(_) => {}
        }
    };
    mapped.map_err(|e| DriveError::Io(format!("cannot read a shot back from the GPU: {e}")))?;
    let mut pixels = Vec::with_capacity(row * size.height as usize);
    {
        let padded = buffer.slice(..).get_mapped_range().map_err(|e| DriveError::Io(format!("cannot read a shot back from the GPU: {e}")))?;
        for line in padded.chunks(padded_row) { pixels.extend_from_slice(&line[..row]); }
    }
    buffer.unmap();
    Ok(Image::new(Extent3d { depth_or_array_layers: 1, ..size }, TextureDimension::D2, pixels, format, RenderAssetUsages::MAIN_WORLD))
}

/// The render pipelines the game queued that the frame `app` last rendered could not use,
/// as a [`DriveError::Undrawn`], or `None` when it could use all of them. A pipeline is
/// waiting while its shader file loads or it compiles, and failed once its shader failed
/// to compile, which Bevy does not retry (`PipelineCache::process_pipeline`). A waiting
/// pipeline that compiled before the frame drew stays among Bevy's waiting ones until the
/// next render, so only the pipeline's state counts.
pub(crate) fn lacking(app: &App) -> Option<DriveError> {
    let render = app.get_sub_app(RenderApp)?;
    let (mut waiting, mut failed) = (0, Vec::<String>::new());
    for pipeline in render.world().resource::<PipelineCache>().pipelines() {
        match &pipeline.state {
            CachedPipelineState::Ok(_) => {}
            CachedPipelineState::Err(error @ (ShaderCacheError::ProcessShaderError(_) | ShaderCacheError::CreateShaderModule(_))) => {
                // One broken shader fails every pipeline built from it, so each error is
                // listed once.
                let error = error.to_string().trim_end().to_string();
                if !failed.contains(&error) { failed.push(error); }
            }
            _ => waiting += 1,
        }
    }
    (waiting > 0 || !failed.is_empty()).then_some(DriveError::Undrawn { waiting, failed })
}

/// Runs the pipeline queue a second time before the frame draws, so a pipeline whose
/// shader arrived this frame compiles in it. Bevy runs the queue once a frame, and a
/// pipeline that failed for a missing shader only goes back to it on that run, to compile
/// on the next, unless the shader's arrival queued it again, which it does not for every
/// pipeline (`PipelineCache::process_pipeline`). A material added to a scene that had
/// drawn already showed one frame after its shader arrived without this run (#80).
pub(crate) fn run_pipeline_queue_again(mut cache: ResMut<PipelineCache>) {
    cache.process_queue();
}

/// The shaders whose files the last frame lacked, for the next step to wait for in
/// [`await_shaders`]. The driver sets it after each step that lacked some.
#[derive(Resource)]
pub(crate) struct AwaitedShaders(Vec<AssetId<Shader>>);

/// Notes the shaders whose files the frame `app` last rendered lacked, for the next step
/// to wait for, or clears the note when it lacked none.
pub(crate) fn note_lacking_shaders(app: &mut App) {
    let Some(render) = app.get_sub_app(RenderApp) else { return };
    let cache = render.world().resource::<PipelineCache>();
    let pipelines: Vec<_> = cache.pipelines().collect();
    let shaders: Vec<AssetId<Shader>> = cache
        .waiting_pipelines()
        .filter_map(|id| pipelines.get(id))
        .filter(|p| !matches!(p.state, CachedPipelineState::Ok(_)))
        .flat_map(|p| shaders_of(&p.descriptor))
        .collect();
    let world = app.world_mut();
    if shaders.is_empty() { world.remove_resource::<AwaitedShaders>(); } else { world.insert_resource(AwaitedShaders(shaders)); }
}

/// Waits in `PreUpdate`, up to [`SHADER_LIMIT`], until the shader files the last frame
/// lacked have loaded with their imports, so this frame draws with them.
///
/// The asset server marks a load done only when Bevy's `handle_internal_asset_events`
/// takes its result into the world, at the start of `PreUpdate`, so a wait between steps
/// never sees one finish. This system runs after it, before the asset events go out, and
/// takes in each load as it finishes, as that system would on the next frame. Bevy offers
/// no list of the loads still running, so a step cannot wait for a shader before a
/// pipeline asks for it, and the frame that first asks lacks it. Material shaders start
/// loading when the app is built, so that frame is in practice the first one.
pub(crate) fn await_shaders(world: &mut World) {
    let Some(AwaitedShaders(shaders)) = world.remove_resource::<AwaitedShaders>() else { return };
    let loading = |assets: &AssetServer, id: &AssetId<Shader>| {
        // Shaders Bevy adds as values have no load state and are never loading.
        matches!(assets.get_load_state(*id), Some(LoadState::Loading)) || matches!(assets.get_recursive_dependency_load_state(*id), Some(RecursiveDependencyLoadState::Loading))
    };
    let started = Instant::now();
    while shaders.iter().any(|id| loading(world.resource::<AssetServer>(), id)) && started.elapsed() < SHADER_LIMIT {
        std::thread::sleep(Duration::from_millis(1));
        bevy::asset::handle_internal_asset_events(world);
    }
}

/// The shaders a pipeline compiles from.
fn shaders_of(descriptor: &PipelineDescriptor) -> Vec<AssetId<Shader>> {
    match descriptor {
        PipelineDescriptor::RenderPipelineDescriptor(d) => std::iter::once(d.vertex.shader.id()).chain(d.fragment.as_ref().map(|f| f.shader.id())).collect(),
        PipelineDescriptor::ComputePipelineDescriptor(d) => vec![d.shader.id()],
        PipelineDescriptor::MeshPipelineDescriptor(d) => d.task.iter().map(|t| t.shader.id()).chain([d.mesh.shader.id()]).chain(d.fragment.as_ref().map(|f| f.shader.id())).collect(),
    }
}

/// How long a driver being dropped waits for its render pipelines to finish compiling.
const DROP_LIMIT: Duration = Duration::from_secs(2);

/// Waits, up to [`DROP_LIMIT`], until no render pipeline is compiling, so the app can be
/// dropped. Dropping an app while its pipelines compile on the task pool crashed the
/// process at exit with NVIDIA's driver. [`crate::headless`] compiles synchronously, but a
/// game that sets its own `RenderPlugin` after it compiles on the task pool again.
///
/// The wait is capped because a pipeline whose shaders have not loaded fails and starts
/// again on every check, and its shaders load only when the game steps. Such a compile
/// never reaches the GPU driver, so ending the process during one is safe.
pub(crate) fn finish_compiling(app: &mut App) {
    let Some(render) = app.get_sub_app_mut(RenderApp) else { return };
    let started = Instant::now();
    let compiling = |world: &World| {
        let cache = world.resource::<PipelineCache>();
        let pipelines: Vec<_> = cache.pipelines().collect();
        cache.waiting_pipelines().any(|id| pipelines.get(id).is_some_and(|p| matches!(p.state, CachedPipelineState::Creating(_))))
    };
    while compiling(render.world()) && started.elapsed() < DROP_LIMIT {
        std::thread::sleep(Duration::from_millis(1));
        render.world_mut().resource_mut::<PipelineCache>().process_queue();
    }
}
