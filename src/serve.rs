//! Serving: a driven game that the `birdwatch` command line steps one request at a time,
//! so an agent explores it through single shell commands instead of compiled tests.

use std::{
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
};

use bevy::prelude::*;
use birdwatch_protocol::{ProbeChange, Request, Response, Session, SESSION_DIR_VAR, SESSION_FILE};

use crate::Driver;

/// Serves `app` to the `birdwatch` command line until a client stops it, then exits the
/// process with code 0. A game calls it in place of `App::run` when started with
/// `--birdwatch`, with its app built on [`crate::headless`] as for any [`Driver`]:
///
/// ```ignore
/// if std::env::args().any(|arg| arg == "--birdwatch") {
///     bevy_birdwatch::serve(my_game::app(bevy_birdwatch::headless(DefaultPlugins.build())));
/// }
/// ```
///
/// The game advances only while a request steps it. Its session folder comes from
/// `BIRDWATCH_SESSION_DIR`, which `birdwatch start` sets, and is
/// `target/birdwatch/sessions/default` under the working directory without it. Shots and
/// the report go there, and once the game accepts requests it announces its address
/// there in `session.json`, which it removes as it stops. A step that hangs aborts the
/// process through the driver's watchdog, which a client sees as the game gone.
///
/// Exits with code 2 when the driver or the listener cannot start.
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
    let mut driver = Driver::builder(app).out(&dir).build().map_err(|e| e.to_string())?;
    let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|e| format!("cannot listen: {e}"))?;
    let address = listener.local_addr().map_err(|e| e.to_string())?.to_string();
    announce(&dir, &Session { address, pid: std::process::id() })?;
    for stream in listener.incoming() {
        // A client that failed to connect costs this game nothing; the next one may not.
        let Ok(stream) = stream else { continue };
        if answer(&mut driver, stream) { break; }
    }
    // Dropping the driver writes its report into the session folder. A stopping client
    // waits for the session file to go, so the report comes first.
    drop(driver);
    std::fs::remove_file(dir.join(SESSION_FILE)).ok();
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

/// Reads one request from `stream`, runs it, and writes the response. Returns whether the
/// request was to stop. A client that sent no readable request gets an error response.
fn answer(driver: &mut Driver, stream: TcpStream) -> bool {
    let mut line = String::new();
    let read = BufReader::new(&stream).read_line(&mut line);
    let request = read.map_err(|e| e.to_string()).and_then(|_| serde_json::from_str::<Request>(&line).map_err(|e| format!("not a request: {e}")));
    let (response, stop) = match request {
        Ok(request) => {
            let stop = request == Request::Stop;
            (run(driver, request), stop)
        }
        Err(error) => (Response { frame: driver.frame(), error: Some(error), ..default() }, false),
    };
    let mut json = serde_json::to_string(&response).unwrap_or_else(|e| format!("{{\"frame\":{},\"error\":\"cannot encode the response: {e}\"}}", driver.frame()));
    json.push('\n');
    // A client that hung up misses its answer; the game goes on either way.
    (&stream).write_all(json.as_bytes()).ok();
    stop
}

/// Runs `request` on the driver, and answers with the frame, any error, and the probe
/// changes and files it caused.
fn run(driver: &mut Driver, request: Request) -> Response {
    let (changes_before, files_before) = {
        let report = driver.report();
        (report.probes.len(), report.summary.files.len())
    };
    let mut response = Response::default();
    let result = match request {
        Request::Step { frames } => driver.step(frames).map(|_| ()),
        Request::Wait { probe, value, max_frames } => driver.probe(&probe).and_then(|_| {
            let steps = driver.step_until(max_frames, |world| crate::probe::read(world, &probe).as_deref() == Some(value.as_str()))?;
            response.steps = Some(steps);
            Ok(())
        }),
        Request::Probes => {
            response.probes = Some(crate::probe::read_all(driver.world()));
            Ok(())
        }
        Request::Shot { name } => driver.save_shot(&name).map(|_| ()),
        Request::Stop => Ok(()),
    };
    response.frame = driver.frame();
    response.error = result.err().map(|e| e.to_string());
    let report = driver.report();
    response.changes = report.probes[changes_before..].iter().map(|change| ProbeChange { frame: change.frame, probe: change.probe.clone(), value: change.value.clone() }).collect();
    response.files = report.summary.files[files_before..].to_vec();
    response
}
