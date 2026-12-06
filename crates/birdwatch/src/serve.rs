//! Serving: a driven game that the `birdwatch` command line steps one request at a time,
//! so an agent explores it through single shell commands instead of compiled tests.

use std::{
    num::NonZeroU32,
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
};

use bevy::{
    prelude::*,
    reflect::{
        enums::{DynamicEnum, DynamicVariant},
        FromReflect,
    },
};
use birdwatch_protocol::{By, ProbeChange, Request, Response, Selector, Session, Target, WindowSize, PROTOCOL, SESSION_DIR_VAR, SESSION_FILE, WINDOW_VAR};

use crate::{Crop, DriveError, Driver, Point, Select, ShotOptions};

/// Whether `birdwatch start` started this process to serve, which a game's `main` asks to
/// choose between [`serve`] and its usual run. `start` names the session folder in
/// `BIRDWATCH_SESSION_DIR`, which a process started any other way lacks, so a game needs
/// no flag of its own. Processes a served game starts inherit the variable, so a game
/// that starts others, such as a server of its own, removes it from their environment.
pub fn serving() -> bool {
    std::env::var_os(SESSION_DIR_VAR).is_some()
}

/// Serves `app` to the `birdwatch` command line until a client stops it, then exits the
/// process with code 0. A game calls it in place of `App::run` when [`serving`], with its
/// app built on [`crate::headless`] as for any [`Driver`]:
///
/// ```ignore
/// if bevy_birdwatch::serving() {
///     bevy_birdwatch::serve(my_game::app(bevy_birdwatch::headless(DefaultPlugins.build(), default())));
/// }
/// ```
///
/// The game advances only while a request steps it. Its session folder comes from
/// `BIRDWATCH_SESSION_DIR`, which `birdwatch start` sets, and is
/// `target/birdwatch/sessions/default` under the working directory without it. Shots and
/// the report go there, and once the game accepts requests it announces its address
/// there in `session.json`, which it removes as it stops. `BIRDWATCH_WINDOW`, which
/// `birdwatch start --window` sets, gives the window size and scale factor to emulate, as
/// [`crate::DriverBuilder::window`] and [`crate::DriverBuilder::scale_factor`] do. A step
/// that hangs aborts the process through the driver's watchdog, which a client sees as
/// the game gone.
///
/// Exits with code 2 when the driver or the listener cannot start, and when
/// `BIRDWATCH_WINDOW` holds no window.
pub fn serve(app: App) -> ! {
    match serve_until_stopped(app) {
        Ok(()) => std::process::exit(0),
        Err(e) => {
            eprintln!("birdwatch: cannot serve: {e}");
            std::process::exit(2)
        }
    }
}

/// The session folder, absolute, so the paths responses name hold for a client in
/// another directory.
fn session_dir() -> std::io::Result<PathBuf> {
    let dir = std::env::var_os(SESSION_DIR_VAR).map_or_else(|| PathBuf::from("target/birdwatch/sessions/default"), PathBuf::from);
    std::path::absolute(dir)
}

fn serve_until_stopped(app: App) -> Result<(), String> {
    let dir = session_dir().map_err(|e| format!("cannot find the session folder: {e}"))?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let mut builder = Driver::builder(app).out(&dir);
    if let Some(window) = std::env::var_os(WINDOW_VAR) {
        let window: WindowSize = window.to_str().ok_or_else(|| format!("{WINDOW_VAR} is not text"))?.parse().map_err(|e| format!("{WINDOW_VAR}: {e}"))?;
        builder = builder.window(window.width, window.height);
        if let Some(factor) = window.scale_factor { builder = builder.scale_factor(factor); }
    }
    let mut driver = builder.build().map_err(|e| e.to_string())?;
    let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|e| format!("cannot listen: {e}"))?;
    let address = listener.local_addr().map_err(|e| e.to_string())?.to_string();
    announce(&dir, &Session { address, pid: std::process::id(), protocol: PROTOCOL })?;
    for stream in listener.incoming() {
        // A client that failed to connect costs this game nothing; the next one may not.
        let Ok(stream) = stream else { continue };
        if answer(&mut driver, stream) { break; }
    }
    // Dropping the driver writes its report into the session folder. A stopping client
    // waits for the session file to go, so the report comes first. It also takes a
    // refused connection while the file is there for a game that died, so the listener
    // stays open until the file is gone.
    drop(driver);
    std::fs::remove_file(dir.join(SESSION_FILE)).ok();
    drop(listener);
    Ok(())
}

