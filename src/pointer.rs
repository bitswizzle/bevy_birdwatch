//! Pointer input: clicks, drags, and scrolls through Bevy's pointer input and picking.
//!
//! The driver writes `PointerInput` messages for the mouse pointer, aimed at the
//! offscreen image. Picking then runs as it would under a real mouse, so hover, press,
//! release, click, drag, and drop observers all fire.

use bevy::{
    input::{
        mouse::{MouseScrollUnit, MouseWheel},
        touch::TouchPhase,
        ButtonState,
    },
    picking::pointer::{Location, PointerAction, PointerButton, PointerId, PointerInput},
    prelude::*,
};

use crate::{headless::OffscreenTarget, select, DriveError, Driver, Select};

/// Where a pointer action points: at an entity a selector finds, or at a position in
/// logical pixels from the top left.
#[derive(Clone, Debug)]
pub enum Point {
    /// Where the one entity this selector matches shows.
    Selected(Select),
    /// This position.
    At(Vec2),
}

impl From<Select> for Point {
    fn from(selector: Select) -> Self {
        Self::Selected(selector)
    }
}

impl From<Entity> for Point {
    fn from(entity: Entity) -> Self {
        Self::Selected(entity.into())
    }
}

impl From<Vec2> for Point {
    fn from(position: Vec2) -> Self {
        Self::At(position)
    }
}

impl std::fmt::Display for Point {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Selected(selector) => write!(f, "{selector}"),
            Self::At(at) => write!(f, "({}, {})", at.x, at.y),
        }
    }
}

/// Steps between a drag's press and its release, each moving the pointer a share of the
/// way, so drag thresholds and hover changes along the way fire.
const DRAG_MOVES: u32 = 4;

impl Driver {
    /// Clicks the one entity `selector` matches: moves the pointer there, presses, and
    /// releases the primary button, one step apart, taking three steps. A UI node is
    /// clicked at its centre, and a world entity where its camera shows it. The press and
    /// release also reach Bevy's mouse input as the left button, as a real mouse's do.
    ///
    /// Fails when the selector matches no entity or several, when that entity is not on
    /// screen, or when the app was not built with [`crate::headless`].
    pub fn click(&mut self, selector: impl Into<Select>) -> Result<&mut Self, DriveError> {
        let point = Point::Selected(selector.into());
        self.call(|| format!("click({point})"), |driver| {
            let at = driver.resolve(&point)?;
            driver.press_and_release(at, at, 0)
        })?;
        Ok(self)
    }

    /// Clicks at `position`, in logical pixels from the top left, as [`Driver::click`]
    /// does, left button included, taking three steps. Fails when the app was not built with
    /// [`crate::headless`].
    pub fn click_at(&mut self, position: Vec2) -> Result<&mut Self, DriveError> {
        let point = Point::At(position);
        self.call(|| format!("click_at{point}"), |driver| {
            let at = driver.resolve(&point)?;
            driver.press_and_release(at, at, 0)
        })?;
        Ok(self)
    }

    /// Presses the primary button at `from`, moves to `to` over four steps, and releases
    /// there, taking seven steps in all, so Bevy's drag and drop events fire: drag start,
    /// drag, and a drop on whatever is under the pointer at the release. Bevy's mouse input
    /// sees the left button held from the press to the release.
    ///
    /// Fails as [`Driver::click`] does, for either point.
    pub fn drag(&mut self, from: impl Into<Point>, to: impl Into<Point>) -> Result<&mut Self, DriveError> {
        let (from, to) = (from.into(), to.into());
        self.call(|| format!("drag({from}, {to})"), |driver| {
            let (start, end) = (driver.resolve(&from)?, driver.resolve(&to)?);
            driver.press_and_release(start, end, DRAG_MOVES)
        })?;
        Ok(self)
    }

