//! The `birdwatch` command line: drives a game served with `bevy_birdwatch::serve`, one
//! command per call, so an agent explores it through single shell commands.
//!
//! `birdwatch start -- <command>` runs the game's command in the background and returns
//! once it serves. Each later command connects to it, sends one request, and prints the
//! answer as short lines, its errors on stderr, or every line as JSON with `--json`. The
//! exit code is [`OK`], [`FAILED`], or [`GONE`].

use std::{
    io::{BufRead, BufReader, Write},
    net::TcpStream,
    num::NonZeroU32,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use birdwatch_protocol::{By, Crop, MouseButton, Request, Response, Selector, Session, Target, WindowSize, PROTOCOL, SESSION_DIR_VAR, SESSION_FILE, WINDOW_VAR};
use clap::{Parser, Subcommand};

/// The exit code of a command that did what it asked.
pub const OK: u8 = 0;
/// The exit code of a command the game refused or that failed, a command line that did
/// not parse, or a `diff` that found pixels that differ.
pub const FAILED: u8 = 2;
/// The exit code when no game serves the session, or the game went away mid-command, as
/// when its watchdog ended a hung step.
pub const GONE: u8 = 3;

#[derive(Parser)]
#[command(name = "birdwatch", version, about = "Drive a Bevy game served with bevy_birdwatch, one command per call")]
struct Cli {
    /// The session to act on, so several games can be served at once.
    #[arg(long, global = true, default_value = "default")]
    session: String,
    /// The folder sessions live in.
    #[arg(long, global = true, default_value = "target/birdwatch/sessions")]
    sessions: PathBuf,
    /// Print every line as a JSON object on stdout: the game's answer as the protocol's
    /// schema describes it, what `diff` found as `{"count": ...}`, and errors as
    /// `{"error": ...}`.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Run a game command in the background and wait until it serves, compiling included.
    /// The game must call `bevy_birdwatch::serve` when `bevy_birdwatch::serving()` holds,
    /// which this command arranges.
    Start {
        /// How many seconds to wait for the game to serve.
        #[arg(long, default_value_t = 900)]
        timeout: u64,
        /// The window to emulate, WIDTHxHEIGHT in logical pixels with an optional @SCALE
        /// for the screen's scale factor, such as 1920x1080 or 640x360@2. Shots are the
        /// size times the scale factor, up to 16384 pixels on a side. Without it, the
        /// game's own window holds.
        #[arg(long, value_parser = parse_window)]
        window: Option<WindowSize>,
        /// The command that runs the game, after `--`.
        #[arg(last = true, required = true)]
        command: Vec<String>,
    },
    /// End the game, and wait until it has written its report into the session folder.
    Stop {
        /// How many seconds to wait, once the game answered, for it to write its report
        /// and exit. The game writes a recording that is still running before it
        /// answers, and that takes as long as it takes. A game that runs past the
        /// timeout keeps running and finishes on its own.
        #[arg(long, default_value_t = 600)]
        timeout: u64,
    },
    /// Advance the game some frames.
    Step {
        /// How many frames.
        frames: u32,
    },
    /// Step until a probe reads a value, given as `PROBE=VALUE`, until a selector matches,
    /// such as a button a click needs, or with `drawn` until the last frame drew with
    /// every render pipeline it needed.
    Wait {
        /// The probe and the value to wait for, such as `screen=Menu`, a selector, such as
        /// `text:PLAY`, or `drawn`.
        condition: String,
        /// How many frames to step before failing.
        #[arg(long, default_value_t = 600)]
        max: u32,
    },
    /// Print every probe's value now.
    Probes,
    /// Save a shot of the current frame as `NAME.png` in the session folder, such as
    /// `shot door --crop 310,495,100x170 --scale 3` for that region enlarged three times.
    Shot {
        /// The file name.
        name: String,
        #[command(flatten)]
        options: ShotArgs,
    },
    /// Click a target: a selector, or a position `X,Y` in pixels of a shot.
    Click {
        /// The target, such as `text:PLAY`, `id:play`, `name:Robin`, `text:OK in
        /// id:dialog`, `text:Row nth:2`, or `640,360`.
        target: String,
    },
    /// Drag from one target to another with the left button.
    Drag {
        /// Where the drag starts.
        from: String,
        /// Where it ends.
        to: String,
    },
    /// Scroll over a selector's entity with the mouse wheel.
    Scroll {
        /// Where to scroll: a selector, or a position `X,Y` in pixels of a shot.
        target: String,
        /// Logical pixels the wheel turns, positive up and negative down, as Bevy counts
        /// them.
        #[arg(allow_negative_numbers = true)]
        dy: f32,
        /// Logical pixels to scroll sideways.
        #[arg(long, default_value_t = 0.0, allow_negative_numbers = true)]
        dx: f32,
    },
    /// Move the pointer to a target without pressing, one frame.
    Point {
        /// Where to point.
        target: String,
    },
    /// Tap a target with a finger on the touch screen, two frames.
    Tap {
        /// What to tap: a selector, or a position `X,Y` in pixels of a shot.
        target: String,
    },
    /// Swipe a finger from one target to another, `--steps` frames and two more.
    Swipe {
        /// Where the swipe starts.
        from: String,
        /// Where it ends.
        to: String,
        /// How many moves it takes, a frame each.
        #[arg(long, default_value_t = 4)]
        steps: u32,
    },
    /// Hold a key for some frames, or press or release it, as Bevy's `KeyCode` names it:
    /// `KeyW` or `W`, `Space`, `ArrowLeft`, `Shift`, `Ctrl`, `Esc`, `Enter`.
    Key {
        /// The key.
        key: String,
        /// How many frames to hold it.
        #[arg(long, default_value_t = 1, conflicts_with_all = ["down", "up"])]
        frames: u32,
        /// Press it and keep it down, without stepping.
        #[arg(long, conflicts_with = "up")]
        down: bool,
        /// Release it, without stepping.
        #[arg(long)]
        up: bool,
    },
    /// Type text, one frame per character.
    Type {
        /// The text.
        text: String,
    },
    /// Hold a mouse button for some frames, or press or release it.
    Mouse {
        /// `left`, `right`, or `middle`.
        button: String,
        /// How many frames to hold it.
        #[arg(long, default_value_t = 1, conflicts_with_all = ["down", "up"])]
        frames: u32,
        /// Press it and keep it down, without stepping.
        #[arg(long, conflicts_with = "up")]
        down: bool,
        /// Release it, without stepping.
        #[arg(long)]
        up: bool,
    },
    /// Print the visible UI as a tree of test ids, names, and text, with where each shows:
    /// its centre and size in pixels of a shot, which `click X,Y` takes, whatever the
    /// window's scale factor.
    Ui,
    /// Take COUNT shots EVERY frames apart and tile them into NAME.png, each cropped and
    /// enlarged as `shot` does, such as `burst open 5 6 --crop 310,495,100x170 --scale 3`.
    Burst {
        /// The file name.
        name: String,
        /// Frames between shots.
        every: u32,
        /// How many shots, at least one.
        count: NonZeroU32,
        #[command(flatten)]
        options: ShotArgs,
    },
    /// Compare two shots in the session folder, named as `shot` names them, and print how
    /// many pixels differ and the box around them, such as `diff before after`. Exits 0
    /// when none differs, and 2 when some do, after writing an image with them marked. It
    /// needs no running game.
    Diff {
        /// The first shot.
        a: String,
        /// The second shot.
        b: String,
        /// How far each RGBA channel may differ, 0 to 255, and still match, such as
        /// `--tolerance 2` for a renderer that shifts colours slightly.
        #[arg(long, default_value_t = 0)]
        tolerance: u8,
        /// Where to write the marked image, named as `shot` names files. It is
        /// `diff-A-B.png` unless named.
        #[arg(long)]
        out: Option<String>,
    },
    /// Print the colour of one pixel of a shot in the session folder, named as `shot`
    /// names it, as 8-bit sRGB RGBA, such as `pixel menu 640,360`. It needs no running
    /// game.
    Pixel {
        /// The shot.
        shot: String,
        /// The pixel, `X,Y` in pixels of the shot as `click X,Y` takes them.
        at: String,
    },
    /// Print the colours of a shot in the session folder, or of a region of it: each RGBA
    /// channel's mean, spread (standard deviation), lowest and highest value, such as
    /// `measure menu --crop 310,495,100x170`. It needs no running game.
    Measure {
        /// The shot.
        shot: String,
        /// The part to measure, as `shot --crop` takes it: `X,Y,WIDTHxHEIGHT` or the
        /// centre `WIDTHxHEIGHT`. The whole shot unless given.
        #[arg(long)]
        crop: Option<String>,
    },
    /// Record every frame stepped from now on as NAME, or `record stop` to write it.
    Record {
        /// The recording's name, or `stop`.
        name: String,
    },
    /// Set the game time each step advances from the next step on, such as `frame-time
    /// 0.001` to look at a quick animation step by step, or with no value 1/60 s again.
    /// Steps stay steps: `step N` and `wait --max N` count frames, so a slowed game takes
    /// more of them to get anywhere. A recording running keeps its frame rate, so it plays
    /// the slowed steps in slow motion, their sound stretched to match.
    FrameTime {
        /// The game time each step advances, in seconds. 1/60 unless given.
        #[arg(allow_negative_numbers = true)]
        seconds: Option<f64>,
    },
    /// Run a script of these commands, one per line as typed after `birdwatch`, with `#`
    /// comments and quotes as a shell takes them. It stops at the first command that
    /// fails and exits with that command's code. With a game command after `--`, it starts
    /// the game first and stops it at the end, also after a failure.
    Run {
        /// The script.
        script: PathBuf,
        /// How many seconds to wait for a started game to serve.
        #[arg(long, default_value_t = 900)]
        timeout: u64,
        /// The window to emulate for a started game, as `start --window` takes it.
        #[arg(long, requires = "command", value_parser = parse_window)]
        window: Option<WindowSize>,
        /// The command that runs the game, after `--`.
        #[arg(last = true)]
        command: Vec<String>,
    },
}

/// How `shot` and `burst` frame each shot.
#[derive(clap::Args)]
struct ShotArgs {
    /// Keep only part of the shot, in pixels of a shot as `click X,Y` takes them: a region
    /// `X,Y,WIDTHxHEIGHT` such as `310,495,100x170`, or the centre `WIDTHxHEIGHT` such as
    /// `640x360`.
    #[arg(long)]
    crop: Option<String>,
    /// Enlarge what is kept this many times, each pixel a block that many pixels wide and
    /// tall, such as `--scale 3`, up to 16384 pixels on a side.
    #[arg(long)]
    scale: Option<NonZeroU32>,
    /// Take the shot even when the frame drew without some render pipeline, such as one
    /// whose shader failed to compile, rather than fail. The shot misses what those
    /// pipelines draw, and a warning says what the frame lacked.
    #[arg(long)]
    undrawn: bool,
}

/// Runs the command line `args`, the program name first, and returns the exit code. It
/// prints its results to `out` and its errors to `err`, except under `--json`, where
/// every line goes to `out` as a JSON object, errors as `{"error": ...}`.
pub fn run(args: impl IntoIterator<Item = String>, out: &mut dyn Write, err: &mut dyn Write) -> u8 {
    let args: Vec<String> = args.into_iter().collect();
    // Before parsing, so a command line that fails to parse still answers in JSON. A
    // `--json` after `--` belongs to the game's command.
    let json = args.iter().take_while(|arg| *arg != "--").any(|arg| arg == "--json");
    let mut p = Printer { out, err, json };
    match Cli::try_parse_from(args) {
        Ok(cli) => execute(cli, &mut p),
        Err(e) if e.use_stderr() => p.fail(FAILED, e.to_string().trim_end()),
        // Help and the version are what was asked for.
        Err(e) => {
            writeln!(p.out, "{e}").ok();
            OK
        }
    }
}

/// Where a command prints: results to `out`, errors to `err`, and both to `out` as JSON
/// lines under `--json`, so an agent that parses the output reads every line of it.
struct Printer<'a> {
    out: &'a mut dyn Write,
    err: &'a mut dyn Write,
    json: bool,
}

