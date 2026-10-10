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
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use birdwatch_protocol::{By, MouseButton, Request, Response, Selector, Session, Target, PROTOCOL, SESSION_DIR_VAR, SESSION_FILE};
use clap::{Parser, Subcommand};

/// The exit code of a command that did what it asked.
pub const OK: u8 = 0;
/// The exit code of a command the game refused or that failed, or a command line that did
/// not parse.
pub const FAILED: u8 = 2;
/// The exit code when no game serves the session, or the game went away mid-command, as
/// when its watchdog ended a hung step.
pub const GONE: u8 = 3;

#[derive(Parser)]
#[command(name = "birdwatch", about = "Drive a Bevy game served with bevy_birdwatch, one command per call")]
struct Cli {
    /// The session to act on, so several games can be served at once.
    #[arg(long, global = true, default_value = "default")]
    session: String,
    /// The folder sessions live in.
    #[arg(long, global = true, default_value = "target/birdwatch/sessions")]
    sessions: PathBuf,
    /// Print every line as a JSON object on stdout: the game's answer as the protocol's
    /// schema describes it, and errors as `{"error": ...}`.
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
        /// The command that runs the game, after `--`.
        #[arg(last = true, required = true)]
        command: Vec<String>,
    },
    /// End the game, which writes its report into the session folder.
    Stop,
    /// Advance the game some frames.
    Step {
        /// How many frames.
        frames: u32,
    },
    /// Step until a probe reads a value, given as `PROBE=VALUE`, or until a selector
    /// matches, such as a button a click needs.
    Wait {
        /// The probe and the value to wait for, such as `screen=Menu`, or a selector, such
        /// as `text:PLAY`.
        condition: String,
        /// How many frames to step before failing.
        #[arg(long, default_value_t = 600)]
        max: u32,
    },
    /// Print every probe's value now.
    Probes,
    /// Save a shot of the current frame as `NAME.png` in the session folder.
    Shot {
        /// The file name.
        name: String,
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
    /// Print the visible UI as a tree of test ids, names, and text, with where each shows.
    Ui,
    /// Take COUNT shots EVERY frames apart and tile them into NAME.png.
    Burst {
        /// The file name.
        name: String,
        /// Frames between shots.
        every: u32,
        /// How many shots, at least one.
        count: std::num::NonZeroU32,
        /// Keep only each shot's centre, as `WIDTHxHEIGHT`.
        #[arg(long)]
        crop: Option<String>,
    },
    /// Record every frame stepped from now on as NAME, or `record stop` to write it.
    Record {
        /// The recording's name, or `stop`.
        name: String,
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
        /// The command that runs the game, after `--`.
        #[arg(last = true)]
        command: Vec<String>,
    },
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
    let request = match cli.command {
        Commands::Start { timeout, command } => return start(&dir, &command, Duration::from_secs(timeout), p),
        Commands::Run { script, timeout, command } => return run_script(&cli.sessions, &cli.session, &dir, &script, &command, Duration::from_secs(timeout), p),
        Commands::Stop => Request::Stop,
        Commands::Step { frames } => Request::Step { frames },
        Commands::Wait { condition, max } if SELECTOR_KINDS.iter().any(|kind| condition.starts_with(kind)) => match parse_selector(&condition) {
            Ok(target) => Request::WaitFor { target, max_frames: max },
            Err(why) => return p.fail(FAILED, &why),
        },
        Commands::Wait { condition, max } => match condition.split_once('=') {
            Some((probe, value)) => Request::Wait { probe: probe.to_string(), value: value.to_string(), max_frames: max },
            None => return p.fail(FAILED, &format!("a wait is PROBE=VALUE or a selector, not {condition:?}")),
        },
        Commands::Probes => Request::Probes,
        Commands::Shot { name } => Request::Shot { name },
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
        Commands::Burst { name, every, count, crop } => {
            let crop = match crop.as_deref().map(parse_size).transpose() {
                Ok(crop) => crop,
                Err(why) => return p.fail(FAILED, &why),
            };
            Request::Burst { name, every, count, crop }
        }
        Commands::Record { name } if name == "stop" => Request::RecordStop,
        Commands::Record { name } => Request::Record { name },
    };
    let stopping = request == Request::Stop;
    // A stop is understood by every version, so a mismatched game can still be ended.
    if !stopping && let Ok(session) = read_session(&dir) && session.protocol != PROTOCOL {
        return p.fail(FAILED, &mismatch(&session));
    }
    let response = match ask(&dir, &request) {
        Ok(response) => response,
        Err(why) => return p.fail(GONE, &why),
    };
    if stopping { wait_until_gone(&dir); }
    print(&response, p);
    if response.error.is_some() { FAILED } else { OK }
}