    /// Moves the pointer over the one entity `selector` matches and turns the mouse
    /// wheel by `delta` pixels, taking two steps. The wheel input reaches both picking,
    /// as `Pointer<Scroll>`, and Bevy's mouse input, as a `MouseWheel` message. Bevy's
    /// UI does not scroll on wheel input by itself, so the game's handling decides what
    /// moves.
    ///
    /// Fails as [`Driver::click`] does.
    pub fn scroll(&mut self, selector: impl Into<Select>, delta: Vec2) -> Result<&mut Self, DriveError> {
        let point = Point::Selected(selector.into());
        self.call(|| format!("scroll({point}, ({}, {}))", delta.x, delta.y), |driver| {
            let at = driver.resolve(&point)?;
            driver.pointer(at, PointerAction::Move { delta: Vec2::ZERO })?;
            driver.step_frames(1)?;
            driver.pointer(at, PointerAction::Scroll { unit: MouseScrollUnit::Pixel, x: delta.x, y: delta.y, phase: TouchPhase::Moved })?;
            // Bevy's pointer input turns only window events into pointer input, so this
            // wheel message reaches games that read the mouse wheel without scrolling
            // twice through picking.
            let window = driver.input_window();
            driver.app.world_mut().write_message(MouseWheel { unit: MouseScrollUnit::Pixel, x: delta.x, y: delta.y, window, phase: TouchPhase::Moved });
            driver.step_frames(1)
        })?;
        Ok(self)
    }

    /// The position `point` names, noted in the report with the entity it resolved to.
    fn resolve(&mut self, point: &Point) -> Result<Vec2, DriveError> {
        let selector = match point {
            Point::At(at) => {
                self.report().resolved(format!("({:.0}, {:.0})", at.x, at.y));
                return Ok(*at);
            }
            Point::Selected(selector) => selector,
        };
        let world = self.app.world_mut();
        let entity = select::find(world, selector)?;
        let at = select::screen_position(world, entity).ok_or_else(|| DriveError::OffScreen { selector: selector.to_string() })?;
        self.report().resolved(format!("{entity} at ({:.0}, {:.0})", at.x, at.y));
        Ok(at)
    }

    /// Moves to `from`, presses, moves to `to` in `moves` steps, and releases, one step
    /// apart.
    fn press_and_release(&mut self, from: Vec2, to: Vec2, moves: u32) -> Result<(), DriveError> {
        self.pointer(from, PointerAction::Move { delta: Vec2::ZERO })?;
        self.step_frames(1)?;
        self.pointer(from, PointerAction::Press(PointerButton::Primary))?;
        self.step_frames(1)?;
        let mut at = from;
        for n in 1..=moves {
            let next = from.lerp(to, n as f32 / moves as f32);
            self.pointer(next, PointerAction::Move { delta: next - at })?;
            self.step_frames(1)?;
            at = next;
        }
        self.pointer(to, PointerAction::Release(PointerButton::Primary))?;
        self.step_frames(1)
    }

    /// Sends one pointer message for the mouse, at `position` on the offscreen image, and
    /// keeps the position as where the pointer is. A press or release of the primary
    /// button also reaches Bevy's mouse input, as it does under a real mouse.
    fn pointer(&mut self, position: Vec2, action: PointerAction) -> Result<(), DriveError> {
        self.pointer_at = Some(position);
        match action {
            PointerAction::Press(PointerButton::Primary) => self.send_mouse_button(MouseButton::Left, ButtonState::Pressed),
            PointerAction::Release(PointerButton::Primary) => self.send_mouse_button(MouseButton::Left, ButtonState::Released),
            action => self.pick(position, action),
        }
    }

    /// Picking's side of a mouse button change: a press or release at the pointer, if a
    /// pointer action has placed it. Bevy's picking knows the primary, secondary, and
    /// middle buttons, so other buttons reach only Bevy's mouse input.
    pub(crate) fn pick_button(&mut self, button: MouseButton, state: ButtonState) -> Result<(), DriveError> {
        let picked = match button {
            MouseButton::Left => PointerButton::Primary,
            MouseButton::Right => PointerButton::Secondary,
            MouseButton::Middle => PointerButton::Middle,
            _ => return Ok(()),
        };
        let Some(at) = self.pointer_at else { return Ok(()) };
        self.pick(at, if state == ButtonState::Pressed { PointerAction::Press(picked) } else { PointerAction::Release(picked) })
    }

    /// Sends one message to picking for the mouse pointer, at `position` on the offscreen
    /// image.
    fn pick(&mut self, position: Vec2, action: PointerAction) -> Result<(), DriveError> {
        let window = self.input_window();
        let world = self.app.world_mut();
        let target = world.get_resource::<OffscreenTarget>().ok_or(DriveError::NotHeadless)?.render_target();
        let target = target.normalize(Some(window)).ok_or(DriveError::NotHeadless)?;
        world.write_message(PointerInput { pointer_id: PointerId::Mouse, location: Location { target, position }, action });
        Ok(())
    }
}