impl Printer<'_> {
    /// Prints `why` as an error and returns `code`.
    fn fail(&mut self, code: u8, why: &str) -> u8 {
        if self.json {
            writeln!(self.out, "{}", serde_json::json!({ "error": why })).ok();
        } else {
            writeln!(self.err, "error: {why}").ok();
        }
        code
    }
}

/// Runs the parsed command line `cli`, printing through `p`, and returns the exit code.
fn execute(cli: Cli, p: &mut Printer) -> u8 {
    let dir = match std::path::absolute(cli.sessions.join(&cli.session)) {
        Ok(dir) => dir,
        Err(e) => return p.fail(FAILED, &format!("cannot find the session folder: {e}")),
    };
    let stop_timeout = match cli.command {
        Commands::Stop { timeout } => Duration::from_secs(timeout),
        _ => Duration::ZERO,
    };
    let request = match cli.command {
        Commands::Start { timeout, window, command } => return start(&dir, &command, window, Duration::from_secs(timeout), p),
        Commands::Diff { a, b, tolerance, out } => return diff(&dir, &a, &b, tolerance, out.as_deref(), p),
        Commands::Pixel { shot, at } => return pixel(&dir, &shot, &at, p),
        Commands::Measure { shot, crop } => return measure(&dir, &shot, crop.as_deref(), p),
        Commands::Run { script, timeout, window, command } => return run_script(&cli.sessions, &cli.session, &dir, &script, &command, window, Duration::from_secs(timeout), p),
        Commands::Stop { .. } => Request::Stop,
        Commands::Step { frames } => Request::Step { frames },
        Commands::Wait { condition, max } if condition == "drawn" => Request::WaitDrawn { max_frames: max },
        Commands::Wait { condition, max } if SELECTOR_KINDS.iter().any(|kind| condition.starts_with(kind)) => match parse_selector(&condition) {
            Ok(target) => Request::WaitFor { target, max_frames: max },
            Err(why) => return p.fail(FAILED, &why),
        },
        Commands::Wait { condition, max } => match condition.split_once('=') {
            Some((probe, value)) => Request::Wait { probe: probe.to_string(), value: value.to_string(), max_frames: max },
            None => return p.fail(FAILED, &format!("a wait is PROBE=VALUE, a selector, or drawn, not {condition:?}")),
        },
        Commands::Probes => Request::Probes,
        Commands::Shot { name, options: ShotArgs { crop, scale, undrawn } } => match crop.as_deref().map(parse_crop).transpose() {
            Ok(crop) => Request::Shot { name, crop, scale, undrawn },
            Err(why) => return p.fail(FAILED, &why),
        },
        Commands::Click { target } => match parse_target(&target) {
            Ok(target) => Request::Click { target },
            Err(why) => return p.fail(FAILED, &why),
        },
        Commands::Drag { from, to } => match (parse_target(&from), parse_target(&to)) {
            (Ok(from), Ok(to)) => Request::Drag { from, to },
            (Err(why), _) | (_, Err(why)) => return p.fail(FAILED, &why),
        },
        Commands::Scroll { target, dy, dx } => match parse_target(&target) {
            Ok(target) => Request::Scroll { target, dx, dy },
            Err(why) => return p.fail(FAILED, &why),
        },
        Commands::Point { target } => match parse_target(&target) {
            Ok(target) => Request::Point { target },
            Err(why) => return p.fail(FAILED, &why),
        },
        Commands::Tap { target } => match parse_target(&target) {
            Ok(target) => Request::Tap { target },
            Err(why) => return p.fail(FAILED, &why),
        },
        Commands::Swipe { from, to, steps } => match (parse_target(&from), parse_target(&to)) {
            (Ok(from), Ok(to)) => Request::Swipe { from, to, steps },
            (Err(why), _) | (_, Err(why)) => return p.fail(FAILED, &why),
        },
        Commands::Key { key, frames, down, up } => match (down, up) {
            (true, _) => Request::KeyPress { key },
            (_, true) => Request::KeyRelease { key },
            _ => Request::KeyHold { key, frames },
        },
        Commands::Type { text } => Request::TypeText { text },
        Commands::Mouse { button, frames, down, up } => {
            let button = match button.to_ascii_lowercase().as_str() {
                "left" => MouseButton::Left,
                "right" => MouseButton::Right,
                "middle" => MouseButton::Middle,
                other => return p.fail(FAILED, &format!("a mouse button is left, right, or middle, not {other:?}")),
            };
            match (down, up) {
                (true, _) => Request::MousePress { button },
                (_, true) => Request::MouseRelease { button },
                _ => Request::MouseHold { button, frames },
            }
        }
        Commands::Ui => Request::Ui,
        Commands::Burst { name, every, count, options: ShotArgs { crop, scale, undrawn } } => match crop.as_deref().map(parse_crop).transpose() {
            Ok(crop) => Request::Burst { name, every, count, crop, scale, undrawn },
            Err(why) => return p.fail(FAILED, &why),
        },
        Commands::Record { name } if name == "stop" => Request::RecordStop,
        Commands::Record { name } => Request::Record { name },
        // The game checks the value too, for clients other than this one. Checking here
        // keeps NaN, which JSON cannot carry, from reaching it.
        Commands::FrameTime { seconds } => match seconds.unwrap_or(1.0 / 60.0) {
            seconds if Duration::try_from_secs_f64(seconds).is_ok() => Request::FrameTime { seconds },
            seconds => return p.fail(FAILED, &format!("{seconds} s is no frame time; give 0 or more seconds, such as 0.001")),
        },
    };
    let stopping = request == Request::Stop;
    // The session is read once, so the game whose version passed the check is the game
    // that gets the request, even when another replaced it in between (#55).
    let session = match read_session(&dir) {
        Ok(session) => session,
        Err(why) => return p.fail(GONE, &why),
    };
    // A stop is understood by every version, so a mismatched game can still be ended.
    if !stopping && session.protocol != PROTOCOL {
        return p.fail(FAILED, &mismatch(&session));
    }
    let asked = std::time::SystemTime::now();
    let response = match ask(&dir, &session, &request) {
        Ok(response) => response,
        Err(why) => return p.fail(GONE, &why),
    };
    print(&response, p);
    if stopping && let Err(why) = wait_until_gone(&dir, &session, stop_timeout, asked) { return p.fail(FAILED, &why); }
    if response.error.is_some() { FAILED } else { OK }
}

