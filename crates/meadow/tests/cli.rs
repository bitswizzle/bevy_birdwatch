//! The `birdwatch` command line driving the meadow binary it starts, which serves itself
//! because `birdwatch start` started it (#8),
//! through the command line's own entry point, as an agent's shell would run it.

#[path = "common/cli.rs"]
mod cli;

use birdwatch::{FAILED, GONE, OK};
use cli::{birdwatch, sessions};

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
    assert!(out.contains("error: screen=Playing did not hold within 5 frames") && out.contains("frame 8"), "{out}");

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

/// Pins #74's commands: `shot` and `burst` crop a region and enlarge it, a region past
/// the shot fails, and `diff` finds nothing between two shots of one frame, exiting 0,
/// and a box and count once the player walked, exiting 2 with a marked image. Its
/// tolerance reaches the comparison, and shots of two sizes fail with both.
#[test]
fn the_command_line_crops_and_compares_shots() {
    let sessions = sessions("crop");
    let (code, out) = birdwatch(&sessions, &["start", "--", env!("CARGO_BIN_EXE_meadow")]);
    assert_eq!(code, OK, "{out}");
    assert_eq!(birdwatch(&sessions, &["wait", "text:PLAY", "--max", "10"]).0, OK);
    assert_eq!(birdwatch(&sessions, &["click", "text:PLAY"]).0, OK);
    assert_eq!(birdwatch(&sessions, &["wait", "screen=Playing", "--max", "10"]).0, OK);
    birdwatch(&sessions, &["step", "30"]);
    let folder = sessions.join("default");
    let open = |name: &str| image::open(folder.join(name)).unwrap().to_rgba8();

    assert_eq!(birdwatch(&sessions, &["shot", "before"]).0, OK);
    let (code, out) = birdwatch(&sessions, &["shot", "door", "--crop", "310,495,100x170", "--scale", "3"]);
    assert_eq!(code, OK, "{out}");
    let (whole, door) = (open("before.png"), open("door.png"));
    assert_eq!(door.dimensions(), (300, 510));
    assert!(door.enumerate_pixels().all(|(x, y, pixel)| pixel == whole.get_pixel(310 + x / 3, 495 + y / 3)), "the crop is not the region, every pixel a 3x3 block");

    let (code, out) = birdwatch(&sessions, &["burst", "open", "5", "6", "--crop", "310,495,100x170", "--scale", "3"]);
    assert_eq!(code, OK, "{out}");
    assert_eq!(open("open.png").dimensions(), (932, 1044), "six 300x510 tiles, 3 by 2, with 8-pixel gutters");

    let (code, out) = birdwatch(&sessions, &["shot", "edge", "--crop", "1200,0,100x100"]);
    assert_eq!(code, FAILED, "{out}");
    assert!(out.contains("the crop 1200,0,100x100 reaches past the 1280x720 shot"), "{out}");

    birdwatch(&sessions, &["shot", "same"]);
    let (code, out) = birdwatch(&sessions, &["shot", "again"]);
    assert_eq!(code, OK, "{out}");
    let (code, out) = birdwatch(&sessions, &["diff", "same", "again"]);
    assert_eq!((code, out.as_str()), (OK, "no pixels differ\n"));
    assert!(!folder.join("diff-same-again.png").exists(), "a diff that found nothing wrote an image");

    birdwatch(&sessions, &["key", "D", "--frames", "10"]);
    birdwatch(&sessions, &["shot", "after"]);
    let (code, out) = birdwatch(&sessions, &["diff", "same", "after"]);
    assert_eq!(code, FAILED, "{out}");
    let marked = folder.join("diff-same-after.png");
    assert!(out.lines().next().unwrap().contains(" pixels differ in "), "{out}");
    assert!(out.contains(&format!("file {}", marked.display())) && marked.exists(), "{out}");
    let (code, out) = birdwatch(&sessions, &["--json", "diff", "same", "after.png", "--out", "walked"]);
    assert_eq!(code, FAILED, "{out}");
    let answer: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert!(answer["count"].as_u64().unwrap() > 0 && answer["bounds"].as_array().unwrap().len() == 4, "{out}");
    assert_eq!(answer["files"][0], folder.join("walked.png").display().to_string());
    assert_eq!(birdwatch(&sessions, &["diff", "same", "after", "--tolerance", "255"]).0, OK, "a tolerance of 255 matches every pixel");

    let (code, out) = birdwatch(&sessions, &["diff", "same", "door"]);
    assert_eq!(code, FAILED, "{out}");
    assert!(out.contains("1280x720 and 300x510"), "{out}");
    let (code, out) = birdwatch(&sessions, &["diff", "same", "missing"]);
    assert_eq!(code, FAILED, "{out}");
    assert!(out.contains("cannot read ") && out.contains("missing.png"), "{out}");

    assert_eq!(birdwatch(&sessions, &["stop"]).0, OK);
    // `diff` reads files only, so it works with no game served.
    assert_eq!(birdwatch(&sessions, &["diff", "same", "again"]).0, OK);

    // So do `pixel` and `measure`, which read the same pixels the PNG holds.
    let (code, out) = birdwatch(&sessions, &["pixel", "before", "320,180"]);
    let [r, g, b, a] = whole.get_pixel(320, 180).0;
    assert_eq!((code, out), (OK, format!("320,180 = {r} {g} {b} {a} (#{r:02x}{g:02x}{b:02x}{a:02x})\n")));
    let (code, out) = birdwatch(&sessions, &["--json", "measure", "before", "--crop", "310,495,100x170"]);
    assert_eq!(code, OK, "{out}");
    let measured: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!((measured["pixels"].as_u64(), measured["region"].clone()), (Some(17000), serde_json::json!([310, 495, 100, 170])), "{out}");
    let door = bevy_birdwatch::diff::measure(&image::imageops::crop_imm(&whole, 310, 495, 100, 170).to_image()).unwrap();
    assert_eq!(measured["mean"][1].as_f64(), Some(door.mean[1]), "{out}");
    let (code, out) = birdwatch(&sessions, &["measure", "before"]);
    assert!(code == OK && out.starts_with("921600 pixels in 0,0,1280x720\nmean   "), "{out}");
    assert_eq!(birdwatch(&sessions, &["pixel", "before", "1280,0"]).0, FAILED);
    assert_eq!(birdwatch(&sessions, &["measure", "before", "--crop", "1200,0,100x10"]).0, FAILED);
}

