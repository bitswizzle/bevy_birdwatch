//! PROTOTYPE: the questions the driver prototype answers, as tests that print what they
//! see. Run with `cargo test -p birdwatch-demo --features dev -- --nocapture`.

use std::time::Instant;

use bevy::prelude::*;
use bevy_birdwatch::{headless, Driver};
use birdwatch_demo::{MeadowPlugin, Player, Score, Screen, SPEED};

fn meadow(name: &str) -> Driver {
    let mut app = App::new();
    app.add_plugins((headless(DefaultPlugins.build()), MeadowPlugin));
    Driver::new(app, format!("{}/../target/birdwatch/{name}", env!("CARGO_MANIFEST_DIR")))
}

fn recorded_dir(name: &str) -> std::path::PathBuf {
    format!("{}/../target/birdwatch/{name}", env!("CARGO_MANIFEST_DIR")).into()
}

fn state(bw: &Driver) -> String {
    let screen = bw.world().resource::<State<Screen>>().get();
    let score = bw.world().resource::<Score>();
    format!("frame {:>4}  {screen:?}  {score:?}", bw.frame())
}

/// UI clicks, keyboard, world-space clicks and typed world reads, frame by frame.
#[test]
fn play_a_round() {
    let started = Instant::now();
    let mut bw = meadow("round");
    println!("ready in {:?}", started.elapsed());
    bw.step(3);
    println!("{}  shot {}", state(&bw), bw.shot("menu").display());

    bw.click_text("PLAY").step(1);
    println!("{}  after PLAY", state(&bw));
    assert_eq!(*bw.world().resource::<State<Screen>>().get(), Screen::Playing);

    // 30 frames at 1/60 s each move the player exactly SPEED / 2 to the right.
    bw.hold(KeyCode::KeyD, 30).step(1);
    let mut players = bw.world_mut().query_filtered::<&Transform, With<Player>>();
    let x = players.single(bw.world()).unwrap().translation.x;
    println!("{}  player x {x}", state(&bw));
    assert!((x - SPEED / 2.0).abs() < 1e-3, "player at {x}");
    assert_eq!(bw.world().resource::<Score>().seeds, 1);

    bw.click_named("Robin").step(1);
    println!("{}  after clicking Robin  shot {}", state(&bw), bw.shot("spotted").display());
    assert_eq!(bw.world().resource::<Score>().birds, 1);
    println!("total {:?}, readback {:?}, settling {:?}", started.elapsed(), bw.readback, bw.settling);
}

/// A shot taken after a step, by re-rendering, equals the frame as it first rendered.
#[test]
fn capture_shows_the_current_frame() {
    let mut bw = meadow("exact");
    bw.step(3).click_text("PLAY").step(1).press(KeyCode::KeyD).step(10);
    // The recorded frame is the one the normal update rendered, with its shot requested
    // before the update.
    bw.start_recording().step(1);
    let frame_before = bw.frame();
    let rerendered = bw.capture();
    rerendered.save(recorded_dir("exact").join("rerendered.png")).unwrap();
    assert_eq!(bw.frame(), frame_before, "capture must not advance the game");
    let recorded = bw.stop_recording("one-frame");
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&recorded).unwrap()));
    let mut reader = decoder.read_info().unwrap();
    let mut buf = vec![0; reader.output_buffer_size().unwrap()];
    reader.next_frame(&mut buf).unwrap();
    let differing = buf.chunks(4).zip(rerendered.as_raw().chunks(4)).filter(|(a, b)| a != b).count();
    println!("incomplete recorded frames re-captured: {}", bw.incomplete_frames);
    println!("frame {frame_before}: {differing} of {} pixels differ between the rendered and the re-rendered frame", buf.len() / 4);
    if differing > 0 {
        let dir = recorded_dir("exact");
        image::RgbaImage::from_raw(rerendered.width(), rerendered.height(), buf).unwrap().save(dir.join("differing-recorded.png")).unwrap();
        rerendered.save(dir.join("differing-rerendered.png")).unwrap();
    }
    assert_eq!(differing, 0);
}

