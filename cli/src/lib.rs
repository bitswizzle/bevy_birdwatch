//! The `birdwatch` command line: drives a game served with `bevy_birdwatch::serve`, one
//! command per call, so an agent explores it through single shell commands.
//!
//! `birdwatch start -- <command>` runs the game's command in the background and returns
//! once it serves. Each later command connects to it, sends one request, and prints the
//! answer as short lines, or as JSON with `--json`. The exit code is [`OK`], [`FAILED`],
//! or [`GONE`], as the capture framework birdwatch replaces used them.

use std::{
    io::{BufRead, BufReader, Write},
    net::TcpStream,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use birdwatch_protocol::{Request, Response, Session, SESSION_DIR_VAR, SESSION_FILE};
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
    /// Print the game's answer as JSON, one object per line, as the protocol's schema
    /// describes it.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Run a game command in the background and wait until it serves, compiling included.
    /// The game must call `bevy_birdwatch::serve` when it sees `--birdwatch`, which the
    /// command must pass.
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
    /// Step until a probe reads a value, given as `PROBE=VALUE`.
    Wait {
        /// The probe and the value to wait for, such as `screen=Menu`.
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
}

/// Runs the command line `args`, the program name first, writing what it prints to `out`,
/// and returns the exit code.
pub fn run(args: impl IntoIterator<Item = String>, out: &mut dyn Write) -> u8 {
    let cli = match Cli::try_parse_from(args) {
        Ok(cli) => cli,
        Err(e) => {
            writeln!(out, "{e}").ok();
            return if e.use_stderr() { FAILED } else { OK };
        }
    };
    let dir = match std::path::absolute(cli.sessions.join(&cli.session)) {
        Ok(dir) => dir,
        Err(e) => return fail(out, FAILED, &format!("cannot find the session folder: {e}")),
    };
    let request = match cli.command {
        Commands::Start { timeout, command } => return start(&dir, &command, Duration::from_secs(timeout), out),
        Commands::Stop => Request::Stop,
        Commands::Step { frames } => Request::Step { frames },
        Commands::Wait { condition, max } => match condition.split_once('=') {
            Some((probe, value)) => Request::Wait { probe: probe.to_string(), value: value.to_string(), max_frames: max },
            None => return fail(out, FAILED, &format!("a wait is PROBE=VALUE, not {condition:?}")),
        },
        Commands::Probes => Request::Probes,
        Commands::Shot { name } => Request::Shot { name },
    };
    let stopping = request == Request::Stop;
    let response = match ask(&dir, &request) {
        Ok(response) => response,
        Err(why) => return fail(out, GONE, &why),
    };
    if stopping { wait_until_gone(&dir); }
    print(&response, cli.json, out);
    if response.error.is_some() { FAILED } else { OK }
}

/// Prints `why` and returns `code`.
fn fail(out: &mut dyn Write, code: u8, why: &str) -> u8 {
    writeln!(out, "error: {why}").ok();
    code
}

/// Starts `command` as the game of the session in `dir`, its output in `app.log` there,
/// and waits up to `timeout` for it to announce itself.
fn start(dir: &Path, command: &[String], timeout: Duration, out: &mut dyn Write) -> u8 {
    if let Ok(session) = read_session(dir)
        && TcpStream::connect(&session.address).is_ok()
    {
        return fail(out, FAILED, &format!("the session already serves a game at {}, pid {}; stop it first", session.address, session.pid));
    }
    if let Err(e) = std::fs::create_dir_all(dir) { return fail(out, FAILED, &format!("cannot create {}: {e}", dir.display())); }
    // A file left by a game that died without stopping would announce a dead address.
    std::fs::remove_file(dir.join(SESSION_FILE)).ok();
    let log_path = dir.join("app.log");
    let log = match std::fs::File::create(&log_path) {
        Ok(log) => log,
        Err(e) => return fail(out, FAILED, &format!("cannot create {}: {e}", log_path.display())),
    };
    let Ok(log_too) = log.try_clone() else { return fail(out, FAILED, "cannot share the log between stdout and stderr") };
    let mut game = Command::new(&command[0]);
    game.args(&command[1..]).env(SESSION_DIR_VAR, dir).stdin(Stdio::null()).stdout(log).stderr(log_too);
    // The game outlives this command, so a Ctrl-C in the terminal that started it does not
    // reach the game through the terminal's process group.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut game, 0);
    let mut child = match game.spawn() {
        Ok(child) => child,
        Err(e) => return fail(out, FAILED, &format!("cannot run {:?}: {e}", command[0])),
    };
    let started = Instant::now();
    loop {
        if let Ok(session) = read_session(dir) {
            writeln!(out, "serving {} at {}, pid {}", dir.display(), session.address, session.pid).ok();
            writeln!(out, "log {}", log_path.display()).ok();
            return OK;
        }
        if let Ok(Some(status)) = child.try_wait() {
            return fail(out, FAILED, &format!("the game ended with {status} before it served; see {}", log_path.display()));
        }
        if started.elapsed() > timeout {
            child.kill().ok();
            return fail(out, FAILED, &format!("the game did not serve within {}s; see {}", timeout.as_secs(), log_path.display()));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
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

/// Prints `response` as short lines, or as one JSON line.
fn print(response: &Response, json: bool, out: &mut dyn Write) {
    if json {
        writeln!(out, "{}", serde_json::to_string(response).unwrap_or_default()).ok();
        return;
    }
    if let Some(error) = &response.error { writeln!(out, "error: {error}").ok(); }
    writeln!(out, "frame {}", response.frame).ok();
    if let Some(steps) = response.steps { writeln!(out, "waited {steps} frames").ok(); }
    for change in &response.changes { writeln!(out, "probe {} = {} (frame {})", change.probe, change.value, change.frame).ok(); }
    for (probe, value) in response.probes.iter().flatten() { writeln!(out, "{probe} = {value}").ok(); }
    for file in &response.files { writeln!(out, "file {file}").ok(); }
}
