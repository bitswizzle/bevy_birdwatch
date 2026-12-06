//! Pointer input: clicks, drags, scrolls, and pointing through Bevy's pointer input and
//! picking.
//!
//! The driver writes `PointerInput` messages for the mouse pointer, aimed at the
//! offscreen image. Picking then runs as it would under a real mouse, so hover, press,
//! release, click, drag, and drop observers all fire. Every move also sets the window's
//! cursor position and sends `CursorMoved`, and every press and release of the primary
//! button also reaches Bevy's mouse input as the left button, so games that read the
//! cursor or the mouse buttons see the pointer too.

use bevy::{
    input::{
        mouse::{MouseScrollUnit, MouseWheel},
        touch::TouchPhase,
        ButtonState,
    },
    picking::pointer::{Location, PointerAction, PointerButton, PointerId, PointerInput},
    prelude::*,
    window::CursorMoved,
};

use crate::{headless::OffscreenTarget, select, DriveError, Driver, Select};

/// Where a pointer action points: at an entity a selector finds, or at a position in
/// pixels of a shot from its top left. A shot has the window's physical size, so these are
/// the window's physical pixels, which are its logical ones times its scale factor. A
/// position read off a shot is the one to point at, whatever the scale factor.
#[derive(Clone, Debug)]
#[non_exhaustive]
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