/// Two games in one test process, stepped alternately.
#[test]
fn two_apps_side_by_side() {
    let (mut a, mut b) = (meadow("two-a"), meadow("two-b"));
    a.step(3).click_text("PLAY").step(1);
    b.step(3);
    a.hold(KeyCode::KeyW, 20).step(1);
    b.click_text("PLAY").step(1).hold(KeyCode::KeyS, 20).step(1);
    println!("a: {}  b: {}", state(&a), state(&b));
    a.shot("a");
    b.shot("b");
    assert_eq!(*a.world().resource::<State<Screen>>().get(), Screen::Playing);
    assert_eq!(*b.world().resource::<State<Screen>>().get(), Screen::Playing);
}

/// What a frame costs with and without capturing it, and what encoding costs.
#[test]
fn recording_cost() {
    let mut bw = meadow("record");
    bw.step(3).click_text("PLAY").step(1);
    let started = Instant::now();
    bw.press(KeyCode::KeyD).step(60);
    let plain = started.elapsed() / 60;
    let started = Instant::now();
    bw.start_recording().release(KeyCode::KeyD).press(KeyCode::KeyW).step(60);
    let recorded = started.elapsed() / 60;
    let started = Instant::now();
    let out = bw.stop_recording("clip");
    println!(
        "per frame: {plain:?} plain, {recorded:?} recorded; encoding 60 frames: {:?}; {} is {} KB",
        started.elapsed(),
        out.display(),
        std::fs::metadata(&out).unwrap().len() / 1024
    );
}

/// PROTOTYPE debug: what the pointer hovers over Robin.
#[test]
fn debug_robin_hover() {
    use bevy::picking::hover::HoverMap;
    let mut bw = meadow("debug");
    bw.step(3).click_text("PLAY").step(2);
    let world = bw.world_mut();
    let robin = world.query::<(Entity, &Name, &GlobalTransform)>().iter(world).find(|(_, n, _)| n.as_str() == "Robin").map(|(e, _, t)| (e, t.translation())).unwrap();
    let mut cams = world.query::<(&Camera, &GlobalTransform, &bevy::camera::RenderTarget)>();
    for (c, g, t) in cams.iter(world) { println!("camera order {} target {t:?} robin at viewport {:?}", c.order, c.world_to_viewport(g, robin.1)); }
    println!("robin {robin:?}");
    bw.click_named("Robin");
    let hover = bw.world().resource::<HoverMap>();
    println!("hover map: {hover:?}");
}

/// PROTOTYPE debug: which pipelines wait, frame by frame.
#[test]
fn debug_waiting_pipelines() {
    use bevy::render::{render_resource::PipelineCache, RenderApp};
    let mut bw = meadow("debug-pipelines");
    let started = std::time::Instant::now();
    for i in 0..40 {
        if i == 3 { bw.click_text("PLAY"); }
        bw.step(1);
        let cache = bw.app().sub_app(RenderApp).world().resource::<PipelineCache>();
        let waiting: Vec<String> = cache.waiting_pipelines().map(|id| {
            let p = cache.pipelines().nth(id).unwrap();
            let label = match &p.descriptor { bevy::render::render_resource::PipelineDescriptor::RenderPipelineDescriptor(d) => d.label.clone(), bevy::render::render_resource::PipelineDescriptor::ComputePipelineDescriptor(d) => d.label.clone() };
            format!("{id}:{label:?}:{}", match p.state { bevy::render::render_resource::CachedPipelineState::Queued => "queued", bevy::render::render_resource::CachedPipelineState::Creating(_) => "creating", bevy::render::render_resource::CachedPipelineState::Ok(_) => "ok", bevy::render::render_resource::CachedPipelineState::Err(_) => "err" })
        }).collect();
        println!("frame {:>3} at {:>7.1?}: {waiting:?}", bw.frame(), started.elapsed());
    }
}