/// Runs the script at `path` against the session `session` in `sessions`, whose folder is
/// `dir`, starting the game with `command` first and stopping it after when `command` is
/// not empty. Each line prints as `> LINE` before its output, or as `{"line": N,
/// "command": LINE}` under `--json`.
fn run_script(sessions: &Path, session: &str, dir: &Path, path: &Path, command: &[String], timeout: Duration, p: &mut Printer) -> u8 {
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
        let code = start(dir, command, timeout, p);
        if code != OK { return code; }
    }
    let mut code = OK;
    for (number, line) in script.lines().enumerate().map(|(index, line)| (index + 1, line.trim())) {
        if line.is_empty() || line.starts_with('#') { continue; }
        if json {
            writeln!(p.out, "{}", serde_json::json!({ "line": number, "command": line })).ok();
        } else {
            writeln!(p.out, "> {line}").ok();
        }
        let parsed = words(line).and_then(|words| Cli::try_parse_from(globals(json).into_iter().chain(words)).map_err(|e| e.to_string()));
        code = match parsed {
            Ok(Cli { command: Commands::Run { .. } | Commands::Start { .. }, .. }) => p.fail(FAILED, "a script cannot start a game or run another script"),
            Ok(cli) => execute(cli, p),
            Err(why) => p.fail(FAILED, why.trim_end()),
        };
        if code != OK {
            p.fail(code, &format!("{}:{number} failed", path.display()));
            break;
        }
    }
    if started && let Ok(cli) = Cli::try_parse_from(globals(false).into_iter().chain(["stop".to_string()])) {
        // A failed script still stops the game it started, and keeps its own code.
        let stopped = execute(cli, p);
        if code == OK { code = stopped; }
    }
    code
}

