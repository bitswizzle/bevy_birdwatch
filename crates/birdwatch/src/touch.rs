//! Touch input: fingers on a touch screen, sent as Bevy's own `TouchInput` messages, so
//! `Touches` sees them as it would from a phone's screen, and with the `picking` feature
//! as picking's touch pointers, so press, click, drag, and drop observers fire.

use bevy::{
    input::touch::{TouchInput, TouchPhase},
    prelude::*,
};

use crate::{DriveError, Driver, Point};

/// One finger on the touch screen of a driven run, borrowed from its driver for a call or
/// a chain of calls: `bw.touch(0).down(Select::id("stick"))?.step(1)?`. Each method returns
/// the driver, since the handle holds it only as long as the call. Several fingers can be
/// down at once, each under its own id, and a change reaches the game on the next step.
///
/// Bevy's `Touches` holds each finger at its position in the window's logical pixels,
/// which are a [`Point`]'s pixels divided by the offscreen image's scale factor, the
/// window's when the driver was built. With the `picking` feature, each finger is also
/// picking's touch pointer of the same id, from the step it goes down until the step it
/// lifts, unless the game turned touch off in picking's `PointerInputSettings` before it
/// went down.
#[derive(Debug)]
pub struct Finger<'a> {
    driver: &'a mut Driver,
    id: u64,
}

/// The moves a swipe takes at least, so a swipe of no moves still slides from its start
/// to its end, as a drag does, rather than lifting where it went down.
const MIN_SWIPE_MOVES: u32 = 1;