/// Writes `session` as the session file. A client polls for the file, so it is written
/// aside and renamed into place, and the client never reads half of it.
fn announce(dir: &Path, session: &Session) -> Result<(), String> {
    let json = serde_json::to_string(session).map_err(|e| e.to_string())?;
    let aside = dir.join(format!(".{SESSION_FILE}.tmp"));
    std::fs::write(&aside, json).map_err(|e| format!("cannot write {}: {e}", aside.display()))?;
    std::fs::rename(&aside, dir.join(SESSION_FILE)).map_err(|e| format!("cannot announce the session: {e}"))
}

/// How long a client has to send its whole request once connected.
const REQUEST_LIMIT: std::time::Duration = std::time::Duration::from_secs(5);

/// How long a client has to take in the response before the game moves on without it.
const RESPONSE_LIMIT: std::time::Duration = std::time::Duration::from_secs(5);

/// The longest request a game reads, far above any request's real size.
const MAX_REQUEST: u64 = 1 << 20;

/// Reads one request from `stream`, runs it, and writes the response. Returns whether the
/// request was to stop. A client that sent no readable request gets an error response.
fn answer(driver: &mut Driver, stream: TcpStream) -> bool {
    // The game waits on one client at a time, so one that connects and sends nothing, or
    // sends without end, would hold it, and no other client could stop it. A client
    // writes its request as it connects, so the whole request has one deadline: a
    // timeout per read would let a client that sends a byte at a time hold the game
    // forever (#54).
    let deadline = Deadline { stream: &stream, until: std::time::Instant::now() + REQUEST_LIMIT };
    let mut line = String::new();
    let read = BufReader::new(deadline.take(MAX_REQUEST)).read_line(&mut line);
    let request = read.map_err(|e| format!("no whole request within {REQUEST_LIMIT:?}: {e}")).and_then(|_| {
        if !line.ends_with('\n') { return Err(format!("the request did not end its line within {REQUEST_LIMIT:?} and {MAX_REQUEST} bytes")); }
        serde_json::from_str::<Request>(&line).map_err(|e| format!("not a request: {e}"))
    });
    let (response, stop) = match request {
        Ok(request) => {
            let stop = request == Request::Stop;
            (run(driver, request), stop)
        }
        Err(error) => (Response { frame: driver.frame(), error: Some(error), ..default() }, false),
    };
    let mut json = serde_json::to_string(&response).unwrap_or_else(|e| format!("{{\"frame\":{},\"error\":\"cannot encode the response: {e}\"}}", driver.frame()));
    json.push('\n');
    // A client that hung up, or stopped reading, misses its answer; the game goes on
    // either way. The whole answer has one deadline, since a client that reads a byte at
    // a time would keep each write within a timeout of its own.
    let mut deadline = Deadline { stream: &stream, until: std::time::Instant::now() + RESPONSE_LIMIT };
    deadline.write_all(json.as_bytes()).ok();
    stop
}

/// Reads from and writes to `stream` until `until`, and fails with `TimedOut` after it,
/// however the reads or writes before it went.
struct Deadline<'a> {
    stream: &'a TcpStream,
    until: std::time::Instant,
}

impl Read for Deadline<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let left = self.until.saturating_duration_since(std::time::Instant::now());
        // A zero timeout means none to `set_read_timeout`, so the deadline ends here.
        if left.is_zero() { return Err(std::io::ErrorKind::TimedOut.into()); }
        self.stream.set_read_timeout(Some(left))?;
        self.stream.read(buf)
    }
}

impl Write for Deadline<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let left = self.until.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() { return Err(std::io::ErrorKind::TimedOut.into()); }
        self.stream.set_write_timeout(Some(left))?;
        (&mut &*self.stream).write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Runs `request` on the driver, and answers with the frame, any error, and the probe
