//! The `birdwatch` command line driving the meadow binary it starts, which serves itself
//! because `birdwatch start` started it (#8),
//! through the command line's own entry point, as an agent's shell would run it.

use std::path::{Path, PathBuf};

use birdwatch_cli::{run, FAILED, GONE, OK};

/// Runs `birdwatch` with `args` against sessions in `sessions`, returning the exit code
/// and what it printed.
fn birdwatch(sessions: &Path, args: &[&str]) -> (u8, String) {
    let mut out = Vec::new();
    let argv = ["birdwatch", "--sessions", sessions.to_str().unwrap()].into_iter().chain(args.iter().copied()).map(String::from);
    let code = run(argv, &mut out);
    (code, String::from_utf8(out).unwrap())
}

/// A sessions folder of this test's own.
fn sessions(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("birdwatch-cli-{name}-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    dir
}

/// Pins the first commands of #8: start serves meadow in the background, probes reads its
/// screen, step advances it, shot saves a PNG, a wait that never holds fails with code 2
/// and the frames it stepped, and stop ends the game, which writes its report. A command
/// after that finds no game, with code 3.
#[test]
fn the_command_line_drives_a_served_game() {
    let sessions = sessions("drive");
    let (code, out) = birdwatch(&sessions, &["start", "--", env!("CARGO_BIN_EXE_meadow")]);
    assert_eq!(code, OK, "{out}");
    assert!(out.starts_with("serving "), "{out}");

    let (code, out) = birdwatch(&sessions, &["probes"]);
    assert_eq!(code, OK, "{out}");
    assert!(out.contains("screen = Menu"), "{out}");

    let (code, out) = birdwatch(&sessions, &["step", "3"]);
    assert_eq!((code, out.lines().next()), (OK, Some("frame 3")), "{out}");

    let (code, out) = birdwatch(&sessions, &["shot", "menu"]);
    assert_eq!(code, OK, "{out}");
    let shot = sessions.join("default").join("menu.png");
    assert!(out.contains(&format!("file {}", shot.display())) && shot.exists(), "{out}");

    let (code, out) = birdwatch(&sessions, &["wait", "screen=Playing", "--max", "5"]);
    assert_eq!(code, FAILED, "{out}");
    assert!(out.contains("error: ") && out.contains("frame 8"), "{out}");

    let (code, out) = birdwatch(&sessions, &["--json", "stop"]);
    assert_eq!(code, OK, "{out}");
    let response: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(response["frame"], 8);
    assert!(sessions.join("default").join("report.json").exists(), "the game wrote no report");

    let (code, out) = birdwatch(&sessions, &["step", "1"]);
    assert_eq!(code, GONE, "{out}");
}

/// Pins a start whose game never serves: it fails with code 2 and names the log.
#[test]
fn a_game_that_ends_before_serving_fails_to_start() {
    let sessions = sessions("ends");
    // Any program that exits without serving will do. Windows has no `false`, and the
    // cargo running the tests exists on every platform.
    let (code, out) = birdwatch(&sessions, &["start", "--", env!("CARGO"), "--version"]);
    assert_eq!(code, FAILED, "{out}");
    assert!(out.contains("before it served") && out.contains("app.log"), "{out}");
}

/// Pins the input and image commands of #8: `ui` lists the menu's buttons with test ids
/// and text, a click on `text:PLAY` starts a round, keys and the mouse step the game,
/// `burst` tiles shots into one file, and `record` writes a recording once stopped.
#[test]
fn the_command_line_plays_a_round() {
    let sessions = sessions("play");
    let (code, out) = birdwatch(&sessions, &["start", "--", env!("CARGO_BIN_EXE_meadow")]);
    assert_eq!(code, OK, "{out}");
    birdwatch(&sessions, &["step", "3"]);

    let (code, out) = birdwatch(&sessions, &["ui"]);
    assert_eq!(code, OK, "{out}");
    assert!(out.lines().any(|line| line.contains("id:play") && line.contains('@')), "{out}");
    assert!(out.lines().any(|line| line.contains("text:\"PLAY\"")), "{out}");

    let (code, out) = birdwatch(&sessions, &["click", "text:PLAY"]);
    assert_eq!(code, OK, "{out}");
    let (code, out) = birdwatch(&sessions, &["wait", "screen=Playing", "--max", "10"]);
    assert_eq!(code, OK, "{out}");
    let frame = |out: &str| out.lines().find_map(|line| line.strip_prefix("frame ")).and_then(|f| f.parse::<u64>().ok()).unwrap();
    let before = frame(&out);

    let (code, out) = birdwatch(&sessions, &["key", "D", "--frames", "10"]);
    assert_eq!(code, OK, "{out}");
    assert_eq!(frame(&out), before + 10, "holding a key for 10 frames steps 10: {out}");
    assert_eq!(birdwatch(&sessions, &["key", "KeyW", "--down"]).0, OK);
    assert_eq!(birdwatch(&sessions, &["key", "W", "--up"]).0, OK);
    let (code, out) = birdwatch(&sessions, &["key", "NotAKey"]);
    assert_eq!(code, FAILED, "{out}");
    assert_eq!(birdwatch(&sessions, &["mouse", "left", "--frames", "2"]).0, OK);

    let (code, out) = birdwatch(&sessions, &["burst", "walk", "2", "3", "--crop", "320x180"]);
    assert_eq!(code, OK, "{out}");
    assert!(sessions.join("default").join("walk.png").exists(), "{out}");

    assert_eq!(birdwatch(&sessions, &["record", "clip"]).0, OK);
    birdwatch(&sessions, &["step", "4"]);
    let (code, out) = birdwatch(&sessions, &["record", "stop"]);
    assert_eq!(code, OK, "{out}");
    assert!(out.contains("file ") && out.contains("clip."), "{out}");

    assert_eq!(birdwatch(&sessions, &["stop"]).0, OK);
}

/// Pins scripts (#8): `run SCRIPT -- <game>` starts meadow, runs each line as a command,
/// echoed as `> LINE`, and stops the game at the end, which leaves its report.
#[test]
fn a_script_plays_a_round() {
    let sessions = sessions("script");
    std::fs::create_dir_all(&sessions).unwrap();
    let script = sessions.join("round.bw");
    std::fs::write(&script, "# A round of meadow.\nwait screen=Menu --max 5\n# The menu builds its buttons a frame or more after the screen switches.\nwait text:PLAY --max 10\nclick 'text:PLAY'\nwait screen=Playing --max 10\n\nkey D --frames 5\nshot round\n").unwrap();
    let (code, out) = birdwatch(&sessions, &["run", script.to_str().unwrap(), "--", env!("CARGO_BIN_EXE_meadow")]);
    assert_eq!(code, OK, "{out}");
    assert!(out.contains("> click 'text:PLAY'") && out.contains("> shot round"), "{out}");
    let folder = sessions.join("default");
    assert!(folder.join("round.png").exists() && folder.join("report.json").exists(), "{out}");
    assert!(!folder.join("session.json").exists(), "the script left the game running");
}

/// Pins a failing script: it stops at the failing line with that command's code, names
/// the line, and still stops the game it started.
#[test]
fn a_failing_script_names_its_line_and_stops_the_game() {
    let sessions = sessions("failing");
    std::fs::create_dir_all(&sessions).unwrap();
    let script = sessions.join("broken.bw");
    std::fs::write(&script, "step 2\nclick text:NOWHERE\nstep 2\n").unwrap();
    let (code, out) = birdwatch(&sessions, &["run", script.to_str().unwrap(), "--", env!("CARGO_BIN_EXE_meadow")]);
    assert_eq!(code, FAILED, "{out}");
    assert!(out.contains(&format!("{}:2 failed", script.display())), "{out}");
    assert_eq!(out.matches("> step 2").count(), 1, "the line after the failure ran: {out}");
    assert!(!sessions.join("default").join("session.json").exists(), "the failed script left the game running");
}