impl Driver {
    /// The finger `id`, to put it down on the touch screen, move it, and lift it. A
    /// finger's id names it for as long as it is down, and a lifted finger's id is free
    /// to go down again. With the `picking` feature, a finger that had a touch pointer
    /// frees its id only after the next step, which retires the pointer.
    pub fn touch(&mut self, id: u64) -> Finger<'_> {
        Finger { driver: self, id }
    }

    /// Taps `point`, a position or the one entity a selector matches, with a finger whose
    /// id is free: puts it down there and lifts it, one step apart, taking two steps.
    /// With the `picking` feature, picking presses and clicks what is under the finger, as
    /// a click does. A UI node is tapped at its centre, and a world entity where its camera
    /// shows it.
    ///
    /// Fails when a selector matches no entity or several, or when that entity is not on
    /// screen. With the `picking` feature, also fails on an app not built with
    /// [`crate::headless`].
    pub fn tap(&mut self, point: impl Into<Point>) -> Result<&mut Self, DriveError> {
        let point = point.into();
        self.call(|| point.call_text("tap"), |driver| {
            let at = driver.resolve(&point)?;
            driver.slide(at, at, 0)
        })?;
        Ok(self)
    }

    /// Puts a finger whose id is free down at `from`, moves it to `to` in `moves` equal
    /// moves of one step each, at least one, and lifts it there, taking `moves` steps and
    /// two more. With the `picking` feature, Bevy's drag and drop events fire as they do
    /// for `Driver::drag`, which exists only with that feature.
    ///
    /// Fails as [`Driver::tap`] does, for either point.
    pub fn swipe(&mut self, from: impl Into<Point>, to: impl Into<Point>, moves: u32) -> Result<&mut Self, DriveError> {
        let (from, to) = (from.into(), to.into());
        self.call(|| format!("swipe({from}, {to}, {moves})"), |driver| {
            let (start, end) = (driver.resolve(&from)?, driver.resolve(&to)?);
            driver.slide(start, end, moves.max(MIN_SWIPE_MOVES))
        })?;
        Ok(self)
    }

    /// Puts a free finger down at `from`, moves it to `to` in `moves` steps, and lifts it,
    /// one step apart.
    fn slide(&mut self, from: Vec2, to: Vec2, moves: u32) -> Result<(), DriveError> {
        // The lowest free id, so a tap beside a held finger leaves it down, and a tap right
        // after a lift keeps its pointer.
        let id = (0..).find(|&id| !self.fingers.contains_key(&id) && !self.finger_retiring(id)).expect("fewer than u64::MAX fingers are down");
        self.send_touch(id, TouchPhase::Started, from)?;
        self.step_frames(1)?;
        for n in 1..=moves {
            self.send_touch(id, TouchPhase::Moved, from.lerp(to, n as f32 / moves as f32))?;
            self.step_frames(1)?;
        }
        self.send_touch(id, TouchPhase::Ended, to)?;
        self.step_frames(1)
    }

    /// Sends one change of finger `id` to Bevy's touch input, and with the `picking`
    /// feature to picking, and keeps where the finger is. Callers check that the finger
    /// is up for `Started` and down otherwise.
    fn send_touch(&mut self, id: u64, phase: TouchPhase, position: Vec2) -> Result<(), DriveError> {
        // Picking first: it is the side that can fail, and then neither side has the change.
        #[cfg(feature = "picking")]
        self.pick_touch(id, phase, position)?;
        match phase {
            TouchPhase::Ended | TouchPhase::Canceled => self.fingers.remove(&id),
            TouchPhase::Started | TouchPhase::Moved => self.fingers.insert(id, position),
        };
        let window = self.input_window();
        // winit reports touches in logical pixels, which `Touches` keeps.
        let scale = self.input_scale_factor();
        self.app.world_mut().write_message(TouchInput { phase, position: position / scale, window, force: None, id });
        Ok(())
    }

    /// Picking's side of a change of finger `id`: its touch pointer's press, move, or
    /// release at `position` on the offscreen image.
    ///
    /// Picking's own touch input reads only window events, which a driven run has none
    /// of, and would locate the pointer on the window, where no camera draws. So the
    /// driver spawns the touch pointer as that input does, when the finger goes down with
    /// touch turned on in picking's settings, and retires it after the step that lifts the
    /// finger. Without picking's input plugin, or with touch turned off when the finger
    /// goes down, picking sees no touches, as under a real touch screen. A finger lifted
    /// after the game turned touch off cancels its pointer's press.
    #[cfg(feature = "picking")]
    fn pick_touch(&mut self, id: u64, phase: TouchPhase, position: Vec2) -> Result<(), DriveError> {
        use bevy::picking::{
            input::PointerInputSettings,
            pointer::{PointerAction, PointerButton, PointerId, PointerLocation},
        };

        let touch_on = self.app.world().get_resource::<PointerInputSettings>().is_some_and(|settings| settings.is_touch_enabled);
        let pointer = PointerId::Touch(id);
        let held = self.touch_pointers.held.get(&id).copied();
        match phase {
            TouchPhase::Started => {
                if !touch_on { return Ok(()); }
                let location = self.offscreen_location(position)?;
                let entity = self.app.world_mut().spawn((pointer, PointerLocation::new(location))).id();
                self.touch_pointers.held.insert(id, entity);
                self.pick(pointer, position, PointerAction::Press(PointerButton::Primary))
            }
            TouchPhase::Moved => {
                if !touch_on || held.is_none() { return Ok(()); }
                let scale = self.input_scale_factor();
                let delta = self.fingers.get(&id).map_or(Vec2::ZERO, |from| (position - *from) / scale);
                self.pick(pointer, position, PointerAction::Move { delta })
            }
            TouchPhase::Ended | TouchPhase::Canceled => {
                let Some(entity) = held else { return Ok(()) };
                // The pointer's press stays in picking's state, keyed by id, until a release
                // or cancel reaches it, and a later finger on the id would drag what this one
                // pressed. So a pointer always gets one. With touch turned off it gets a
                // cancel: a release would click what the finger pressed, a touch the game
                // chose not to pick.
                let action = if phase == TouchPhase::Ended && touch_on { PointerAction::Release(PointerButton::Primary) } else { PointerAction::Cancel };
                self.pick(pointer, position, action)?;
                self.touch_pointers.held.remove(&id);
                self.touch_pointers.retiring.push((id, entity));
                Ok(())
            }
        }
    }

    /// Whether finger `id` was lifted since the last step and its touch pointer still
    /// waits to be retired, which keeps the id from going down again.
    #[cfg(feature = "picking")]
    fn finger_retiring(&self, id: u64) -> bool {
        self.touch_pointers.retiring.iter().any(|(retiring, _)| *retiring == id)
    }

    /// Without picking no pointer retires, so a lifted id is free at once.
    #[cfg(not(feature = "picking"))]
    fn finger_retiring(&self, _id: u64) -> bool {
        false
    }

    /// Despawns the touch pointers of fingers the last step lifted and frees their ids.
    /// The driver runs it after every step.
    #[cfg(feature = "picking")]
    pub(crate) fn retire_touch_pointers(&mut self) {
        for (_, entity) in std::mem::take(&mut self.touch_pointers.retiring) {
            if let Ok(pointer) = self.app.world_mut().get_entity_mut(entity) { pointer.despawn(); }
        }
    }
}