/// changes and files it caused.
fn run(driver: &mut Driver, request: Request) -> Response {
    let (changes_before, files_before) = {
        let report = driver.report();
        (report.probes.len(), report.written.len())
    };
    let mut response = Response::default();
    // A wait that gives up names what it waited for, since the line a `NeverHeld` names
    // is in this file, which tells a client nothing.
    let mut waited_for = None;
    let result = match request {
        Request::Step { frames } => driver.step(frames).map(|_| ()),
        Request::Wait { probe, value, max_frames } => driver.probe(&probe).and_then(|_| {
            waited_for = Some(format!("{probe}={value}"));
            let steps = driver.step_until(max_frames, |world| crate::probe::read(world, &probe).as_deref() == Some(value.as_str()))?;
            response.steps = Some(steps);
            Ok(())
        }),
        Request::WaitFor { target, max_frames } => select(target).and_then(|target| {
            waited_for = Some(target.to_string());
            driver.step_until(max_frames, |world| crate::select::find_all(world, &target).is_ok_and(|found| !found.is_empty())).map(|steps| response.steps = Some(steps))
        }),
        Request::WaitDrawn { max_frames } => {
            waited_for = Some("drawn".to_string());
            driver.step_until_drawn(max_frames).map(|steps| response.steps = Some(steps))
        }
        Request::Probes => {
            response.probes = Some(crate::probe::read_all(driver.world()));
            Ok(())
        }
        Request::Shot { name, crop, scale, undrawn } => shot_options(crop, scale, undrawn).and_then(|options| driver.save_shot(&name, options)).map(|_| ()),
        #[cfg(feature = "picking")]
        Request::Click { target } => point(target).and_then(|target| driver.click(target).map(|_| ())),
        #[cfg(feature = "picking")]
        Request::Drag { from, to } => point(from).and_then(|from| point(to).and_then(|to| driver.drag(from, to).map(|_| ()))),
        #[cfg(feature = "picking")]
        Request::Scroll { target, dx, dy } => point(target).and_then(|target| driver.scroll(target, Vec2::new(dx, dy)).map(|_| ())),
        #[cfg(feature = "picking")]
        Request::Point { target } => point(target).and_then(|target| driver.point_at(target).map(|_| ())),
        #[cfg(not(feature = "picking"))]
        Request::Click { .. } | Request::Drag { .. } | Request::Scroll { .. } | Request::Point { .. } => Err(DriveError::FeatureDisabled { feature: "picking", needed_for: "point" }),
        Request::Tap { target } => point(target).and_then(|target| driver.tap(target).map(|_| ())),
        Request::Swipe { from, to, steps } => point(from).and_then(|from| point(to).and_then(|to| driver.swipe(from, to, steps).map(|_| ()))),
        Request::KeyPress { key } => key_code(&key).and_then(|key| driver.keyboard().press(key)).map(|_| ()),
        Request::KeyRelease { key } => key_code(&key).and_then(|key| driver.keyboard().release(key)).map(|_| ()),
        Request::KeyHold { key, frames } => key_code(&key).and_then(|key| driver.keyboard().hold(key, frames)).map(|_| ()),
        Request::TypeText { text } => driver.keyboard().type_text(&text).map(|_| ()),
        Request::MousePress { button } => mouse_button(button).and_then(|button| driver.mouse().press(button)).map(|_| ()),
        Request::MouseRelease { button } => mouse_button(button).and_then(|button| driver.mouse().release(button)).map(|_| ()),
        Request::MouseHold { button, frames } => mouse_button(button).and_then(|button| driver.mouse().hold(button, frames)).map(|_| ()),
        Request::Ui => ui(driver).map(|ui| response.ui = Some(ui)),
        Request::Burst { name, every, count, crop, scale, undrawn } => shot_options(crop, scale, undrawn).and_then(|options| driver.save_burst(&name, every, count.get(), options)).map(|_| ()),
        Request::Record { name } => driver.start_recording(&name).map(|_| ()),
        Request::RecordStop => driver.stop_recording().map(|_| ()),
        Request::FrameTime { seconds } => match std::time::Duration::try_from_secs_f64(seconds) {
            Ok(frame_time) => {
                driver.set_frame_time(frame_time);
                Ok(())
            }
            Err(_) => Err(DriveError::BadFrameTime { seconds }),
        },
        // A recording still running is written before the answer, rather than when the
        // driver drops after it, so the response lists its files and any error.
        Request::Stop if driver.recording.is_some() => driver.stop_recording().map(|_| ()),
        Request::Stop => Ok(()),
        other => Err(DriveError::UnsupportedRequest(format!("{other:?}"))),
    };
    response.frame = driver.frame();
    // Each shot the client accepted of a frame that lacked a pipeline, a burst's later
    // tiles too, warns the client, which may not read the log the driver warns in.
    response.warnings = std::mem::take(&mut driver.undrawn_warnings);
    response.warnings.dedup();
    response.error = result.err().map(|e| match (e, waited_for) {
        (DriveError::NeverHeld { max_frames, .. }, Some(condition)) => format!("{condition} did not hold within {max_frames} frames"),
        (e, _) => e.to_string(),
    });
    let report = driver.report();
    response.changes = report.probes[changes_before..].iter().map(|change| ProbeChange { frame: change.frame, probe: change.probe.clone(), value: change.value.clone() }).collect();
    response.files = report.written[files_before..].to_vec();
    response
}