/// Pins #80 on a served game: `wait drawn` steps until a frame drew with every render
/// pipeline it needed, the second, since Bevy's own shaders reach the renderer only after
/// the first. A shot of the round then shows the pond, which the game's own shader file
/// draws.
#[test]
fn the_command_line_waits_until_drawn_and_shoots_the_pond() {
    let sessions = sessions("drawn");
    let (code, out) = birdwatch(&sessions, &["start", "--", env!("CARGO_BIN_EXE_meadow")]);
    assert_eq!(code, OK, "{out}");
    let (code, out) = birdwatch(&sessions, &["wait", "drawn", "--max", "10"]);
    assert_eq!((code, out.lines().next()), (OK, Some("frame 2")), "{out}");
    assert_eq!(birdwatch(&sessions, &["wait", "text:PLAY", "--max", "10"]).0, OK);
    assert_eq!(birdwatch(&sessions, &["click", "text:PLAY"]).0, OK);
    assert_eq!(birdwatch(&sessions, &["wait", "screen=Playing", "--max", "10"]).0, OK);
    let (code, out) = birdwatch(&sessions, &["shot", "pond"]);
    assert_eq!(code, OK, "{out}");
    let shot = image::open(sessions.join("default").join("pond.png")).unwrap().to_rgba8();
    // A 1280 by 720 window centred on the meadow: world (x, y) shows at (640 + x, 360 - y).
    let centre = meadow::POND.center();
    let [r, g, b, _] = shot.get_pixel((640.0 + centre.x) as u32, (360.0 - centre.y) as u32).0;
    let pond = meadow::POND_COLOR.to_srgba();
    let near = |c: u8, s: f32| (c as f32 - s * 255.0).abs() <= 2.0;
    assert!(near(r, pond.red) && near(g, pond.green) && near(b, pond.blue), "the pond is missing: {r}, {g}, {b}");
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

/// Pins the README's example script, read from the README itself, so its inline comment
/// and every command in it run as documented (#52).
#[test]
fn the_readme_s_script_runs_as_written() {
    let readme = include_str!("../../../README.md");
    let start = readme.find("```text\n# menu.bw\n").expect("the README holds the menu.bw example") + "```text\n".len();
    let script_text = &readme[start..][..readme[start..].find("```").unwrap()];
    let sessions = sessions("readme-script");
    std::fs::create_dir_all(&sessions).unwrap();
    let script = sessions.join("menu.bw");
    std::fs::write(&script, script_text).unwrap();
    let (code, out) = birdwatch(&sessions, &["run", script.to_str().unwrap(), "--", env!("CARGO_BIN_EXE_meadow")]);
    assert_eq!(code, OK, "{script_text}\n{out}");
    assert!(sessions.join("default").join("round.png").exists(), "{out}");
}

/// Meadow's game time in nanoseconds, as its `elapsed_ns` probe reads it now.
fn elapsed_ns(sessions: &std::path::Path) -> u64 {
    let (code, out) = birdwatch(sessions, &["--json", "probes"]);
    assert_eq!(code, OK, "{out}");
    let response: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    response["probes"]["elapsed_ns"].as_str().and_then(|ns| ns.parse().ok()).unwrap_or_else(|| panic!("no elapsed_ns probe: {out}"))
}

/// Pins #73: `frame-time 0.001` makes each later step advance 1 ms of game time, which
/// meadow's `elapsed_ns` probe shows, and `frame-time` with no value restores 1/60 s,
/// which a `Duration` holds as 16,666,667 ns. A negative frame time fails with code 2 and
/// changes nothing.
#[test]
fn the_command_line_sets_the_frame_time() {
    let sessions = sessions("frame-time");
    assert_eq!(birdwatch(&sessions, &["start", "--", env!("CARGO_BIN_EXE_meadow")]).0, OK);
    assert_eq!(birdwatch(&sessions, &["step", "2"]).0, OK);
    let start = elapsed_ns(&sessions);
    let (code, out) = birdwatch(&sessions, &["frame-time", "0.001"]);
    assert_eq!(code, OK, "{out}");
    assert_eq!(birdwatch(&sessions, &["step", "3"]).0, OK);
    assert_eq!(elapsed_ns(&sessions) - start, 3_000_000);
    let (code, out) = birdwatch(&sessions, &["frame-time", "-1"]);
    assert_eq!(code, FAILED, "{out}");
    assert!(out.contains("-1 s is no frame time"), "{out}");
    assert_eq!(birdwatch(&sessions, &["frame-time"]).0, OK);
    assert_eq!(birdwatch(&sessions, &["step", "1"]).0, OK);
    assert_eq!(elapsed_ns(&sessions) - start, 3_000_000 + 16_666_667);
    assert_eq!(birdwatch(&sessions, &["stop"]).0, OK);
}

/// Pins #73 in a script: `run` takes `frame-time` like any other command, and the report
/// the game leaves shows the steps after it advancing 1 ms each.
#[test]
fn a_script_sets_the_frame_time() {
    let sessions = sessions("frame-time-script");
    std::fs::create_dir_all(&sessions).unwrap();
    let script = sessions.join("slow.bw");
    std::fs::write(&script, "step 2\nframe-time 0.001\nstep 2\n").unwrap();
    let (code, out) = birdwatch(&sessions, &["run", script.to_str().unwrap(), "--", env!("CARGO_BIN_EXE_meadow")]);
    assert_eq!(code, OK, "{out}");
    let report: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(sessions.join("default").join("report.json")).unwrap()).unwrap();
    let elapsed: Vec<u64> = report["probes"].as_array().unwrap().iter().filter(|change| change["probe"] == "elapsed_ns").map(|change| change["value"].as_str().unwrap().parse().unwrap()).collect();
    let steps: Vec<u64> = elapsed.windows(2).map(|pair| pair[1] - pair[0]).collect();
    assert_eq!(steps, [16_666_667, 16_666_667, 1_000_000, 1_000_000], "elapsed_ns read {elapsed:?}");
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

/// Pins the scroll sign: `dy` counts as Bevy's `MouseWheel` does, so a negative one turns
/// the wheel down and moves the journal's list up by as many pixels.
#[test]
fn the_command_line_scrolls_down_with_a_negative_dy() {
    let sessions = sessions("scroll");
    assert_eq!(birdwatch(&sessions, &["start", "--", env!("CARGO_BIN_EXE_meadow")]).0, OK);
    birdwatch(&sessions, &["wait", "text:JOURNAL", "--max", "10"]);
    assert_eq!(birdwatch(&sessions, &["click", "text:JOURNAL"]).0, OK);
    birdwatch(&sessions, &["wait", "text:\"Entry 1\"", "--max", "10"]);
    let entry_y = || {
        let (_, out) = birdwatch(&sessions, &["ui"]);
        let line = out.lines().find(|line| line.contains("text:\"Entry 1\"")).unwrap_or_else(|| panic!("no first entry: {out}")).to_string();
        let at = line.rsplit_once("@ ").unwrap().1;
        at.split([',', ' ']).nth(1).unwrap().parse::<f32>().unwrap()
    };
    let before = entry_y();
    let (code, out) = birdwatch(&sessions, &["scroll", "id:journal-list", "-120"]);
    assert_eq!(code, OK, "{out}");
    assert_eq!(entry_y(), before - 120.0);
}

/// Pins #99's commands: `tap text:PLAY` starts a round through picking as a click does,
/// and `swipe 100,100 400,100` takes its four default moves and two more frames, or as
/// many moves as `--steps` asks for.
#[test]
fn the_command_line_taps_and_swipes() {
    let sessions = sessions("touch");
    assert_eq!(birdwatch(&sessions, &["start", "--", env!("CARGO_BIN_EXE_meadow")]).0, OK);
    birdwatch(&sessions, &["wait", "text:PLAY", "--max", "10"]);
    let (code, out) = birdwatch(&sessions, &["tap", "text:PLAY"]);
    assert_eq!(code, OK, "{out}");
    let (code, out) = birdwatch(&sessions, &["wait", "screen=Playing", "--max", "10"]);
    assert_eq!(code, OK, "{out}");
    let frame = |out: &str| out.lines().find_map(|line| line.strip_prefix("frame ")).and_then(|f| f.parse::<u64>().ok()).unwrap_or_else(|| panic!("no frame: {out}"));
    let before = frame(&out);
    let (code, out) = birdwatch(&sessions, &["swipe", "100,100", "400,100"]);
    assert_eq!(code, OK, "{out}");
    assert_eq!(frame(&out), before + 6, "{out}");
    let (code, out) = birdwatch(&sessions, &["swipe", "100,100", "400,100", "--steps", "1"]);
    assert_eq!(code, OK, "{out}");
    assert_eq!(frame(&out), before + 9, "{out}");
}

/// Pins `--json` errors: one the command line finds itself, before any game answers, is
/// a JSON object too, so an agent parsing the output reads every line.
#[test]
fn json_errors_are_json() {
    let sessions = sessions("json-errors");
    let (code, out) = birdwatch(&sessions, &["--json", "step", "1"]);
    assert_eq!(code, GONE, "{out}");
    let error: serde_json::Value = serde_json::from_str(out.trim()).unwrap_or_else(|e| panic!("not JSON ({e}): {out}"));
    assert!(error["error"].as_str().is_some_and(|why| why.contains("no game serves")), "{out}");
}

/// Pins the protocol check: a session announced by a game that speaks another protocol
/// version, here one from before versioning, fails with code 2 and says so, without
/// sending the game a request it may not read.
#[test]
fn a_game_of_another_protocol_version_is_refused() {
    let sessions = sessions("version");
    let dir = sessions.join("default");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("session.json"), r#"{"address":"127.0.0.1:9","pid":1}"#).unwrap();
    let (code, out) = birdwatch(&sessions, &["step", "1"]);
    assert_eq!(code, FAILED, "{out}");
    assert!(out.contains("protocol 0"), "{out}");
    std::fs::remove_file(dir.join("session.json")).unwrap();
}

/// Pins a start that times out: it ends the whole process tree it started, as a game run
/// through `cargo run` is cargo's child. The shell here stands in for cargo, and the
/// `sleep` it starts for the game.
#[cfg(unix)]
#[test]
fn a_timed_out_start_ends_the_game_s_children() {
    let sessions = sessions("timeout");
    std::fs::create_dir_all(&sessions).unwrap();
    let pid_file = sessions.join("child.pid");
    let script = format!("sleep 60 & echo $! > {}; wait", pid_file.display());
    let (code, out) = birdwatch(&sessions, &["start", "--timeout", "1", "--", "sh", "-c", &script]);
    assert_eq!(code, FAILED, "{out}");
    assert!(!still_runs(&pid_file), "the game's child still runs");
}

/// Whether the process whose pid the file at `pid_file` holds still runs two seconds on.
/// A killed process whose parent died lingers as a zombie, which `kill -0` still finds,
/// until the process that adopts it reaps it, which took a moment on CI.
#[cfg(unix)]
fn still_runs(pid_file: &std::path::Path) -> bool {
    let pid = std::fs::read_to_string(pid_file).unwrap();
    let started = std::time::Instant::now();
    while started.elapsed() < std::time::Duration::from_secs(2) {
        if !std::process::Command::new("kill").args(["-0", pid.trim()]).status().unwrap().success() { return false; }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    true
}

/// Pins #53: a launcher that exits before its game serves, as `cargo run` can, fails the
/// start, and the start ends what the launcher left running in its process group. The
/// shell stands in for the launcher, and the `sleep` it leaves behind for the game.
#[cfg(unix)]
#[test]
fn a_launcher_that_exits_early_leaves_no_game_running() {
    let sessions = sessions("early-exit");
    std::fs::create_dir_all(&sessions).unwrap();
    let pid_file = sessions.join("child.pid");
    let script = format!("sleep 60 & echo $! > {}", pid_file.display());
    let (code, out) = birdwatch(&sessions, &["start", "--", "sh", "-c", &script]);
    assert_eq!(code, FAILED, "{out}");
    assert!(out.contains("before it served"), "{out}");
    assert!(!still_runs(&pid_file), "the launcher's child still runs");
}

/// Pins #53: a started game that announces another protocol fails the start, and the
/// start ends it and removes its session file, since no command here can drive it.
#[cfg(unix)]
#[test]
fn a_started_game_of_another_protocol_is_ended() {
    let sessions = sessions("start-version");
    std::fs::create_dir_all(&sessions).unwrap();
    let pid_file = sessions.join("child.pid");
    let script = format!(r#"sleep 60 & echo $! > {}; echo '{{"address":"127.0.0.1:9","pid":1,"protocol":0}}' > "$BIRDWATCH_SESSION_DIR/session.json"; wait"#, pid_file.display());
    let (code, out) = birdwatch(&sessions, &["start", "--", "sh", "-c", &script]);
    assert_eq!(code, FAILED, "{out}");
    assert!(out.contains("protocol 0"), "{out}");
    assert!(!still_runs(&pid_file), "the started game still runs");
    assert!(!sessions.join("default").join("session.json").exists(), "the refused game's session file is left");
}

/// Pins #55: a script that stops the game it started itself succeeds, rather than
/// failing when `run` finds nothing left to stop.
#[test]
fn a_script_may_stop_its_own_game() {
    let sessions = sessions("script-stop");
    std::fs::create_dir_all(&sessions).unwrap();
    let script = sessions.join("stop.bw");
    std::fs::write(&script, "step 1\nstop\n").unwrap();
    let (code, out) = birdwatch(&sessions, &["run", script.to_str().unwrap(), "--", env!("CARGO_BIN_EXE_meadow")]);
    assert_eq!(code, OK, "{out}");
    assert!(sessions.join("default").join("report.json").exists(), "{out}");
}

/// What a fake game does after it answers its one request.
#[derive(Clone, Copy)]
enum After {
    /// Keeps listening and keeps its session file, as a game still writing a recording.
    Finishing,
    /// Closes without removing its session file, as a game that crashed.
    Crashes,
    /// Removes its session file without writing a report.
    LosesItsReport,
    /// Writes its report and removes its session file, and another game then announces
    /// itself in the session.
    IsReplaced,
}

/// Serves one fake game in `sessions`' default session, which answers one request with
/// frame 0 and then does what `after` says.
fn fake_game(sessions: &std::path::Path, after: After) -> std::thread::JoinHandle<()> {
    use std::io::{BufRead, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let dir = sessions.join("default");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::remove_file(dir.join("report.json")).ok();
    let announce = |dir: &std::path::Path, address: String, pid: u32| std::fs::write(dir.join("session.json"), serde_json::json!({ "address": address, "pid": pid, "protocol": birdwatch_protocol::PROTOCOL }).to_string()).unwrap();
    announce(&dir, listener.local_addr().unwrap().to_string(), 1);
    std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        std::io::BufReader::new(&stream).read_line(&mut String::new()).unwrap();
        (&stream).write_all(b"{\"frame\":0}\n").unwrap();
        drop(stream);
        match after {
            After::Finishing => std::thread::sleep(std::time::Duration::from_secs(5)),
            After::Crashes => {}
            After::LosesItsReport => std::fs::remove_file(dir.join("session.json")).unwrap(),
            After::IsReplaced => {
                std::fs::write(dir.join("report.json"), "{}").unwrap();
                drop(listener);
                announce(&dir, "127.0.0.1:9".into(), 2);
            }
        }
    })
}

/// Pins #55: a stop waits until the game has finished, and fails, rather than returning
/// as though it had, when the game is still finishing after `--timeout`, ended without
/// removing its session file, or finished without writing its report. A game started in
/// the session meanwhile keeps its session file.
#[test]
fn a_stop_says_when_the_game_did_not_finish() {
    let sessions = sessions("stop-unfinished");
    let session = sessions.join("default").join("session.json");
    let game = fake_game(&sessions, After::Finishing);
    let (code, out) = birdwatch(&sessions, &["stop", "--timeout", "1"]);
    assert_eq!(code, FAILED, "{out}");
    assert!(out.contains("still finishing after 1s"), "{out}");
    game.join().unwrap();

    let game = fake_game(&sessions, After::Crashes);
    let (code, out) = birdwatch(&sessions, &["stop"]);
    assert_eq!(code, FAILED, "{out}");
    assert!(out.contains("ended before it finished stopping"), "{out}");
    assert!(!session.exists(), "the dead game's session file is left");
    game.join().unwrap();

    let game = fake_game(&sessions, After::LosesItsReport);
    let (code, out) = birdwatch(&sessions, &["stop"]);
    assert_eq!(code, FAILED, "{out}");
    assert!(out.contains("stopped without writing") && out.contains("report.json"), "{out}");
    game.join().unwrap();

    let game = fake_game(&sessions, After::IsReplaced);
    let (code, out) = birdwatch(&sessions, &["stop"]);
    game.join().unwrap();
    assert_eq!(code, OK, "{out}");
    assert!(std::fs::read_to_string(&session).unwrap().contains("127.0.0.1:9"), "the stop removed the replacement's session file");
    std::fs::remove_file(&session).unwrap();
}

/// Pins #55: a script whose own stop gave up waiting does not send the game a second
/// stop, which a game still finishing would never answer. The shell stands in for the
/// game's launcher: it announces the fake game, which answers the script's stop and then
/// keeps finishing.
#[cfg(unix)]
#[test]
fn a_script_s_own_stop_is_not_sent_twice() {
    let sessions = sessions("script-stop-timeout");
    std::fs::create_dir_all(&sessions).unwrap();
    let script = sessions.join("stop.bw");
    std::fs::write(&script, "stop --timeout 1\n").unwrap();
    let game = fake_game(&sessions, After::Finishing);
    let announced = sessions.join("announced.json");
    std::fs::rename(sessions.join("default").join("session.json"), &announced).unwrap();
    let launcher = format!(r#"cp {} "$BIRDWATCH_SESSION_DIR/session.json"; sleep 6"#, announced.display());
    let started = std::time::Instant::now();
    let (code, out) = birdwatch(&sessions, &["run", script.to_str().unwrap(), "--", "sh", "-c", &launcher]);
    let took = started.elapsed();
    assert_eq!(code, FAILED, "{out}");
    assert!(took < std::time::Duration::from_secs(4), "the script waited {took:?} on a second stop: {out}");
    game.join().unwrap();
    std::fs::remove_file(sessions.join("default").join("session.json")).ok();
}

/// Pins #50: every request lists the files it wrote, also a file written again under the
/// same name, and a recording whose WAV cannot be written still lists the animated PNG
/// written before it. The report lists each path once.
#[test]
fn every_request_lists_the_files_it_wrote() {
    let sessions = sessions("files");
    assert_eq!(birdwatch(&sessions, &["start", "--", env!("CARGO_BIN_EXE_meadow")]).0, OK);
    let folder = sessions.join("default");
    birdwatch(&sessions, &["step", "2"]);
    let shot = format!("file {}", folder.join("same.png").display());
    for _ in 0..2 {
        let (code, out) = birdwatch(&sessions, &["shot", "same"]);
        assert_eq!(code, OK, "{out}");
        assert!(out.contains(&shot), "a shot written again lists no file: {out}");
    }
    for _ in 0..2 {
        birdwatch(&sessions, &["record", "clip"]);
        birdwatch(&sessions, &["step", "2"]);
        let (code, out) = birdwatch(&sessions, &["record", "stop"]);
        assert_eq!(code, OK, "{out}");
        assert!(out.contains(&format!("file {}", folder.join("clip.png").display())), "a recording written again lists no file: {out}");
    }

    std::fs::create_dir_all(folder.join("broken.wav")).unwrap();
    birdwatch(&sessions, &["record", "broken"]);
    birdwatch(&sessions, &["step", "2"]);
    let (code, out) = birdwatch(&sessions, &["record", "stop"]);
    assert_eq!(code, FAILED, "{out}");
    assert!(out.contains("broken.wav") && out.contains(&format!("file {}", folder.join("broken.png").display())), "{out}");

    birdwatch(&sessions, &["record", "last"]);
    birdwatch(&sessions, &["step", "2"]);
    let (code, out) = birdwatch(&sessions, &["stop"]);
    assert_eq!(code, OK, "{out}");
    assert!(out.contains(&format!("file {}", folder.join("last.png").display())), "a stop that wrote a recording lists no file: {out}");
    let report: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(folder.join("report.json")).unwrap()).unwrap();
    let files = report["summary"]["files"].as_array().unwrap();
    assert_eq!(files.iter().filter(|file| file.as_str().unwrap().ends_with("same.png")).count(), 1, "{files:?}");
    assert!(files.iter().any(|file| file.as_str().unwrap().ends_with("broken.png")), "{files:?}");
}

/// Pins #54: a client that sends its request a byte at a time cannot hold the game past
/// the request deadline, so another command still gets through.
#[test]
fn a_trickling_client_does_not_hold_the_game() {
    use std::io::Write;
    let sessions = sessions("trickle");
    assert_eq!(birdwatch(&sessions, &["start", "--", env!("CARGO_BIN_EXE_meadow")]).0, OK);
    let session: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(sessions.join("default").join("session.json")).unwrap()).unwrap();
    let mut slow = std::net::TcpStream::connect(session["address"].as_str().unwrap()).unwrap();
    let trickle = std::thread::spawn(move || {
        // One byte a second for longer than the game would wait for one request.
        for _ in 0..20 {
            if slow.write_all(b" ").is_err() { break; }
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    });
    std::thread::sleep(std::time::Duration::from_millis(200));
    let started = std::time::Instant::now();
    let (code, out) = birdwatch(&sessions, &["step", "1"]);
    assert_eq!(code, OK, "{out}");
    assert!(started.elapsed() < std::time::Duration::from_secs(10), "the step waited {:?} behind the trickling client", started.elapsed());
    trickle.join().unwrap();
}

/// Pins the command line's side of undrawn shots: a shot of the first frame, which drew
/// before Bevy's shaders loaded, fails with code 2 and says so, `--undrawn` takes it with
/// a warning, also under `--json`, and after `wait drawn` a plain shot works.
#[test]
fn a_shot_of_an_undrawn_frame_fails_unless_accepted() {
    let sessions = sessions("undrawn");
    assert_eq!(birdwatch(&sessions, &["start", "--", env!("CARGO_BIN_EXE_meadow")]).0, OK);
    birdwatch(&sessions, &["step", "1"]);
    let (code, out) = birdwatch(&sessions, &["shot", "first"]);
    assert_eq!(code, FAILED, "{out}");
    assert!(out.contains("error: the frame drew without some of its render pipelines") && out.contains("--undrawn"), "{out}");
    assert!(!sessions.join("default").join("first.png").exists(), "a failed shot left a file");

    let (code, out) = birdwatch(&sessions, &["shot", "first", "--undrawn"]);
    assert_eq!(code, OK, "{out}");
    assert!(out.contains("warning: the frame drew without") && out.contains("file "), "{out}");
    let (code, out) = birdwatch(&sessions, &["--json", "burst", "tiles", "1", "2", "--undrawn"]);
    assert_eq!(code, OK, "{out}");
    let answer: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    assert!(answer["warnings"][0].as_str().is_some_and(|w| w.contains("drew without")), "{out}");

    assert_eq!(birdwatch(&sessions, &["wait", "drawn", "--max", "10"]).0, OK);
    assert_eq!(birdwatch(&sessions, &["shot", "drawn"]).0, OK);
}
