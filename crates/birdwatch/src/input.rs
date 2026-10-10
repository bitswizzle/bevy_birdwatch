//! Keyboard input, sent as Bevy's own `KeyboardInput` messages, so
//! `ButtonInput<KeyCode>`, `ButtonInput<Key>`, input focus, and text fields see keys as
//! they would from a keyboard.

use bevy::{
    input::{
        keyboard::{Key, KeyboardInput, NativeKey, NativeKeyCode},
        ButtonState,
    },
    prelude::*,
    window::PrimaryWindow,
};

use crate::{DriveError, Driver};

/// A key as a keyboard sends it: its physical code, the logical key a US layout gives it
/// without modifiers, and the text a press types.
struct KeyStroke {
    code: KeyCode,
    logical: Key,
    text: Option<String>,
}

/// The keyboard of a driven run, borrowed from its driver for a call or a chain of calls:
/// `bw.keyboard().press(KeyCode::Escape)?.step(1)?`. Each method returns the driver, since
/// the handle holds it only as long as the call. A key change reaches the game on the
/// next step.
#[derive(Debug)]
pub struct Keyboard<'a> {
    driver: &'a mut Driver,
}

impl Driver {
    /// The keyboard, to press, hold, and type keys.
    pub fn keyboard(&mut self) -> Keyboard<'_> {
        Keyboard { driver: self }
    }

    /// The window input comes from. Input focus bubbles keys up to the window that sent
    /// them. An app without a window, such as a server, has no focus to route through, so
    /// any entity does.
    pub(crate) fn input_window(&mut self) -> Entity {
        let world = self.app.world_mut();
        world.query_filtered::<Entity, With<PrimaryWindow>>().iter(world).next().unwrap_or(Entity::PLACEHOLDER)
    }

    /// Sends one key change. A press carries the key's text, and a release none.
    fn send_key(&mut self, stroke: &KeyStroke, state: ButtonState) {
        let window = self.input_window();
        let text = stroke.text.clone().filter(|_| state == ButtonState::Pressed).map(key_text);
        self.app.world_mut().write_message(KeyboardInput { key_code: stroke.code, logical_key: stroke.logical.clone(), state, text, repeat: false, window });
    }
}

impl<'a> Keyboard<'a> {
    /// Presses `key`, which stays down until [`Keyboard::release`]. It never fails, and
    /// returns a `Result` so calls chain with `?` like the rest.
    pub fn press(self, key: KeyCode) -> Result<&'a mut Driver, DriveError> {
        self.driver.call(|| format!("keyboard().press({key:?})"), |driver| {
            driver.send_key(&stroke_of(key), ButtonState::Pressed);
            Ok(())
        })?;
        Ok(self.driver)
    }

    /// Releases `key`. It never fails, as [`Keyboard::press`].
    pub fn release(self, key: KeyCode) -> Result<&'a mut Driver, DriveError> {
        self.driver.call(|| format!("keyboard().release({key:?})"), |driver| {
            driver.send_key(&stroke_of(key), ButtonState::Released);
            Ok(())
        })?;
        Ok(self.driver)
    }

    /// Holds `key` down for exactly `steps` steps and takes them. The release reaches the
    /// game on the step after, so a key held for 30 steps moves a game that reads it 30
    /// frames' worth. Fails, with the key still down, when a step fails as [`Driver::step`]
    /// can.
    pub fn hold(self, key: KeyCode, steps: u32) -> Result<&'a mut Driver, DriveError> {
        self.driver.call(|| format!("keyboard().hold({key:?}, {steps})"), |driver| {
            let stroke = stroke_of(key);
            driver.send_key(&stroke, ButtonState::Pressed);
            driver.step_frames(steps)?;
            driver.send_key(&stroke, ButtonState::Released);
            Ok(())
        })?;
        Ok(self.driver)
    }

    /// Types `text`, one character per step, each pressed and released with the
    /// character as its text, which a focused text field such as Bevy's `EditableText`
    /// inserts. Letters and digits carry their keys, a space the space bar, a newline
    /// Enter, and a tab Tab. An uppercase letter comes without a Shift press, so a game
    /// that reads Shift from `ButtonInput<KeyCode>` does not see it. Fails when a step
    /// fails as [`Driver::step`] can.
    pub fn type_text(self, text: &str) -> Result<&'a mut Driver, DriveError> {
        self.driver.call(|| format!("keyboard().type_text({text:?})"), |driver| {
            for c in text.chars() {
                let stroke = stroke_typing(c);
                driver.send_key(&stroke, ButtonState::Pressed);
                driver.send_key(&stroke, ButtonState::Released);
                driver.step_frames(1)?;
            }
            Ok(())
        })?;
        Ok(self.driver)
    }
}