/// Leaves the retirement of touch pointers to the driver, which despawns each by its own
/// entity, by removing picking's `deactivate_touch_pointers` from `Last`. An app without
/// picking's input plugin has no such system and keeps its schedule.
///
/// That system despawns every touch pointer whose id a lift names, whatever entity holds
/// it, when it reads the lift (bevy_picking 0.20, `input.rs`). It runs only while touch is
/// turned on in picking's settings, and its message cursor waits while it does not run. A
/// lift written with touch turned off stays in Bevy's message buffer for two buffer
/// updates, and `bevy_time` updates the buffers only in a frame after a fixed update has
/// run (bevy_time 0.20, `signal_message_update_system`). So at a frame time of 1 ms picking
/// read the lift after the game turned touch on again, and took the pointer of a finger
/// that went down on the same id since. Picking's touch input spawns no pointer in a
/// driven run, since it reads only window events, so every touch pointer the system would
/// retire is one the driver spawned and retires.
#[cfg(feature = "picking")]
pub(crate) fn retire_touch_pointers_by_entity(app: &mut App) {
    use bevy::{ecs::schedule::ScheduleCleanupPolicy, picking::input::deactivate_touch_pointers};
    // Fails only when the app has no such system, which then has nothing to remove.
    let _ = app.remove_systems_in_set(Last, deactivate_touch_pointers, ScheduleCleanupPolicy::RemoveSystemsOnly);
}

/// The picking touch pointers the driver spawned for its fingers.
///
/// A lifted id stays retiring until the step has run, because two pointers under one id
/// break picking: `PointerId`'s remove hook drops the id from picking's `PointerMap`
/// whatever entity holds it (bevy_picking 0.20, `pointer.rs`), so despawning the lifted
/// finger's pointer would unmap a new one on the same id.
#[cfg(feature = "picking")]
#[derive(Debug, Default)]
pub(crate) struct TouchPointers {
    /// The pointer of each finger down that has one, by finger id.
    held: std::collections::BTreeMap<u64, Entity>,
    /// The pointers of fingers lifted since the last step, with their finger ids.
    retiring: Vec<(u64, Entity)>,
}

impl<'a> Finger<'a> {
    /// Puts the finger down on `point`, a position or the one entity a selector matches,
    /// where it stays until [`Finger::up`]. It takes no step.
    ///
    /// Fails when the finger is already down, with [`DriveError::FingerLifting`] when it
    /// was lifted since the last step and picking has yet to retire its pointer, and as
    /// [`Driver::tap`] does. A failed call sends nothing.
    pub fn down(self, point: impl Into<Point>) -> Result<&'a mut Driver, DriveError> {
        let (id, point) = (self.id, point.into());
        self.driver.call(|| point.call_text(&format!("touch({id}).down")), |driver| {
            if driver.fingers.contains_key(&id) { return Err(DriveError::FingerAlreadyDown { id }); }
            // Stepping here instead would break the promise that a finger call takes no
            // step, which scripts count frames by.
            if driver.finger_retiring(id) { return Err(DriveError::FingerLifting { id }); }
            let at = driver.resolve(&point)?;
            driver.send_touch(id, TouchPhase::Started, at)
        })?;
        Ok(self.driver)
    }

    /// Moves the finger, which is down, to `point`. It takes no step.
    ///
    /// Fails when the finger is not down, and as [`Driver::tap`] does. A failed call sends
    /// nothing.
    pub fn move_to(self, point: impl Into<Point>) -> Result<&'a mut Driver, DriveError> {
        let (id, point) = (self.id, point.into());
        self.driver.call(|| point.call_text(&format!("touch({id}).move_to")), |driver| {
            if !driver.fingers.contains_key(&id) { return Err(DriveError::FingerNotDown { id }); }
            let at = driver.resolve(&point)?;
            driver.send_touch(id, TouchPhase::Moved, at)
        })?;
        Ok(self.driver)
    }

    /// Lifts the finger where it is, freeing its id, with the `picking` feature after the
    /// next step. It takes no step.
    ///
    /// Fails when the finger is not down. With the `picking` feature, also fails on an app
    /// not built with [`crate::headless`]. A failed call sends nothing.
    pub fn up(self) -> Result<&'a mut Driver, DriveError> {
        let id = self.id;
        self.driver.call(|| format!("touch({id}).up()"), |driver| {
            let at = *driver.fingers.get(&id).ok_or(DriveError::FingerNotDown { id })?;
            driver.send_touch(id, TouchPhase::Ended, at)
        })?;
        Ok(self.driver)
    }
}
