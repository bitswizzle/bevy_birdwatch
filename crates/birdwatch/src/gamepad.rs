//! Virtual gamepads: the driver connects them and changes their buttons and axes through
//! Bevy's raw gamepad messages, so games see ordinary gamepads.

use bevy::{
    input::gamepad::{GamepadAxis, GamepadButton, GamepadConnection, GamepadConnectionEvent, RawGamepadAxisChangedEvent, RawGamepadButtonChangedEvent, RawGamepadEvent},
    prelude::*,
};

use crate::{DriveError, Driver};

/// A gamepad the driver connected with [`Driver::connect_gamepad`]. Use it through
/// [`Driver::gamepad`]. Games see it as the entity carrying Bevy's `Gamepad`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct VirtualGamepad(Entity);

impl VirtualGamepad {
    /// The entity Bevy keeps the gamepad's state on.
    pub fn entity(self) -> Entity {
        self.0
    }
}

/// One virtual gamepad's input, borrowed from its driver for a call or a chain of calls:
/// `bw.gamepad(pad).press(GamepadButton::South)?.step(1)?`. Each method returns the
/// driver, since it holds the driver only as long as the call.
///
/// A change reaches the game on the next step. Bevy drops changes for a gamepad it no
/// longer has connected, and its axis settings shape every axis value, so values beyond
/// -1 and 1 reach the game as Bevy's settings make them.
#[derive(Debug)]
pub struct GamepadInput<'a> {
    driver: &'a mut Driver,
    gamepad: VirtualGamepad,
}

impl Driver {
    /// Connects a new virtual gamepad and takes one step, after which the game sees it as
    /// connected, with every button released and every axis at rest. Fails when that step
    /// fails as [`Driver::step`] can.
    pub fn connect_gamepad(&mut self) -> Result<VirtualGamepad, DriveError> {
        self.call(|| "connect_gamepad()".into(), |driver| {
            let world = driver.app.world_mut();
            let gamepad = world.spawn_empty().id();
            let connection = GamepadConnection::Connected { name: "birdwatch virtual gamepad".into(), vendor_id: None, product_id: None };
            write_gamepad(world, GamepadConnectionEvent::new(gamepad, connection));
            // Bevy inserts `Gamepad` while it handles the connection, and drops input for
            // a gamepad without it, so the connection takes a step of its own.
            driver.step_frames(1)?;
            Ok(VirtualGamepad(gamepad))
        })
    }

    /// The input of `gamepad`, to press its buttons, move its axes, or disconnect it.
    pub fn gamepad(&mut self, gamepad: VirtualGamepad) -> GamepadInput<'_> {
        GamepadInput { driver: self, gamepad }
    }
}

impl<'a> GamepadInput<'a> {
    /// Presses `button` fully. It never fails, and returns a `Result` so calls chain with
    /// `?` like the rest.
    pub fn press(self, button: GamepadButton) -> Result<&'a mut Driver, DriveError> {
        let event = RawGamepadButtonChangedEvent::new(self.gamepad.0, button, 1.0);
        self.send(format!("press({button:?})"), event)
    }

    /// Releases `button`. It never fails, as [`GamepadInput::press`].
    pub fn release(self, button: GamepadButton) -> Result<&'a mut Driver, DriveError> {
        let event = RawGamepadButtonChangedEvent::new(self.gamepad.0, button, 0.0);
        self.send(format!("release({button:?})"), event)
    }

    /// Moves `axis` to `value`, from -1 to 1, where it stays until moved again. It never
    /// fails, as [`GamepadInput::press`].
    pub fn set_axis(self, axis: GamepadAxis, value: f32) -> Result<&'a mut Driver, DriveError> {
        let event = RawGamepadAxisChangedEvent::new(self.gamepad.0, axis, value);
        self.send(format!("set_axis({axis:?}, {value})"), event)
    }

    /// Disconnects the gamepad. From the next step on, its entity has no `Gamepad`. It
    /// never fails, as [`GamepadInput::press`].
    pub fn disconnect(self) -> Result<&'a mut Driver, DriveError> {
        let event = GamepadConnectionEvent::new(self.gamepad.0, GamepadConnection::Disconnected);
        self.send("disconnect()".into(), event)
    }

    /// Sends `event` as the driver call `gamepad(<entity>).<action>`.
    fn send<E: Message + Clone + Into<RawGamepadEvent>>(self, action: String, event: E) -> Result<&'a mut Driver, DriveError> {
        let gamepad = self.gamepad.0;
        self.driver.call(|| format!("gamepad({gamepad}).{action}"), |driver| {
            write_gamepad(driver.app.world_mut(), event);
            Ok(())
        })?;
        Ok(self.driver)
    }
}

/// Writes `event` both as its own message and as a `RawGamepadEvent`, as Bevy's gilrs
/// backend does: `gamepad_connection_system` reads only `GamepadConnectionEvent`, and game
/// code may read either stream.
fn write_gamepad<E: Message + Clone + Into<RawGamepadEvent>>(world: &mut World, event: E) {
    world.write_message(event.clone().into());
    world.write_message(event);
}