/// Runs the script at `path` against the session `session` in `sessions`, whose folder is
/// `dir`, starting the game with `command` in `window` first and stopping it after when
/// `command` is not empty. Each line prints as `> LINE` before its output, or as `{"line": N,
/// "command": LINE}` under `--json`.
#[allow(clippy::too_many_arguments)]
fn run_script(sessions: &Path, session: &str, dir: &Path, path: &Path, command: &[String], window: Option<WindowSize>, timeout: Duration, p: &mut Printer) -> u8 {
    let json = p.json;
    let script = match std::fs::read_to_string(path) {
        Ok(script) => script,
        Err(e) => return p.fail(FAILED, &format!("cannot read {}: {e}", path.display())),
    };
    let globals = |json: bool| {
        let mut globals = vec!["birdwatch".to_string(), "--sessions".into(), sessions.display().to_string(), "--session".into(), session.to_string()];
        if json { globals.push("--json".into()); }
        globals
    };
    let started = !command.is_empty();
    if started {
        let code = start(dir, command, window, timeout, p);
        if code != OK { return code; }
    }
    let mut code = OK;
    // A script that stopped the game itself leaves nothing to stop, and a game still
    // finishing that stop accepts no second one, which would wait for an answer (#55).
    let mut stop_sent = false;
    // Lines are split untrimmed, so a trailing `\ ` keeps its space. A CRLF file's `\r`
    // goes, since a backslash before it would otherwise keep it.
    for (number, raw) in script.lines().enumerate().map(|(index, line)| (index + 1, line.trim_end_matches('\r'))) {
        let words = words(raw);
        let line = raw.trim();
        // A blank line, or one that holds only a comment, is no command.
        if words.as_ref().is_ok_and(Vec::is_empty) { continue; }
        if json {
            writeln!(p.out, "{}", serde_json::json!({ "line": number, "command": line })).ok();
        } else {
            writeln!(p.out, "> {line}").ok();
        }
        let parsed = words.and_then(|words| Cli::try_parse_from(globals(json).into_iter().chain(words)).map_err(|e| e.to_string()));
        code = match parsed {
            Ok(Cli { command: Commands::Run { .. } | Commands::Start { .. }, .. }) => p.fail(FAILED, "a script cannot start a game or run another script"),
            Ok(cli) => {
                stop_sent |= matches!(cli.command, Commands::Stop { .. });
                execute(cli, p)
            }
            Err(why) => p.fail(FAILED, why.trim_end()),
        };
        if code != OK {
            p.fail(code, &format!("{}:{number} failed", path.display()));
            break;
        }
    }
    if started && !stop_sent && dir.join(SESSION_FILE).exists() && let Ok(cli) = Cli::try_parse_from(globals(false).into_iter().chain(["stop".to_string()])) {
        // A failed script still stops the game it started, and keeps its own code.
        let stopped = execute(cli, p);
        if code == OK { code = stopped; }
    }
    code
}

