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

    /// The factor that turns a position in a shot's pixels into the logical pixels Bevy's
    /// window input carries, such as `CursorMoved` and `TouchInput`: the offscreen image's
    /// scale factor, else the window's, else 1.
    ///
    /// The image keeps the window's factor from when the driver was built, and cameras,
    /// UI layout, and picking all work at it. A game that sets `scale_factor_override`
    /// later changes its `Window` only, and taking the window's factor here then put the
    /// cursor and fingers off what the camera shows by the two factors' ratio.
    pub(crate) fn input_scale_factor(&mut self) -> f32 {
        if let Some(offscreen) = self.app.world().get_resource::<crate::headless::OffscreenTarget>() { return offscreen.scale_factor; }
        let window = self.input_window();
        self.app.world().get::<Window>(window).map_or(1.0, Window::scale_factor)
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
    /// character as its text, which a focused text field such as Bevy's `TextInput`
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

/// The keys that type a character on a US layout without modifiers, with that character,
/// which is also their logical key. NumLock counts as on, so the keypad types digits, as
/// winit reports it. Shifted characters, such as `<`, have no entry: a key sends its
/// unshifted character.
const CHARACTER_KEYS: &[(KeyCode, char)] = &[
    (KeyCode::KeyA, 'a'), (KeyCode::KeyB, 'b'), (KeyCode::KeyC, 'c'), (KeyCode::KeyD, 'd'), (KeyCode::KeyE, 'e'), (KeyCode::KeyF, 'f'),
    (KeyCode::KeyG, 'g'), (KeyCode::KeyH, 'h'), (KeyCode::KeyI, 'i'), (KeyCode::KeyJ, 'j'), (KeyCode::KeyK, 'k'), (KeyCode::KeyL, 'l'),
    (KeyCode::KeyM, 'm'), (KeyCode::KeyN, 'n'), (KeyCode::KeyO, 'o'), (KeyCode::KeyP, 'p'), (KeyCode::KeyQ, 'q'), (KeyCode::KeyR, 'r'),
    (KeyCode::KeyS, 's'), (KeyCode::KeyT, 't'), (KeyCode::KeyU, 'u'), (KeyCode::KeyV, 'v'), (KeyCode::KeyW, 'w'), (KeyCode::KeyX, 'x'),
    (KeyCode::KeyY, 'y'), (KeyCode::KeyZ, 'z'),
    // The digit row comes before the keypad, so typing a digit picks the digit row's key.
    (KeyCode::Digit0, '0'), (KeyCode::Digit1, '1'), (KeyCode::Digit2, '2'), (KeyCode::Digit3, '3'), (KeyCode::Digit4, '4'),
    (KeyCode::Digit5, '5'), (KeyCode::Digit6, '6'), (KeyCode::Digit7, '7'), (KeyCode::Digit8, '8'), (KeyCode::Digit9, '9'),
    (KeyCode::Backquote, '`'), (KeyCode::Minus, '-'), (KeyCode::Equal, '='), (KeyCode::BracketLeft, '['), (KeyCode::BracketRight, ']'),
    (KeyCode::Backslash, '\\'), (KeyCode::Semicolon, ';'), (KeyCode::Quote, '\''), (KeyCode::Comma, ','), (KeyCode::Period, '.'),
    (KeyCode::Slash, '/'),
    (KeyCode::Numpad0, '0'), (KeyCode::Numpad1, '1'), (KeyCode::Numpad2, '2'), (KeyCode::Numpad3, '3'), (KeyCode::Numpad4, '4'),
    (KeyCode::Numpad5, '5'), (KeyCode::Numpad6, '6'), (KeyCode::Numpad7, '7'), (KeyCode::Numpad8, '8'), (KeyCode::Numpad9, '9'),
    (KeyCode::NumpadDecimal, '.'), (KeyCode::NumpadDivide, '/'), (KeyCode::NumpadMultiply, '*'), (KeyCode::NumpadSubtract, '-'),
    (KeyCode::NumpadAdd, '+'), (KeyCode::NumpadEqual, '='), (KeyCode::NumpadComma, ','), (KeyCode::NumpadParenLeft, '('),
    (KeyCode::NumpadParenRight, ')'), (KeyCode::NumpadHash, '#'), (KeyCode::NumpadStar, '*'),
];

/// The keys whose logical key has a name, with the text a press types. Every key in
/// neither this table nor [`CHARACTER_KEYS`] goes out as an unidentified logical key:
/// the keys whose meaning depends on another layout (`IntlBackslash`, `IntlRo`, `IntlYen`,
/// and `Lang1` to `Lang5`, which are Hangul and Hanja keys in Korea but Kana and Eisu keys
/// on a Japanese Mac),
/// the keypad's memory keys and `NumpadClearEntry`, and `Turbo`, `Abort`, `Resume` and
/// `Suspend`, which Bevy's `Key` has no name for.
const NAMED_KEYS: &[(KeyCode, Key, Option<&str>)] = &[
    (KeyCode::Enter, Key::Enter, Some("\r")), (KeyCode::NumpadEnter, Key::Enter, Some("\r")),
    (KeyCode::Tab, Key::Tab, Some("\t")), (KeyCode::Space, Key::Space, Some(" ")),
    (KeyCode::Escape, Key::Escape, None), (KeyCode::Backspace, Key::Backspace, None), (KeyCode::NumpadBackspace, Key::Backspace, None),
    (KeyCode::Delete, Key::Delete, None), (KeyCode::Insert, Key::Insert, None), (KeyCode::NumpadClear, Key::Clear, None),
    (KeyCode::Home, Key::Home, None), (KeyCode::End, Key::End, None), (KeyCode::PageUp, Key::PageUp, None), (KeyCode::PageDown, Key::PageDown, None),
    (KeyCode::ArrowUp, Key::ArrowUp, None), (KeyCode::ArrowDown, Key::ArrowDown, None),
    (KeyCode::ArrowLeft, Key::ArrowLeft, None), (KeyCode::ArrowRight, Key::ArrowRight, None),
    // A US layout has no AltGraph, so the right Alt is Alt too.
    (KeyCode::ShiftLeft, Key::Shift, None), (KeyCode::ShiftRight, Key::Shift, None),
    (KeyCode::ControlLeft, Key::Control, None), (KeyCode::ControlRight, Key::Control, None),
    (KeyCode::AltLeft, Key::Alt, None), (KeyCode::AltRight, Key::Alt, None),
    (KeyCode::SuperLeft, Key::Super, None), (KeyCode::SuperRight, Key::Super, None),
    (KeyCode::Meta, Key::Meta, None), (KeyCode::Hyper, Key::Hyper, None), (KeyCode::Fn, Key::Fn, None), (KeyCode::FnLock, Key::FnLock, None),
    (KeyCode::CapsLock, Key::CapsLock, None), (KeyCode::NumLock, Key::NumLock, None), (KeyCode::ScrollLock, Key::ScrollLock, None),
    (KeyCode::ContextMenu, Key::ContextMenu, None), (KeyCode::Help, Key::Help, None),
    (KeyCode::PrintScreen, Key::PrintScreen, None), (KeyCode::Pause, Key::Pause, None),
    (KeyCode::Convert, Key::Convert, None), (KeyCode::NonConvert, Key::NonConvert, None),
    (KeyCode::KanaMode, Key::KanaMode, None), (KeyCode::Hiragana, Key::Hiragana, None), (KeyCode::Katakana, Key::Katakana, None),
    (KeyCode::Again, Key::Again, None), (KeyCode::Copy, Key::Copy, None), (KeyCode::Cut, Key::Cut, None), (KeyCode::Find, Key::Find, None),
    (KeyCode::Open, Key::Open, None), (KeyCode::Paste, Key::Paste, None), (KeyCode::Props, Key::Props, None),
    (KeyCode::Select, Key::Select, None), (KeyCode::Undo, Key::Undo, None),
    (KeyCode::BrowserBack, Key::BrowserBack, None), (KeyCode::BrowserFavorites, Key::BrowserFavorites, None),
    (KeyCode::BrowserForward, Key::BrowserForward, None), (KeyCode::BrowserHome, Key::BrowserHome, None),
    (KeyCode::BrowserRefresh, Key::BrowserRefresh, None), (KeyCode::BrowserSearch, Key::BrowserSearch, None),
    (KeyCode::BrowserStop, Key::BrowserStop, None),
    // The UI Events code spec names these keys after what they launch, as `Key` does.
    (KeyCode::LaunchApp1, Key::LaunchApplication1, None), (KeyCode::LaunchApp2, Key::LaunchApplication2, None),
    (KeyCode::LaunchMail, Key::LaunchMail, None), (KeyCode::MediaSelect, Key::LaunchMediaPlayer, None),
    (KeyCode::MediaPlayPause, Key::MediaPlayPause, None), (KeyCode::MediaStop, Key::MediaStop, None),
    (KeyCode::MediaTrackNext, Key::MediaTrackNext, None), (KeyCode::MediaTrackPrevious, Key::MediaTrackPrevious, None),
    (KeyCode::AudioVolumeDown, Key::AudioVolumeDown, None), (KeyCode::AudioVolumeMute, Key::AudioVolumeMute, None),
    (KeyCode::AudioVolumeUp, Key::AudioVolumeUp, None),
    (KeyCode::Eject, Key::Eject, None), (KeyCode::Power, Key::Power, None), (KeyCode::Sleep, Key::Standby, None), (KeyCode::WakeUp, Key::WakeUp, None),
    (KeyCode::F1, Key::F1, None), (KeyCode::F2, Key::F2, None), (KeyCode::F3, Key::F3, None), (KeyCode::F4, Key::F4, None),
    (KeyCode::F5, Key::F5, None), (KeyCode::F6, Key::F6, None), (KeyCode::F7, Key::F7, None), (KeyCode::F8, Key::F8, None),
    (KeyCode::F9, Key::F9, None), (KeyCode::F10, Key::F10, None), (KeyCode::F11, Key::F11, None), (KeyCode::F12, Key::F12, None),
    (KeyCode::F13, Key::F13, None), (KeyCode::F14, Key::F14, None), (KeyCode::F15, Key::F15, None), (KeyCode::F16, Key::F16, None),
    (KeyCode::F17, Key::F17, None), (KeyCode::F18, Key::F18, None), (KeyCode::F19, Key::F19, None), (KeyCode::F20, Key::F20, None),
    (KeyCode::F21, Key::F21, None), (KeyCode::F22, Key::F22, None), (KeyCode::F23, Key::F23, None), (KeyCode::F24, Key::F24, None),
    (KeyCode::F25, Key::F25, None), (KeyCode::F26, Key::F26, None), (KeyCode::F27, Key::F27, None), (KeyCode::F28, Key::F28, None),
    (KeyCode::F29, Key::F29, None), (KeyCode::F30, Key::F30, None), (KeyCode::F31, Key::F31, None), (KeyCode::F32, Key::F32, None),
    (KeyCode::F33, Key::F33, None), (KeyCode::F34, Key::F34, None), (KeyCode::F35, Key::F35, None),
];

/// `code` as a keyboard sends it on a US layout without modifiers.
fn stroke_of(code: KeyCode) -> KeyStroke {
    if let Some((_, c)) = CHARACTER_KEYS.iter().find(|(key, _)| *key == code) {
        return KeyStroke { code, logical: Key::Character(key_text(c.to_string())), text: Some(c.to_string()) };
    }
    let named = NAMED_KEYS.iter().find(|(key, ..)| *key == code);
    let (logical, text) = named.map_or((Key::Unidentified(NativeKey::Unidentified), None), |(_, logical, text)| (logical.clone(), *text));
    KeyStroke { code, logical, text: text.map(str::to_string) }
}

/// The key stroke that types `c`. Letters, digits, a space, a newline, and a tab use their
/// key, a letter keeping its case in the logical key and text, and anything else goes out
/// as an unidentified key that carries the character.
fn stroke_typing(c: char) -> KeyStroke {
    let named = match c {
        '\n' | '\r' => Some(KeyCode::Enter),
        '\t' => Some(KeyCode::Tab),
        ' ' => Some(KeyCode::Space),
        _ => None,
    };
    if let Some(code) = named { return stroke_of(code); }
    // Only letters and digits take their key. Punctuation keeps the unidentified key it
    // always had, since a shifted character such as `<` has no key of its own here, and a
    // game that reads `ButtonInput<KeyCode>` would see some punctuation typed and not the rest.
    let typing_key = |(key, typed): &(KeyCode, char)| (typed.is_ascii_alphanumeric() && *typed == c.to_ascii_lowercase()).then_some(*key);
    let code = CHARACTER_KEYS.iter().find_map(typing_key).unwrap_or(KeyCode::Unidentified(NativeKeyCode::Unidentified));
    KeyStroke { code, logical: Key::Character(key_text(c.to_string())), text: Some(c.to_string()) }
}
