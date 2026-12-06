//! The warning Bevy logs when point or spot lights have no shadow LOD origin to take from a
//! window camera. It is a test binary of its own because only one app per process can set
//! the global logger that catches the warning, and Bevy logs it once per process.

use std::sync::atomic::{AtomicBool, Ordering};

use bevy::{
    log::{
        tracing::{field::Field, field::Visit, Event, Level, Subscriber},
        tracing_subscriber::{layer::Context, Layer},
        BoxedLayer, LogPlugin,
    },
    prelude::*,
};
use bevy_birdwatch::{headless, DriveError, Driver};

/// Set once bevy_light warns that no entity has `ShadowLodOrigin`.
static WARNED: AtomicBool = AtomicBool::new(false);

/// Catches bevy_light's warning about a missing `ShadowLodOrigin`.
struct CatchShadowLodWarning;

impl<S: Subscriber> Layer<S> for CatchShadowLodWarning {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        if *event.metadata().level() != Level::WARN { return; }
        let mut message = Message(String::new());
        event.record(&mut message);
        if message.0.contains("ShadowLodOrigin") { WARNED.store(true, Ordering::SeqCst); }
    }
}

/// The message field of an event.
struct Message(String);

impl Visit for Message {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" { self.0 = format!("{value:?}"); }
    }
}

/// Pins #77: a driven run of a scene with a point light and one camera on the primary
/// window logs no `ShadowLodOrigin` warning, as the game in a window logs none. Without
/// birdwatch marking the retargeted camera, Bevy found no window camera and warned.
#[test]
fn a_driven_run_with_a_point_light_logs_no_shadow_lod_warning() -> Result<(), DriveError> {
    let plugins = DefaultPlugins.build().set(LogPlugin { custom_layer: |_| Some(Box::new(CatchShadowLodWarning) as BoxedLayer), ..default() });
    let mut app = sunlit::app(headless(plugins, default()), false);
    app.add_systems(Startup, |mut commands: Commands| {
        commands.spawn((PointLight { shadow_maps_enabled: true, ..default() }, Transform::from_xyz(-2.0, 3.0, 1.0)));
    });
    let mut bw = Driver::new(app)?;
    bw.step(2)?;
    assert!(!WARNED.load(Ordering::SeqCst), "bevy_light warned that no entity has `ShadowLodOrigin`");
    Ok(())
}