/// A request's crop, scale, and acceptance of undrawn frames as the driver's shot options.
fn shot_options(crop: Option<birdwatch_protocol::Crop>, scale: Option<NonZeroU32>, undrawn: bool) -> Result<ShotOptions, DriveError> {
    let crop = match crop {
        None => None,
        Some(birdwatch_protocol::Crop::Centre(size)) => Some(Crop::Centre(UVec2::from_array(size))),
        Some(birdwatch_protocol::Crop::Region([x, y, width, height])) => Some(Crop::region(x, y, width, height)),
        Some(other) => return Err(DriveError::UnsupportedRequest(format!("the crop {other:?}"))),
    };
    Ok(ShotOptions { crop, scale: scale.unwrap_or(NonZeroU32::MIN), undrawn })
}

/// `selector` as birdwatch's own selector. A text selector needs the `ui` feature, which
/// finds UI text.
fn select(selector: Selector) -> Result<Select, DriveError> {
    let mut select = match selector.by {
        By::Id(id) => Select::id(id),
        By::Name(name) => Select::name(name),
        #[cfg(feature = "ui")]
        By::Text(text) => Select::text(text),
        #[cfg(not(feature = "ui"))]
        By::Text(_) => return Err(DriveError::FeatureDisabled { feature: "ui", needed_for: "find text" }),
        other => return Err(DriveError::UnsupportedRequest(format!("the selector kind {other:?}"))),
    };
    if let Some(within) = selector.within { select = select.within(self::select(*within)?); }
    if let Some(index) = selector.nth { select = select.nth(index); }
    Ok(select)
}

/// `target` as a point to act on.
fn point(target: Target) -> Result<Point, DriveError> {
    match target {
        Target::Position { x, y } => Ok(Point::At(Vec2::new(x, y))),
        Target::Selector(selector) => select(selector).map(Point::Selected),
        other => Err(DriveError::UnsupportedRequest(format!("the target {other:?}"))),
    }
}

fn mouse_button(button: birdwatch_protocol::MouseButton) -> Result<MouseButton, DriveError> {
    match button {
        birdwatch_protocol::MouseButton::Left => Ok(MouseButton::Left),
        birdwatch_protocol::MouseButton::Right => Ok(MouseButton::Right),
        birdwatch_protocol::MouseButton::Middle => Ok(MouseButton::Middle),
        other => Err(DriveError::UnsupportedRequest(format!("the mouse button {other:?}"))),
    }
}

/// The key `name` names, by its `KeyCode` variant, such as `KeyW`, `Space`, or
/// `ArrowLeft`, or by a short form: a letter for its key, a digit for its key in the row
/// above the letters, and `Shift`, `Ctrl`, `Alt`, `Esc`, and `Enter`. Reflection reads the
/// variant names, so every key Bevy knows is reachable without a table to keep up.
fn key_code(name: &str) -> Result<KeyCode, DriveError> {
    let variant = match name {
        letter if letter.len() == 1 && letter.chars().all(|c| c.is_ascii_alphabetic()) => format!("Key{}", letter.to_ascii_uppercase()),
        digit if digit.len() == 1 && digit.chars().all(|c| c.is_ascii_digit()) => format!("Digit{digit}"),
        "Shift" => "ShiftLeft".into(),
        "Ctrl" => "ControlLeft".into(),
        "Alt" => "AltLeft".into(),
        "Esc" => "Escape".into(),
        other => other.to_string(),
    };
    KeyCode::from_reflect(&DynamicEnum::new(variant.as_str(), DynamicVariant::Unit)).ok_or_else(|| DriveError::UnknownKey(name.to_string()))
}

/// The visible UI as the protocol lists it.
#[cfg(feature = "ui")]
fn ui(driver: &mut Driver) -> Result<Vec<birdwatch_protocol::UiNode>, DriveError> {
    let listed = crate::select::outline(driver.world_mut());
    Ok(listed.into_iter().map(|node| birdwatch_protocol::UiNode { depth: node.depth, id: node.id, name: node.name, text: node.text, rect: node.rect }).collect())
}

/// Without the `ui` feature, the driver cannot read the UI.
#[cfg(not(feature = "ui"))]
fn ui(_: &mut Driver) -> Result<Vec<birdwatch_protocol::UiNode>, DriveError> {
    Err(DriveError::FeatureDisabled { feature: "ui", needed_for: "read the UI" })
}
