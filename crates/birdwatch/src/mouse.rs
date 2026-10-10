//! The mouse's buttons, sent as Bevy's own `MouseButtonInput` messages, so
//! `ButtonInput<MouseButton>` sees them as it would from a mouse.

use bevy::{
    input::{mouse::MouseButtonInput, ButtonState},
    prelude::*,
};

use crate::{DriveError, Driver};

/// The mouse of a driven run, borrowed from its driver for a call or a chain of calls:
/// `bw.mouse().press(MouseButton::Left)?.step(1)?`. Each method returns the driver, since
/// the handle holds it only as long as the call. A button change reaches the game on the
/// next step, wherever the pointer is: with the `picking` feature, picking sees it there
/// too once a pointer action has placed the pointer.
#[derive(Debug)]
pub struct Mouse<'a> {
    driver: &'a mut Driver,
}

impl Driver {
    /// The mouse, to press and hold its buttons where the pointer is.
    pub fn mouse(&mut self) -> Mouse<'_> {
        Mouse { driver: self }
    }

    /// Sends one mouse button change to Bevy's mouse input, and with the `picking` feature
    /// to picking at the pointer, so both agree as they do under a real mouse.
    pub(crate) fn send_mouse_button(&mut self, button: MouseButton, state: ButtonState) -> Result<(), DriveError> {
        // Picking first: it is the side that can fail, and then neither side has the change.
        #[cfg(feature = "picking")]
        self.pick_button(button, state)?;
        let window = self.input_window();
        self.app.world_mut().write_message(MouseButtonInput { button, state, window });
        Ok(())
    }
}

impl<'a> Mouse<'a> {
    /// Presses `button`, which stays down until [`Mouse::release`]. With the `picking`
    /// feature and the pointer placed by a pointer action, it fails when picking cannot
    /// address the offscreen image, on an app not built with [`crate::headless`], and
    /// then the game sees no change. Otherwise it never fails.
    pub fn press(self, button: MouseButton) -> Result<&'a mut Driver, DriveError> {
        self.driver.call(|| format!("mouse().press({button:?})"), |driver| driver.send_mouse_button(button, ButtonState::Pressed))?;
        Ok(self.driver)
    }

    /// Releases `button`. Fails as [`Mouse::press`] does.
    pub fn release(self, button: MouseButton) -> Result<&'a mut Driver, DriveError> {
        self.driver.call(|| format!("mouse().release({button:?})"), |driver| driver.send_mouse_button(button, ButtonState::Released))?;
        Ok(self.driver)
    }

    /// Holds `button` down for exactly `steps` steps and takes them. The release reaches
    /// the game on the step after, as a held key's does. Fails as [`Mouse::press`] does,
    /// or when a step fails as [`Driver::step`] can.
    pub fn hold(self, button: MouseButton, steps: u32) -> Result<&'a mut Driver, DriveError> {
        self.driver.call(|| format!("mouse().hold({button:?}, {steps})"), |driver| {
            driver.send_mouse_button(button, ButtonState::Pressed)?;
            driver.step_frames(steps)?;
            driver.send_mouse_button(button, ButtonState::Released)
        })?;
        Ok(self.driver)
    }
}