/// The words of a script line as a shell splits them: whitespace separates words, single
/// quotes keep everything literally, and double quotes keep everything but `\"` and `\\`.
fn words(line: &str) -> Result<Vec<String>, String> {
    let (mut words, mut word, mut in_word) = (Vec::new(), String::new(), false);
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            c if c.is_whitespace() => {
                if in_word { words.push(std::mem::take(&mut word)); in_word = false; }
            }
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

/// The target `text` names: a position `X,Y` in pixels of a shot, or a selector.
fn parse_target(text: &str) -> Result<Target, String> {
    if let Some((x, y)) = text.split_once(',')
        && let (Ok(x), Ok(y)) = (x.trim().parse(), y.trim().parse())
    {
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
/// stays whole.
fn parse_selector(text: &str) -> Result<Selector, String> {
    let (own, within) = match SELECTOR_KINDS.iter().filter_map(|kind| text.find(&format!(" in {kind}"))).min() {
        Some(at) => (&text[..at], Some(Box::new(parse_selector(&text[at + 4..])?))),
        None => (text, None),
    };
    let (own, nth) = match own.rsplit_once(" nth:") {
        Some((own, index)) => (own, Some(index.trim().parse().map_err(|_| format!("nth takes a number, not {index:?}"))?)),
        None => (own, None),
    };
    let (kind, value) = own.split_once(':').ok_or_else(|| format!("a selector is id:ID, name:NAME, or text:TEXT, not {own:?}"))?;
    let value = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')).unwrap_or(value).to_string();
    let by = match kind {
        "id" => By::Id(value),
        "name" => By::Name(value),
        "text" => By::Text(value),
        other => return Err(format!("a selector is id:, name:, or text:, not {other}:")),
    };
    Ok(Selector { by, within, nth })
}

/// The size `WIDTHxHEIGHT` names, as `[width, height]`.
fn parse_size(text: &str) -> Result<[u32; 2], String> {
    let (width, height) = text.split_once('x').ok_or_else(|| format!("a size is WIDTHxHEIGHT, not {text:?}"))?;
    match (width.parse(), height.parse()) {
        (Ok(width), Ok(height)) => Ok([width, height]),
        _ => Err(format!("a size is WIDTHxHEIGHT in whole pixels, not {text:?}")),
    }
}

/// Starts `command` as the game of the session in `dir`, its output in `app.log` there,
/// and waits up to `timeout` for it to announce itself.
fn start(dir: &Path, command: &[String], timeout: Duration, p: &mut Printer) -> u8 {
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
    // The game outlives this command, so a Ctrl-C in the terminal that started it does not
    // reach the game through the terminal's process group. Its own group also holds every
    // process it starts, which `kill_tree` relies on.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut game, 0);
    // Windows disables Ctrl-C for a new process group's processes.
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut game, CREATE_NEW_PROCESS_GROUP);
    let mut child = match game.spawn() {
        Ok(child) => child,
        Err(e) => return p.fail(FAILED, &format!("cannot run {:?}: {e}", command[0])),
    };
    let started = Instant::now();
    loop {
        if let Ok(session) = read_session(dir) {
            if session.protocol != PROTOCOL { return p.fail(FAILED, &mismatch(&session)); }
            if p.json {
                writeln!(p.out, "{}", serde_json::json!({ "session": dir, "address": session.address, "pid": session.pid, "log": log_path })).ok();
            } else {
                writeln!(p.out, "serving {} at {}, pid {}", dir.display(), session.address, session.pid).ok();
                writeln!(p.out, "log {}", log_path.display()).ok();
            }
            return OK;
        }
        if let Ok(Some(status)) = child.try_wait() {
            return p.fail(FAILED, &format!("the game ended with {status} before it served; see {}", log_path.display()));
        }
        if started.elapsed() > timeout {
            kill_tree(&mut child);
            return p.fail(FAILED, &format!("the game did not serve within {}s; see {}", timeout.as_secs(), log_path.display()));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Windows' `CREATE_NEW_PROCESS_GROUP` process creation flag.
#[cfg(windows)]
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

/// Ends `child` and every process it started. A game started as `cargo run` is cargo's
/// child, so ending only `child` would leave the game running.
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

/// Sends `request` to the game in `dir` and reads its response. A request can step for a
/// long time, so the read waits as long as it takes; a game that hangs ends itself
/// through its watchdog, which closes the connection.
fn ask(dir: &Path, request: &Request) -> Result<Response, String> {
    let session = read_session(dir)?;
    let mut stream = TcpStream::connect(&session.address).map_err(|e| format!("the game at {} is gone: {e}", session.address))?;
    let mut line = serde_json::to_string(request).map_err(|e| e.to_string())?;
    line.push('\n');
    stream.write_all(line.as_bytes()).map_err(|e| format!("the game is gone: {e}"))?;
    let mut answer = String::new();
    BufReader::new(&stream).read_line(&mut answer).map_err(|e| format!("the game is gone: {e}"))?;
    if answer.is_empty() { return Err(format!("the game went away without answering; see {}", dir.join("app.log").display())); }
    serde_json::from_str(&answer).map_err(|e| format!("not a response: {e}"))
}

/// Waits a little for a stopping game to finish, which it shows by removing its session
/// file, so a `start` right after a `stop` finds the session free.
fn wait_until_gone(dir: &Path) {
    let started = Instant::now();
    while dir.join(SESSION_FILE).exists() && started.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Why the game a session announced cannot be driven by this command line.
fn mismatch(session: &Session) -> String {
    format!(
        "the game at {} speaks birdwatch protocol {}, and this birdwatch speaks {PROTOCOL}; install the birdwatch-cli release that matches the game's bevy_birdwatch, or stop the game with `birdwatch stop`",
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

    /// Pins targets: `X,Y` is a position, anything else a selector.
    #[test]
    fn targets_are_positions_or_selectors() {
        assert_eq!(parse_target("640, 360").unwrap(), Target::Position { x: 640.0, y: 360.0 });
        assert!(matches!(parse_target("id:play").unwrap(), Target::Selector(_)));
        assert_eq!(parse_size("640x360").unwrap(), [640, 360]);
    }
}