/// The words of a script line as a POSIX shell splits them: whitespace separates words, a
/// `#` that starts a word starts a comment to the end of the line, a backslash keeps the
/// character after it literally, single quotes keep everything literally, and double
/// quotes keep everything but `\"` and `\\`. Quotes next to other characters join them
/// into one word, and `''` is an empty word.
fn words(line: &str) -> Result<Vec<String>, String> {
    let (mut words, mut word, mut in_word) = (Vec::new(), String::new(), false);
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            c if c.is_whitespace() => {
                if in_word { words.push(std::mem::take(&mut word)); in_word = false; }
            }
            '#' if !in_word => break,
            '\\' => match chars.next() {
                Some(c) => { word.push(c); in_word = true; }
                None => return Err(format!("a \\ ends {line:?} with nothing to keep")),
            },
            '\'' => {
                in_word = true;
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(c) => word.push(c),
                        None => return Err(format!("an unclosed ' in {line:?}")),
                    }
                }
            }
            '"' => {
                in_word = true;
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some('\\') => match chars.next() {
                            Some(c @ ('"' | '\\')) => word.push(c),
                            Some(c) => { word.push('\\'); word.push(c); }
                            None => return Err(format!("an unclosed \" in {line:?}")),
                        },
                        Some(c) => word.push(c),
                        None => return Err(format!("an unclosed \" in {line:?}")),
                    }
                }
            }
            c => { word.push(c); in_word = true; }
        }
    }
    if in_word { words.push(word); }
    Ok(words)
}

/// The largest physical side `--window` takes. Most desktop GPUs take no larger
/// texture, and the game checks its own GPU's limit as it starts. Refusing here saves
/// starting, and compiling, a game that would refuse the window.
const MAX_WINDOW_SIDE: f32 = 16384.0;

/// The window `text` names, as [`WindowSize`] reads it, with neither physical side, the
/// logical one times the scale factor, past [`MAX_WINDOW_SIDE`].
fn parse_window(text: &str) -> Result<WindowSize, String> {
    let window: WindowSize = text.parse()?;
    let scale = window.scale_factor.unwrap_or(1.0);
    let (width, height) = ((window.width as f32 * scale).round(), (window.height as f32 * scale).round());
    if width > MAX_WINDOW_SIDE || height > MAX_WINDOW_SIDE {
        return Err(format!("the window {text:?} is {width}x{height} physical pixels, past {MAX_WINDOW_SIDE} on a side; give a smaller size or scale factor"));
    }
    Ok(window)
}

/// The target `text` names: a position `X,Y` in pixels of a shot, or a selector. Fails
/// on a position with a coordinate that is not a finite number, such as `NaN,100`, which
/// Rust's float parsing takes and JSON would carry as `null`.
fn parse_target(text: &str) -> Result<Target, String> {
    if let Some((x, y)) = text.split_once(',')
        && let (Ok(x), Ok(y)) = (x.trim().parse::<f32>(), y.trim().parse::<f32>())
    {
        if !(x.is_finite() && y.is_finite()) { return Err(format!("the target {text:?} has a coordinate that is not a finite number; give X,Y in pixels of a shot, such as 640,360")); }
        return Ok(Target::Position { x, y });
    }
    parse_selector(text).map(Target::Selector)
}

/// The prefixes a selector's text form starts with, one per kind.
const SELECTOR_KINDS: [&str; 3] = ["id:", "name:", "text:"];

/// The selector `text` names: `id:ID`, `name:NAME`, or `text:TEXT`, a value in double
/// quotes when it would otherwise read as more, followed by ` nth:N` to take the Nth of
/// several matches, and by ` in SELECTOR` to look only inside another selector's entity.
/// The first ` in ` before a kind prefix ends the selector, so text that reads `in`
/// stays whole. Inside a quoted value, ` in ` and ` nth:` are part of the value, and `\"`
/// and `\\` stand for `"` and `\`.
fn parse_selector(text: &str) -> Result<Selector, String> {
    let (own, within) = match SELECTOR_KINDS.iter().filter_map(|kind| unquoted(text, &format!(" in {kind}")).first().copied()).min() {
        Some(at) => (&text[..at], Some(Box::new(parse_selector(&text[at + 4..])?))),
        None => (text, None),
    };
    let (own, nth) = match unquoted(own, " nth:").last() {
        Some(&at) => {
            let index = &own[at + 5..];
            (&own[..at], Some(index.trim().parse().map_err(|_| format!("nth takes a number, not {index:?}"))?))
        }
        None => (own, None),
    };
    let (kind, value) = own.split_once(':').ok_or_else(|| format!("a selector is id:ID, name:NAME, or text:TEXT, not {own:?}"))?;
    let value = match value.strip_prefix('"') {
        Some(quoted) => unquote(quoted).ok_or_else(|| format!("a quoted value ends at its closing \", not {own:?}"))?,
        None => value.to_string(),
    };
    let by = match kind {
        "id" => By::Id(value),
        "name" => By::Name(value),
        "text" => By::Text(value),
        other => return Err(format!("a selector is id:, name:, or text:, not {other}:")),
    };
    Ok(Selector { by, within, nth })
}

/// The byte offsets in `text` where `pattern` starts outside a double-quoted value, in
/// order. A value is quoted when a `"` follows its kind's prefix directly, such as
/// `text:"`, at the start of `text` or of a ` in ` scope, and a `\` inside it keeps the
/// character after it from closing it. Elsewhere a `"` is an ordinary character, so
/// `text:5" screen in id:tv` and `text:Log:" in id:dialog` still look inside the scope.
fn unquoted(text: &str, pattern: &str) -> Vec<usize> {
    let (mut found, mut quoted, mut escaped) = (Vec::new(), false, false);
    for (at, c) in text.char_indices() {
        if quoted {
            match c {
                _ if escaped => escaped = false,
                '\\' => escaped = true,
                '"' => quoted = false,
                _ => {}
            }
        } else if c == '"' && opens_value(&text[..at]) {
            quoted = true;
        } else if text[at..].starts_with(pattern) {
            found.push(at);
        }
    }
    found
}