/// `text` as Bevy's key text type: `smol_str::SmolStr` with `bevy_input`'s `smol_str`
/// feature and `String` without it, so a plain `.into()` is a useless conversion in one of
/// the two builds.
fn key_text<T: From<String>>(text: String) -> T {
    T::from(text)
}

/// The letter and digit keys, with the character each types on a US layout.
const TYPING_KEYS: [(KeyCode, char); 36] = [
    (KeyCode::KeyA, 'a'), (KeyCode::KeyB, 'b'), (KeyCode::KeyC, 'c'), (KeyCode::KeyD, 'd'), (KeyCode::KeyE, 'e'), (KeyCode::KeyF, 'f'),
    (KeyCode::KeyG, 'g'), (KeyCode::KeyH, 'h'), (KeyCode::KeyI, 'i'), (KeyCode::KeyJ, 'j'), (KeyCode::KeyK, 'k'), (KeyCode::KeyL, 'l'),
    (KeyCode::KeyM, 'm'), (KeyCode::KeyN, 'n'), (KeyCode::KeyO, 'o'), (KeyCode::KeyP, 'p'), (KeyCode::KeyQ, 'q'), (KeyCode::KeyR, 'r'),
    (KeyCode::KeyS, 's'), (KeyCode::KeyT, 't'), (KeyCode::KeyU, 'u'), (KeyCode::KeyV, 'v'), (KeyCode::KeyW, 'w'), (KeyCode::KeyX, 'x'),
    (KeyCode::KeyY, 'y'), (KeyCode::KeyZ, 'z'), (KeyCode::Digit0, '0'), (KeyCode::Digit1, '1'), (KeyCode::Digit2, '2'), (KeyCode::Digit3, '3'),
    (KeyCode::Digit4, '4'), (KeyCode::Digit5, '5'), (KeyCode::Digit6, '6'), (KeyCode::Digit7, '7'), (KeyCode::Digit8, '8'), (KeyCode::Digit9, '9'),
];

/// `code` as a keyboard sends it on a US layout without modifiers.
fn stroke_of(code: KeyCode) -> KeyStroke {
    let (logical, text) = match code {
        KeyCode::Enter | KeyCode::NumpadEnter => (Key::Enter, Some("\r")),
        KeyCode::Tab => (Key::Tab, Some("\t")),
        KeyCode::Space => (Key::Space, Some(" ")),
        KeyCode::Escape => (Key::Escape, None),
        KeyCode::Backspace => (Key::Backspace, None),
        KeyCode::Delete => (Key::Delete, None),
        KeyCode::ArrowUp => (Key::ArrowUp, None),
        KeyCode::ArrowDown => (Key::ArrowDown, None),
        KeyCode::ArrowLeft => (Key::ArrowLeft, None),
        KeyCode::ArrowRight => (Key::ArrowRight, None),
        KeyCode::Home => (Key::Home, None),
        KeyCode::End => (Key::End, None),
        KeyCode::ShiftLeft | KeyCode::ShiftRight => (Key::Shift, None),
        KeyCode::ControlLeft | KeyCode::ControlRight => (Key::Control, None),
        KeyCode::AltLeft | KeyCode::AltRight => (Key::Alt, None),
        KeyCode::SuperLeft | KeyCode::SuperRight => (Key::Super, None),
        _ => match TYPING_KEYS.iter().find(|(key, _)| *key == code) {
            Some((_, c)) => return KeyStroke { code, logical: Key::Character(key_text(c.to_string())), text: Some(c.to_string()) },
            None => (Key::Unidentified(NativeKey::Unidentified), None),
        },
    };
    KeyStroke { code, logical, text: text.map(str::to_string) }
}

/// The key stroke that types `c`. Characters with their own key use it, keeping the
/// character's case in the text, and anything else goes out as an unidentified key that
/// carries the character.
fn stroke_typing(c: char) -> KeyStroke {
    let named = match c {
        '\n' | '\r' => Some(KeyCode::Enter),
        '\t' => Some(KeyCode::Tab),
        ' ' => Some(KeyCode::Space),
        _ => None,
    };
    if let Some(code) = named { return stroke_of(code); }
    let code = TYPING_KEYS.iter().find(|(_, typed)| *typed == c.to_ascii_lowercase()).map_or(KeyCode::Unidentified(NativeKeyCode::Unidentified), |(key, _)| *key);
    KeyStroke { code, logical: Key::Character(key_text(c.to_string())), text: Some(c.to_string()) }
}