impl Point {
    /// The call `name` on this point as the report writes it: `click(200, 150)` for a
    /// position, `point_at(name:"Robin")` for a selector.
    fn call_text(&self, name: &str) -> String {
        match self {
            Self::At(_) => format!("{name}{self}"),
            Self::Selected(_) => format!("{name}({self})"),
        }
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
    /// Clicks `point`, a position or the one entity a selector matches: moves the pointer
    /// there, presses, and releases the primary button, one step apart, taking three steps.
    /// A UI node is clicked at its centre, and a world entity where its camera shows it.
    /// The press and release also reach Bevy's mouse input as the left button, as a real
    /// mouse's do, and the window's cursor stays on the clicked point afterwards.
    ///
    /// Fails when a selector matches no entity or several, when that entity is not on
    /// screen, or when the app was not built with [`crate::headless`].
    pub fn click(&mut self, point: impl Into<Point>) -> Result<&mut Self, DriveError> {
        let point = point.into();
        self.call(|| point.call_text("click"), |driver| {
            let at = driver.resolve(&point)?;
            driver.press_and_release(at, at, 0)
        })?;
        Ok(self)
    }

    /// Presses the primary button at `from`, moves to `to` over four steps, and releases
    /// there, taking seven steps in all, so Bevy's drag and drop events fire: drag start,
    /// drag, and a drop on whatever is under the pointer at the release. Bevy's mouse input
    /// sees the left button held from the press to the release, and the window's cursor
    /// follows the pointer.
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

    /// Moves the pointer to `point`, a position or a selector's entity, and turns the mouse
    /// wheel by `delta` pixels, positive up and right as Bevy's `MouseWheel` counts them,
    /// taking two steps, and leaves the window's cursor there.
    /// The wheel input reaches both picking, as `PointerScroll`, and Bevy's mouse input,
    /// as a `MouseWheel` message. Bevy's UI does not scroll on wheel input by itself, so
    /// the game's handling decides what moves.
    ///
    /// Fails as [`Driver::click`] does.
    pub fn scroll(&mut self, point: impl Into<Point>, delta: Vec2) -> Result<&mut Self, DriveError> {
        let point = point.into();
        self.call(|| format!("scroll({point}, ({}, {}))", delta.x, delta.y), |driver| {
            let at = driver.resolve(&point)?;
            driver.move_pointer(at)?;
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

    /// Moves the pointer to `point`, a selector's entity or a position, without pressing,
    /// and takes one step. Picking's hover follows, and the window's cursor position
    /// reports the point, so a game aiming at the cursor aims there.
    ///
    /// Fails as [`Driver::click`] does.
    pub fn point_at(&mut self, point: impl Into<Point>) -> Result<&mut Self, DriveError> {
        let point = point.into();
        self.call(|| point.call_text("point_at"), |driver| {
            let at = driver.resolve(&point)?;
            driver.move_pointer(at)?;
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
        self.move_pointer(from)?;
        self.step_frames(1)?;
        self.pointer(from, PointerAction::Press(PointerButton::Primary))?;
        self.step_frames(1)?;
        for n in 1..=moves {
            self.move_pointer(from.lerp(to, n as f32 / moves as f32))?;
            self.step_frames(1)?;
        }
        self.pointer(to, PointerAction::Release(PointerButton::Primary))?;
        self.step_frames(1)
    }

    /// Moves the pointer to `position`, telling picking how far it moved.
    fn move_pointer(&mut self, position: Vec2) -> Result<(), DriveError> {
        let delta = self.pointer_at.map_or(Vec2::ZERO, |from| position - from);
        self.pointer(position, PointerAction::Move { delta })
    }

    /// Sends one pointer message for the mouse, at `position` on the offscreen image, and
    /// keeps the position as where the pointer is. When the position changes, the window's
    /// cursor moves there too. A press or release of the primary button also reaches
    /// Bevy's mouse input, as it does under a real mouse. Fails, changing nothing, on an
    /// app not built with [`crate::headless`].
    fn pointer(&mut self, position: Vec2, action: PointerAction) -> Result<(), DriveError> {
        // Checked before any side effect, so a failure leaves the cursor and the buttons
        // as they were.
        self.app.world().get_resource::<OffscreenTarget>().ok_or(DriveError::NotHeadless)?;
        let previous = self.pointer_at.replace(position);
        // A press or release at the pointer's place is no move, and a real mouse sends no
        // cursor movement for it.
        if previous != Some(position) { self.move_cursor(position, previous); }
        match action {
            PointerAction::Press(PointerButton::Primary) => self.send_mouse_button(MouseButton::Left, ButtonState::Pressed),
            PointerAction::Release(PointerButton::Primary) => self.send_mouse_button(MouseButton::Left, ButtonState::Released),
            action => self.pick(position, action),
        }
    }

    /// Moves the primary window's cursor to `position`, from `previous`, and sends Bevy's
    /// `CursorMoved`, so games that aim at the cursor see the driver's pointer. Without
    /// winit nothing else sets the cursor, so it stays where the last move left it, as a
    /// real mouse's does. Bevy's pointer input turns only window events into picking
    /// input, so this message does not move picking's pointer a second time.
    ///
    /// Pointer positions are pixels of the offscreen image, which has the window's
    /// physical size, so they are the window's physical pixels. `CursorMoved` takes the
    /// cursor in logical pixels, the physical ones divided by the window's scale factor.
    fn move_cursor(&mut self, position: Vec2, previous: Option<Vec2>) {
        let window = self.input_window();
        let world = self.app.world_mut();
        let Some(mut cursor) = world.get_mut::<Window>(window) else { return };
        cursor.set_physical_cursor_position(Some(position.as_dvec2()));
        let scale = cursor.scale_factor();
        world.write_message(CursorMoved { window, position: position / scale, delta: previous.map(|from| (position - from) / scale) });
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
    /// image in its physical pixels.
    fn pick(&mut self, position: Vec2, action: PointerAction) -> Result<(), DriveError> {
        let window = self.input_window();
        let world = self.app.world_mut();
        let offscreen = world.get_resource::<OffscreenTarget>().ok_or(DriveError::NotHeadless)?;
        // Picking takes a location in the target's logical pixels: Bevy's UI and sprite
        // backends multiply it by the target's scale factor or cast rays from it through
        // the logical viewport (bevy_ui 0.20, `ui_picking`; bevy_camera 0.20,
        // `Camera::viewport_to_world`).
        let position = position / offscreen.scale_factor;
        let target = offscreen.render_target().normalize(Some(window)).ok_or(DriveError::NotHeadless)?;
        world.write_message(PointerInput { pointer_id: PointerId::Mouse, location: Location { target, position }, action });
        Ok(())
    }
}