/// Whether `before`, the text before a `"`, ends with a kind prefix that starts the
/// selector or follows a ` in `, so the `"` opens that kind's value.
fn opens_value(before: &str) -> bool {
    SELECTOR_KINDS.iter().any(|kind| before.strip_suffix(kind).is_some_and(|rest| rest.is_empty() || rest.ends_with(" in ")))
}

/// The value inside a quoted selector value whose opening `"` is already gone, with `\"`
/// and `\\` read as `"` and `\`, or `None` unless its closing `"` is the last character.
fn unquote(rest: &str) -> Option<String> {
    let mut value = String::new();
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return chars.next().is_none().then_some(value),
            '\\' => match chars.next()? {
                c @ ('"' | '\\') => value.push(c),
                c => { value.push('\\'); value.push(c); }
            },
            c => value.push(c),
        }
    }
    None
}

/// The crop `text` names: a region `X,Y,WIDTHxHEIGHT`, or the centre `WIDTHxHEIGHT`.
fn parse_crop(text: &str) -> Result<Crop, String> {
    let wrong = || format!("a crop is X,Y,WIDTHxHEIGHT or WIDTHxHEIGHT in whole pixels, such as 310,495,100x170, not {text:?}");
    let parts: Vec<&str> = text.split(',').map(str::trim).collect();
    let (corner, size) = match parts[..] {
        [size] => (None, size),
        [x, y, size] => (Some((x.parse::<u32>().map_err(|_| wrong())?, y.parse::<u32>().map_err(|_| wrong())?)), size),
        _ => return Err(wrong()),
    };
    let (width, height) = size.split_once('x').ok_or_else(wrong)?;
    let (width, height) = (width.parse::<u32>().map_err(|_| wrong())?, height.parse::<u32>().map_err(|_| wrong())?);
    if width == 0 || height == 0 { return Err(format!("a crop holds at least one pixel, not {text:?}")); }
    Ok(match corner {
        Some((x, y)) => Crop::Region([x, y, width, height]),
        None => Crop::Centre([width, height]),
    })
}

/// Where the file `name` is in the session folder `dir`, as a PNG unless `name` has an
/// extension, as a served game names shots. An absolute `name` stays as it is.
fn png_path(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    if path.extension().is_some() { path } else { path.with_extension("png") }
}

/// Compares the shots `a` and `b` in the session folder `dir`, as `birdwatch diff` does,
/// and returns [`OK`] when no pixel differs or [`FAILED`] when some do, or when a shot
/// cannot be read or the two differ in size.
fn diff(dir: &Path, a: &str, b: &str, tolerance: u8, out: Option<&str>, p: &mut Printer) -> u8 {
    let (before, after) = match (read_shot(dir, a), read_shot(dir, b)) {
        (Ok(before), Ok(after)) => (before, after),
        (Err(why), _) | (_, Err(why)) => return p.fail(FAILED, &why),
    };
    let found = match birdwatch_diff::compare(&before, &after, tolerance) {
        Ok(found) => found,
        Err(why) => return p.fail(FAILED, &format!("{a} and {b}: {why}")),
    };
    let Some(bounds) = found.bounds else {
        if p.json {
            writeln!(p.out, "{}", serde_json::json!({ "count": 0 })).ok();
        } else {
            writeln!(p.out, "no pixels differ").ok();
        }
        return OK;
    };
    let stem = |name: &str| Path::new(name).file_stem().map_or_else(|| name.to_string(), |stem| stem.to_string_lossy().into_owned());
    // The default name gets its extension directly: shot names may hold dots, which
    // `png_path` would take for an extension.
    let marked = out.map_or_else(|| dir.join(format!("diff-{}-{}.png", stem(a), stem(b))), |out| png_path(dir, out));
    // Shots given as absolute paths need no session folder, so it may not exist yet.
    let written = marked.parent().map_or(Ok(()), std::fs::create_dir_all).map_err(|e| e.to_string()).and_then(|()| found.marked.save(&marked).map_err(|e| e.to_string()));
    if let Err(e) = written { return p.fail(FAILED, &format!("cannot write {}: {e}", marked.display())); }
    if p.json {
        let box_ = [bounds.x, bounds.y, bounds.width, bounds.height];
        writeln!(p.out, "{}", serde_json::json!({ "count": found.count, "bounds": box_, "files": [marked] })).ok();
    } else {
        writeln!(p.out, "{} pixels differ in {bounds}", found.count).ok();
        writeln!(p.out, "file {}", marked.display()).ok();
    }
    FAILED
}

/// Reads the shot `name` in the session folder `dir`, as `shot` names files.
fn read_shot(dir: &Path, name: &str) -> Result<birdwatch_diff::RgbaImage, String> {
    let path = png_path(dir, name);
    birdwatch_diff::image::open(&path).map(|image| image.to_rgba8()).map_err(|e| format!("cannot read {}: {e}", path.display()))
}

/// Prints the colour of the pixel `at`, `X,Y`, of the shot `name` in `dir`.
fn pixel(dir: &Path, name: &str, at: &str, p: &mut Printer) -> u8 {
    let shot = match read_shot(dir, name) {
        Ok(shot) => shot,
        Err(why) => return p.fail(FAILED, &why),
    };
    let Some((x, y)) = at.split_once(',').and_then(|(x, y)| Some((x.trim().parse::<u32>().ok()?, y.trim().parse::<u32>().ok()?))) else {
        return p.fail(FAILED, &format!("a pixel is X,Y in whole pixels, such as 640,360, not {at:?}"));
    };
    let Some(&birdwatch_diff::image::Rgba(rgba)) = shot.get_pixel_checked(x, y) else {
        return p.fail(FAILED, &format!("the pixel {x},{y} lies past the {}x{} shot", shot.width(), shot.height()));
    };
    if p.json {
        writeln!(p.out, "{}", serde_json::json!({ "at": [x, y], "rgba": rgba })).ok();
    } else {
        let [r, g, b, a] = rgba;
        writeln!(p.out, "{x},{y} = {r} {g} {b} {a} (#{r:02x}{g:02x}{b:02x}{a:02x})").ok();
    }
    OK
}

/// Prints the colours of the shot `name` in `dir`, cropped as `crop` says.
fn measure(dir: &Path, name: &str, crop: Option<&str>, p: &mut Printer) -> u8 {
    let shot = match read_shot(dir, name) {
        Ok(shot) => shot,
        Err(why) => return p.fail(FAILED, &why),
    };
    let (width, height) = shot.dimensions();
    let region = match crop.map(parse_crop).transpose() {
        Err(why) => return p.fail(FAILED, &why),
        Ok(None) => [0, 0, width, height],
        // As a served shot crops: the centre keeps the whole shot along a side where it
        // asks for more.
        Ok(Some(Crop::Centre([w, h]))) => {
            let (w, h) = (w.min(width), h.min(height));
            [(width - w) / 2, (height - h) / 2, w, h]
        }
        Ok(Some(Crop::Region(region))) => region,
        Ok(Some(_)) => return p.fail(FAILED, "this birdwatch does not know that crop"),
    };
    let [x, y, w, h] = region;
    if x.checked_add(w).is_none_or(|right| right > width) || y.checked_add(h).is_none_or(|bottom| bottom > height) {
        return p.fail(FAILED, &format!("the crop {x},{y},{w}x{h} reaches past the {width}x{height} shot"));
    }
    let kept = birdwatch_diff::image::imageops::crop_imm(&shot, x, y, w, h).to_image();
    let Some(found) = birdwatch_diff::measure(&kept) else { return p.fail(FAILED, "the crop holds no pixel") };
    if p.json {
        writeln!(p.out, "{}", serde_json::json!({ "pixels": found.pixels, "region": region, "mean": found.mean, "spread": found.spread, "min": found.min, "max": found.max })).ok();
    } else {
        let row = |values: [f64; 4]| values.map(|v| format!("{v:.1}")).join(" ");
        writeln!(p.out, "{} pixels in {x},{y},{w}x{h}", found.pixels).ok();
        writeln!(p.out, "mean   {}", row(found.mean)).ok();
        writeln!(p.out, "spread {}", row(found.spread)).ok();
        writeln!(p.out, "min    {}", found.min.map(|v| v.to_string()).join(" ")).ok();
        writeln!(p.out, "max    {}", found.max.map(|v| v.to_string()).join(" ")).ok();
    }
    OK
}

/// Starts `command` as the game of the session in `dir`, its output in `app.log` there,
/// emulating `window` if given, and waits up to `timeout` for it to announce itself.
fn start(dir: &Path, command: &[String], window: Option<WindowSize>, timeout: Duration, p: &mut Printer) -> u8 {
    if let Ok(session) = read_session(dir)
        && TcpStream::connect(&session.address).is_ok()
    {
        return p.fail(FAILED, &format!("the session already serves a game at {}, pid {}; stop it first", session.address, session.pid));
    }
    if let Err(e) = std::fs::create_dir_all(dir) { return p.fail(FAILED, &format!("cannot create {}: {e}", dir.display())); }
    // A file left by a game that died without stopping would announce a dead address.
    std::fs::remove_file(dir.join(SESSION_FILE)).ok();
    let log_path = dir.join("app.log");
    let log = match std::fs::File::create(&log_path) {
        Ok(log) => log,
        Err(e) => return p.fail(FAILED, &format!("cannot create {}: {e}", log_path.display())),
    };
    let Ok(log_too) = log.try_clone() else { return p.fail(FAILED, "cannot share the log between stdout and stderr") };
    let mut game = Command::new(&command[0]);
    game.args(&command[1..]).env(SESSION_DIR_VAR, dir).stdin(Stdio::null()).stdout(log).stderr(log_too);
    // A window inherited from this command's environment, such as from a served game that
    // runs birdwatch, would apply to a start that asked for none.
    match window {
        Some(window) => game.env(WINDOW_VAR, window.to_string()),
        None => game.env_remove(WINDOW_VAR),
    };
    // The game outlives this command, so a Ctrl-C in the terminal that started it does not
    // reach the game through the terminal's process group. Its own group also holds every
    // process it starts, which `kill_tree` relies on.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut game, 0);
    // Windows disables Ctrl-C for a new process group's processes.
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut game, CREATE_NEW_PROCESS_GROUP);
    let mut child = match game.spawn() {
        Ok(child) => Starting(Some(child)),
        Err(e) => return p.fail(FAILED, &format!("cannot run {:?}: {e}", command[0])),
    };
    let started = Instant::now();
    loop {
        if let Ok(session) = read_session(dir) {
            if session.protocol != PROTOCOL {
                // The game this start owns serves a protocol nobody here speaks, so it
                // ends with its session file rather than wait for a matching command line.
                drop(child);
                std::fs::remove_file(dir.join(SESSION_FILE)).ok();
                return p.fail(FAILED, &mismatch(&session));
            }
            child.serving();
            if p.json {
                writeln!(p.out, "{}", serde_json::json!({ "session": dir, "address": session.address, "pid": session.pid, "log": log_path })).ok();
            } else {
                writeln!(p.out, "serving {} at {}, pid {}", dir.display(), session.address, session.pid).ok();
                writeln!(p.out, "log {}", log_path.display()).ok();
            }
            return OK;
        }
        if let Some(status) = child.ended() {
            return p.fail(FAILED, &format!("the game ended with {status} before it served; see {}", log_path.display()));
        }
        if started.elapsed() > timeout {
            return p.fail(FAILED, &format!("the game did not serve within {}s; see {}", timeout.as_secs(), log_path.display()));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// A game `start` launched and owns until it serves. Dropping it before
/// [`Starting::serving`] ends the game and every process it started, so no failed start
/// leaves processes behind (#53): a launcher such as `cargo run` that exited before its
/// game served may have left the game running in its process group.
struct Starting(Option<std::process::Child>);

impl Starting {
    /// Gives up ownership: the game serves, and outlives the command that started it.
    fn serving(&mut self) {
        self.0 = None;
    }

    /// The exit status of the launched process, once it has exited.
    fn ended(&mut self) -> Option<std::process::ExitStatus> {
        self.0.as_mut().and_then(|child| child.try_wait().ok().flatten())
    }
}

impl Drop for Starting {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0 { kill_tree(child); }
    }
}

/// Windows' `CREATE_NEW_PROCESS_GROUP` process creation flag.
#[cfg(windows)]
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

/// Ends `child` and every process it started. A game started as `cargo run` is cargo's
/// child, so ending only `child` would leave the game running. On Unix the process group
/// outlives its leader, so this ends the game even after `child` exited. Windows'
/// `taskkill /T` finds the tree through `child`, so there a game whose launcher already
/// exited keeps running.
fn kill_tree(child: &mut std::process::Child) {
    // `start` made the child lead a process group of its own, which its children join.
    #[cfg(unix)]
    if let Ok(group) = i32::try_from(child.id()) {
        // SAFETY: `kill` reads its two integer arguments only.
        unsafe { libc::kill(-group, libc::SIGKILL) };
    }
    #[cfg(windows)]
    Command::new("taskkill").args(["/T", "/F", "/PID", &child.id().to_string()]).stdout(Stdio::null()).stderr(Stdio::null()).status().ok();
    child.kill().ok();
    child.wait().ok();
}

/// The session the game in `dir` announced.
fn read_session(dir: &Path) -> Result<Session, String> {
    let path = dir.join(SESSION_FILE);
    let text = std::fs::read_to_string(&path).map_err(|_| format!("no game serves {}; start one with `birdwatch start -- <command>`", dir.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{} is not a session: {e}", path.display()))
}

/// Sends `request` to the game `session` announced in `dir` and reads its response. A
/// request can step for a long time, so the read waits as long as it takes; a game that
/// hangs ends itself through its watchdog, which closes the connection.
fn ask(dir: &Path, session: &Session, request: &Request) -> Result<Response, String> {
    let mut stream = TcpStream::connect(&session.address).map_err(|e| format!("the game at {} is gone: {e}", session.address))?;
    let mut line = serde_json::to_string(request).map_err(|e| e.to_string())?;
    line.push('\n');
    stream.write_all(line.as_bytes()).map_err(|e| format!("the game is gone: {e}"))?;
    let mut answer = String::new();
    BufReader::new(&stream).read_line(&mut answer).map_err(|e| format!("the game is gone: {e}"))?;
    if answer.is_empty() { return Err(format!("the game went away without answering; see {}", dir.join("app.log").display())); }
    serde_json::from_str(&answer).map_err(|e| format!("not a response: {e}"))
}

/// Waits up to `timeout` for the game `session` announced in `dir`, which answered a stop
/// asked at `asked`, to finish. A game removes its session file once its report is
/// written, so a `start` right after finds the session free. Fails when the game is
/// still finishing after `timeout`, such as while it writes a long recording, when it
/// ended without removing the file, as when it crashed, and when it finished without
/// writing `report.json`. The game is left to finish either way: ending it would lose the
/// files it is writing.
fn wait_until_gone(dir: &Path, session: &Session, timeout: Duration, asked: std::time::SystemTime) -> Result<(), String> {
    let file = dir.join(SESSION_FILE);
    // A game started in the session meanwhile replaces the file, which then names another
    // game, and this one is gone.
    let announced = || read_session(dir).is_ok_and(|now| now.address == session.address && now.pid == session.pid);
    let started = Instant::now();
    let (mut probed, mut probe_every) = (Instant::now(), Duration::from_secs(2));
    while announced() {
        if started.elapsed() > timeout {
            return Err(format!("the game answered stop but was still finishing after {}s; it finishes on its own and removes {} when its report is written", timeout.as_secs(), file.display()));
        }
        // A stopping game keeps its listener until it has removed the file, so only a
        // refused connection means it died. The game accepts none of these connections,
        // so the checks back off, to stay far below its listener's backlog of 128.
        if probed.elapsed() > probe_every {
            (probed, probe_every) = (Instant::now(), (probe_every * 2).min(Duration::from_secs(60)));
            let refused = session.address.parse().is_ok_and(|address| TcpStream::connect_timeout(&address, Duration::from_secs(1)).is_err_and(|e| e.kind() == std::io::ErrorKind::ConnectionRefused));
            if refused && announced() {
                std::fs::remove_file(&file).ok();
                return Err(format!("the game ended before it finished stopping, so its report may be missing; see {}", dir.join("app.log").display()));
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    // File systems keep modification times as coarse as 2 s, so a report written just
    // after the stop may read as slightly older.
    let since = asked.checked_sub(Duration::from_secs(2)).unwrap_or(asked);
    let report = dir.join("report.json");
    let written = std::fs::metadata(&report).ok().filter(std::fs::Metadata::is_file).and_then(|meta| meta.modified().ok()).is_some_and(|modified| modified >= since);
    if !written { return Err(format!("the game stopped without writing {}; see {}", report.display(), dir.join("app.log").display())); }
    Ok(())
}

/// Why the game a session announced cannot be driven by this command line.
fn mismatch(session: &Session) -> String {
    format!(
        "the game at {} speaks birdwatch protocol {}, and this birdwatch speaks {PROTOCOL}; install the birdwatch release that matches the game's bevy_birdwatch, or stop the game with `birdwatch stop`",
        session.address, session.protocol
    )
}

/// Prints `response` as short lines, its error to `err`, or as one JSON line.
fn print(response: &Response, p: &mut Printer) {
    if p.json {
        writeln!(p.out, "{}", serde_json::to_string(response).unwrap_or_default()).ok();
        return;
    }
    if let Some(error) = &response.error { writeln!(p.err, "error: {error}").ok(); }
    for warning in &response.warnings { writeln!(p.err, "warning: {warning}").ok(); }
    writeln!(p.out, "frame {}", response.frame).ok();
    if let Some(steps) = response.steps { writeln!(p.out, "waited {steps} frames").ok(); }
    for change in &response.changes { writeln!(p.out, "probe {} = {} (frame {})", change.probe, change.value, change.frame).ok(); }
    for (probe, value) in response.probes.iter().flatten() { writeln!(p.out, "{probe} = {value}").ok(); }
    for node in response.ui.iter().flatten() {
        let mut line = "  ".repeat(node.depth);
        if let Some(id) = &node.id { line.push_str(&format!("id:{id} ")); }
        if let Some(name) = &node.name { line.push_str(&format!("name:{name:?} ")); }
        if let Some(text) = &node.text { line.push_str(&format!("text:{text:?} ")); }
        let [x, y, width, height] = node.rect;
        line.push_str(&format!("@ {x:.0},{y:.0} {width:.0}x{height:.0}"));
        writeln!(p.out, "{line}").ok();
    }
    for file in &response.files { writeln!(p.out, "file {file}").ok(); }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pins the selector text form: kinds, quoted values, nth, and nested scopes, with
    /// text that reads ` in ` kept whole unless a kind prefix follows.
    #[test]
    fn selectors_parse_from_their_text_form() {
        let text = |value: &str| Selector { by: By::Text(value.into()), within: None, nth: None };
        assert_eq!(parse_selector("text:PLAY").unwrap(), text("PLAY"));
        assert_eq!(parse_selector("text:\"Log in now\"").unwrap(), text("Log in now"));
        assert_eq!(parse_selector("text:Log in now").unwrap(), text("Log in now"));
        assert_eq!(parse_selector("id:row nth:2").unwrap(), Selector { by: By::Id("row".into()), within: None, nth: Some(2) });
        let nested = parse_selector("text:OK in id:dialog in name:Root").unwrap();
        assert_eq!(nested.by, By::Text("OK".into()));
        let dialog = nested.within.unwrap();
        assert_eq!(dialog.by, By::Id("dialog".into()));
        assert_eq!(dialog.within.unwrap().by, By::Name("Root".into()));
        assert!(parse_selector("button:OK").is_err());
    }

    /// Pins script lines splitting as a shell splits them.
    #[test]
    fn script_lines_split_into_words() {
        assert_eq!(words("click 'text:OK in id:dialog'").unwrap(), ["click", "text:OK in id:dialog"]);
        assert_eq!(words("click \"text:\\\"Log in\\\"\"").unwrap(), ["click", "text:\"Log in\""]);
        assert_eq!(words("  key  D --frames 3 ").unwrap(), ["key", "D", "--frames", "3"]);
        assert!(words("click 'text:OK").is_err());
    }

    /// Pins the comments and escapes of #52, as a POSIX shell reads them: a `#` that
    /// starts a word ends the line, a `#` inside a word or in quotes is kept, a backslash
    /// keeps the next character, and `''` is an empty word.
    #[test]
    fn script_lines_take_comments_and_escapes_as_a_shell_does() {
        assert_eq!(words("step 1 # comment").unwrap(), ["step", "1"]);
        assert_eq!(words("# only a comment").unwrap(), Vec::<String>::new());
        assert_eq!(words("wait text:PLAY                               # the button").unwrap(), ["wait", "text:PLAY"]);
        assert_eq!(words("type C#").unwrap(), ["type", "C#"]);
        assert_eq!(words("type '# not a comment' \"#2\"").unwrap(), ["type", "# not a comment", "#2"]);
        assert_eq!(words(r"type \#1 two\ words").unwrap(), ["type", "#1", "two words"]);
        assert_eq!(words(r#"type a\"b \\"#).unwrap(), ["type", "a\"b", "\\"]);
        assert_eq!(words("type '' x").unwrap(), ["type", "", "x"]);
        assert_eq!(words("click text:'OK now'").unwrap(), ["click", "text:OK now"]);
        assert!(words(r"type trailing\").is_err());
        assert_eq!(words(r"type space\ ").unwrap(), ["type", "space "], "an escaped trailing space is kept");
    }

    /// Pins quoted selector values of #52: ` nth:` and ` in ` inside the quotes are part
    /// of the value, escaped quotes stay in it, and a `"` that does not open a value is an
    /// ordinary character.
    #[test]
    fn quoted_selector_values_keep_their_delimiters() {
        let text = |value: &str| Selector { by: By::Text(value.into()), within: None, nth: None };
        assert_eq!(parse_selector("text:\"chapter nth:2\"").unwrap(), text("chapter nth:2"));
        assert_eq!(parse_selector("text:\"Log in id:x\"").unwrap(), text("Log in id:x"));
        assert_eq!(parse_selector(r#"text:"say \"hi\"""#).unwrap(), text("say \"hi\""));
        let nested = parse_selector("text:\"Row nth:2\" nth:1 in id:\"list in id:a\"").unwrap();
        assert_eq!((nested.by, nested.nth), (By::Text("Row nth:2".into()), Some(1)));
        assert_eq!(nested.within.unwrap().by, By::Id("list in id:a".into()));
        let log = parse_selector("text:Log:\" in id:dialog").unwrap();
        assert_eq!((log.by, log.within.unwrap().by), (By::Text("Log:\"".into()), By::Id("dialog".into())));
        let tv = parse_selector("text:5\" screen in id:tv").unwrap();
        assert_eq!((tv.by, tv.within.unwrap().by), (By::Text("5\" screen".into()), By::Id("tv".into())));
        assert!(parse_selector("text:\"unclosed").is_err());
        assert!(parse_selector("text:\"closed\" early").is_err());
    }

    /// Pins `--version`, which a game's docs use to check that the installed command line
    /// matches its bevy_birdwatch release: it prints the crate's version and exits 0.
    #[test]
    fn the_version_flag_prints_the_release() {
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = run(["birdwatch".to_string(), "--version".to_string()], &mut out, &mut err);
        assert_eq!((code, String::from_utf8(out).unwrap().trim()), (OK, format!("birdwatch {}", env!("CARGO_PKG_VERSION")).as_str()));
    }

    /// Pins targets: `X,Y` is a position, anything else a selector.
    #[test]
    fn targets_are_positions_or_selectors() {
        assert_eq!(parse_target("640, 360").unwrap(), Target::Position { x: 640.0, y: 360.0 });
        assert!(matches!(parse_target("id:play").unwrap(), Target::Selector(_)));
    }

    /// Pins that a position's coordinates are finite: `NaN`, `inf` and `-inf` parse as
    /// floats, and a target holding one is refused, naming the target.
    #[test]
    fn targets_refuse_coordinates_that_are_not_finite() {
        for wrong in ["NaN,100", "100,NaN", "inf,1", "1,-inf"] {
            let error = parse_target(wrong).unwrap_err();
            assert!(error.contains(&format!("{wrong:?}")) && error.contains("finite"), "{wrong}: {error}");
        }
    }

    /// Pins the crop text forms of #74: `X,Y,WIDTHxHEIGHT` is a region, `WIDTHxHEIGHT`
    /// the centre, and a crop with no pixel or a malformed one is refused.
    #[test]
    fn crops_parse_from_their_text_form() {
        assert_eq!(parse_crop("310,495,100x170").unwrap(), Crop::Region([310, 495, 100, 170]));
        assert_eq!(parse_crop("640x360").unwrap(), Crop::Centre([640, 360]));
        for wrong in ["310,495", "310,495,100", "1,2,3,4x5", "-1,0,4x4", "0x10", "1,1,4x0", "axb"] {
            assert!(parse_crop(wrong).is_err(), "{wrong}");
        }
    }

    /// Pins the review findings on #74's `diff`: shots with dots in their names still get
    /// a marked image named after both, and a diff of two absolute paths works with a
    /// session folder that does not exist yet.
    #[test]
    fn diff_marks_dotted_names_into_a_new_session_folder() {
        let root = std::env::temp_dir().join(format!("birdwatch-diff-unit-{}", std::process::id()));
        std::fs::remove_dir_all(&root).ok();
        std::fs::create_dir_all(&root).unwrap();
        let (a, b) = (root.join("before.v1.png"), root.join("after.png"));
        birdwatch_diff::RgbaImage::from_pixel(4, 4, birdwatch_diff::image::Rgba([0, 0, 0, 255])).save(&a).unwrap();
        birdwatch_diff::RgbaImage::from_pixel(4, 4, birdwatch_diff::image::Rgba([9, 0, 0, 255])).save(&b).unwrap();
        let dir = root.join("sessions").join("default");
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let mut p = Printer { out: &mut out, err: &mut err, json: false };
        let code = diff(&dir, a.to_str().unwrap(), b.to_str().unwrap(), 0, None, &mut p);
        let (out, err) = (String::from_utf8(out).unwrap(), String::from_utf8(err).unwrap());
        assert_eq!(code, FAILED, "{out}{err}");
        assert!(out.starts_with("16 pixels differ in 0,0,4x4\n"), "{out}{err}");
        assert!(dir.join("diff-before.v1-after.png").exists(), "{out}{err}");
        std::fs::remove_dir_all(&root).ok();
    }

    /// Pins how `diff` names files: as shots are named in the session folder, a name with
    /// an extension keeping it.
    #[test]
    fn diff_names_files_as_shots_are_named() {
        let dir = Path::new("/s");
        assert_eq!(png_path(dir, "before"), Path::new("/s/before.png"));
        assert_eq!(png_path(dir, "before.jpg"), Path::new("/s/before.jpg"));
        assert_eq!(png_path(dir, "/elsewhere/a.png"), Path::new("/elsewhere/a.png"));
    }
}
