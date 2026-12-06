//! Lockstep and render-less drivers, exercised through the public API only. The server
//! and clients are small apps of their own that exchange UDP datagrams on loopback.

use std::{
    net::{SocketAddr, UdpSocket},
    time::Duration,
    sync::{Arc, Mutex},
};

use bevy::prelude::*;
use bevy_birdwatch::{free_udp_address, headless, DriveError, Driver, Link, Lockstep, Select};

mod common;

/// Which app ran which frame, in the order they ran, shared by every app of a test.
#[derive(Resource, Clone, Default)]
struct RunOrder(Arc<Mutex<Vec<(String, u32)>>>);

/// An app's name and how many frames it has run.
#[derive(Resource)]
struct AppFrames {
    name: String,
    frame: u32,
}

/// The server's socket.
#[derive(Resource)]
struct Server(UdpSocket);

/// A client's socket and the server frames it received, as each datagram's text.
#[derive(Resource)]
struct Client {
    socket: UdpSocket,
    received: Vec<String>,
    /// The client's own frame each of `received` arrived on.
    arrived_on: Vec<u32>,
}

fn note_frame(mut me: ResMut<AppFrames>, order: Res<RunOrder>) {
    me.frame += 1;
    order.0.lock().unwrap().push((me.name.clone(), me.frame));
}

/// A render-less app named `name` that notes its frames in `order`.
fn render_less(name: &str, order: RunOrder) -> App {
    let mut app = App::new();
    app.add_plugins(MinimalPlugins).insert_resource(order).insert_resource(AppFrames { name: name.into(), frame: 0 });
    app
}

/// A non-blocking UDP socket bound to `address`.
fn socket(address: impl std::net::ToSocketAddrs) -> UdpSocket {
    let socket = UdpSocket::bind(address).unwrap();
    socket.set_nonblocking(true).unwrap();
    socket
}

/// A render-less server that answers every datagram with the frame it is on, and the
/// address it serves at. It binds port 0 itself and keeps the socket, so no other test
/// can take its port between choosing and binding it, as one did when tests bound the
/// port `free_udp_address` had released.
fn server(order: RunOrder) -> Result<(Driver, SocketAddr), DriveError> {
    let socket = socket("127.0.0.1:0");
    let address = socket.local_addr().unwrap();
    let mut app = render_less("server", order);
    app.insert_resource(Server(socket))
        .add_systems(Update, (note_frame, |server: Res<Server>, me: Res<AppFrames>| {
            let mut buf = [0; 64];
            while let Ok((_, from)) = server.0.recv_from(&mut buf) {
                server.0.send_to(format!("frame {}", me.frame).as_bytes(), from).unwrap();
            }
        }).chain());
    Ok((Driver::new(app)?, address))
}

/// A render-less client that greets the server every frame and keeps its answers.
fn client(name: &str, server: SocketAddr, order: RunOrder) -> Result<Driver, DriveError> {
    let socket = socket("127.0.0.1:0");
    socket.connect(server).unwrap();
    let mut app = render_less(name, order);
    app.insert_resource(Client { socket, received: Vec::new(), arrived_on: Vec::new() })
        .add_systems(Update, (note_frame, |mut client: ResMut<Client>, me: Res<AppFrames>| {
            let mut buf = [0; 64];
            while let Ok(len) = client.socket.recv(&mut buf) {
                let text = String::from_utf8_lossy(&buf[..len]).into_owned();
                client.received.push(text);
                client.arrived_on.push(me.frame);
            }
            client.socket.send(b"hello").unwrap();
        }).chain());
    Driver::new(app)
}

/// Pins lockstep order: each frame, the server runs before each client, in the order the
/// drivers were given. A client's greeting reaches the server on its next frame, which
/// answers before the client's next frame, so from its second frame on a client hears the
/// server's frame of the same number. That relies on loopback delivering a datagram before
/// `send` returns, as Linux does.
#[test]
fn a_server_steps_before_its_clients() -> Result<(), DriveError> {
    assert!(free_udp_address()?.ip().is_loopback());
    let order = RunOrder::default();
    let (host, address) = server(order.clone())?;
    let mut game = Lockstep::new([host, client("a", address, order.clone())?, client("b", address, order.clone())?]);
    game.step(5)?;
    let ran = order.0.lock().unwrap().clone();
    let expected: Vec<(String, u32)> = (1..=5).flat_map(|f| ["server", "a", "b"].map(|n| (n.to_string(), f))).collect();
    assert_eq!(ran, expected);
    for client in [1, 2] {
        let received = &game[client].world().resource::<Client>().received;
        assert_eq!(received, &["frame 2", "frame 3", "frame 4", "frame 5"]);
    }
    assert_eq!(game.len(), 3);
    assert_eq!(game[0].frame(), 5);
    Ok(())
}

/// Pins `step_until` over all drivers: it counts steps until the condition holds.
#[test]
fn lockstep_waits_on_all_drivers() -> Result<(), DriveError> {
    let order = RunOrder::default();
    let (host, address) = server(order.clone())?;
    let mut game = Lockstep::new([host, client("a", address, order)?]);
    let steps = game.step_until(10, |drivers| !drivers[1].world().resource::<Client>().received.is_empty())?;
    assert_eq!(steps, 2);
    let error = game.step_until(3, |_| false).unwrap_err();
    assert!(matches!(error, DriveError::NeverHeld { max_frames: 3, caller } if caller.file().ends_with("lockstep.rs")), "{error:?}");
    Ok(())
}

/// Pins mixed locksteps: each rendered driver takes its own shots, and a render-less one
/// says it has no renderer.
#[test]
fn a_lockstep_mixes_rendered_and_render_less_drivers() -> Result<(), DriveError> {
    let order = RunOrder::default();
    let (host, _) = server(order)?;
    let meadow = || Driver::new(meadow::app(headless(DefaultPlugins.build(), default())));
    let mut game = Lockstep::new([host, meadow()?, meadow()?]);
    game.driver(2).world_mut().resource_mut::<NextState<meadow::Screen>>().set(meadow::Screen::Playing);
    game.step(3)?;
    assert_eq!(game.driver(0).shot().unwrap_err(), DriveError::NoRenderer);
    for rendered in [1, 2] { game.driver(rendered).step_until_drawn(600)?; }
    let menu = game.driver(1).shot()?;
    let round = game.driver(2).shot()?;
    assert_eq!((menu.width(), menu.height()), (1280, 720));
    assert_ne!(menu.data, round.data, "each rendered driver shows its own game");
    Ok(())
}

/// Pins separate files: every driver of a lockstep writes its own report, which records
/// the lockstep's steps as one call.
#[test]
fn each_driver_of_a_lockstep_writes_its_own_report() -> Result<(), DriveError> {
    let order = RunOrder::default();
    let (host, address) = server(order.clone())?;
    let mut game = Lockstep::new([host, client("a", address, order)?]);
    game.step(4)?;
    let folders: Vec<_> = (0..2).map(|i| game[i].out().to_path_buf()).collect();
    assert_ne!(folders[0], folders[1]);
    drop(game);
    for folder in folders {
        let report = common::report(&folder);
        assert_eq!(report["summary"]["frames"], 4);
        let calls: Vec<&str> = report["calls"].as_array().unwrap().iter().map(|c| c["call"].as_str().unwrap()).collect();
        assert_eq!(calls, ["lockstep step(4)"]);
    }
    Ok(())
}

/// Pins actions on one driver of a lockstep (#17): every frame the driver steps for an
/// action steps every driver, in lockstep order, so a client's step runs after the
/// server's frame and before the next client's.
#[test]
fn a_lent_driver_steps_every_driver_in_order() -> Result<(), DriveError> {
    let order = RunOrder::default();
    let (host, address) = server(order.clone())?;
    let mut game = Lockstep::new([host, client("a", address, order.clone())?, client("b", address, order.clone())?]);
    game.driver(1).step(2)?;
    let ran = order.0.lock().unwrap().clone();
    let expected: Vec<(String, u32)> = (1..=2).flat_map(|f| ["server", "a", "b"].map(|n| (n.to_string(), f))).collect();
    assert_eq!(ran, expected);
    Ok(())
}

/// Pins a click on one rendered driver (#17): its three steps advance the others three
/// frames too, so the lockstep stays in step.
#[test]
fn a_click_on_one_driver_steps_the_lockstep() -> Result<(), DriveError> {
    let order = RunOrder::default();
    let (host, _) = server(order)?;
    let meadow = || Driver::new(meadow::app(headless(DefaultPlugins.build(), default())));
    let mut game = Lockstep::new([host, meadow()?, meadow()?]);
    game.step(2)?;
    game.driver(1).click(Select::id("play"))?;
    assert_eq!([0, 1, 2].map(|i| game[i].frame()), [5, 5, 5]);
    Ok(())
}

/// Pins the reports of a lent driver's peers (#17): they record the span as one call
/// named after the lent driver, and the lent driver records its own calls.
#[test]
fn a_lent_drivers_peers_record_one_call() -> Result<(), DriveError> {
    let order = RunOrder::default();
    let (host, address) = server(order.clone())?;
    let mut game = Lockstep::new([host, client("a", address, order)?]);
    {
        let mut client = game.driver(1);
        client.step(1)?;
        client.step(2)?;
    }
    let folders: Vec<_> = (0..2).map(|i| game[i].out().to_path_buf()).collect();
    drop(game);
    let calls = |folder: &std::path::Path| -> Vec<String> {
        let report = common::report(folder);
        report["calls"].as_array().unwrap().iter().map(|c| c["call"].as_str().unwrap().to_string()).collect()
    };
    assert_eq!(calls(&folders[0]), ["lockstep driver(1)"]);
    assert_eq!(calls(&folders[1]), ["step(1)", "step(2)"]);
    Ok(())
}

/// Pins a failed step during a loan (#17): the server exits on its second frame, so the
/// lent client's call fails, and the peers' call for the loan fails with the same error.
#[test]
fn a_failed_step_fails_the_loan_in_every_report() -> Result<(), DriveError> {
    let order = RunOrder::default();
    let mut server = render_less("server", order.clone());
    server.add_systems(Update, (note_frame, |me: Res<AppFrames>, mut exit: MessageWriter<AppExit>| {
        if me.frame == 2 { exit.write(AppExit::Success); }
    }).chain());
    let mut game = Lockstep::new([Driver::new(server)?, Driver::new(render_less("a", order))?]);
    let error = game.driver(1).step(3).unwrap_err();
    assert_eq!(error, DriveError::AppExited { frame: 2, code: 0 });
    let folders: Vec<_> = (0..2).map(|i| game[i].out().to_path_buf()).collect();
    drop(game);
    for folder in folders {
        let report = common::report(&folder);
        assert_eq!(report["calls"][0]["error"], error.to_string());
    }
    Ok(())
}

/// Pins #19 in a lockstep: one paced driver paces every driver, since each lockstep frame
/// steps them all.
#[test]
fn one_paced_driver_paces_the_lockstep() -> Result<(), DriveError> {
    // A bound socket nobody reads, which the client greets, held for the whole test.
    let silent = socket("127.0.0.1:0");
    let address = silent.local_addr().unwrap();
    let order = RunOrder::default();
    let paced = Driver::builder(render_less("server", order.clone())).paced().build()?;
    let mut game = Lockstep::new([paced, client("a", address, order)?]);
    let started = std::time::Instant::now();
    game.step(30)?;
    assert!(started.elapsed() >= Duration::from_millis(490), "the lockstep took {:?}", started.elapsed());
    Ok(())
}

/// What a client received, in order.
fn received(game: &Lockstep, client: usize) -> Vec<String> {
    game[client].world().resource::<Client>().received.clone()
}

/// What a client received, in order, each with the client's frame it arrived on.
fn arrivals(game: &Lockstep, client: usize) -> Vec<(u32, String)> {
    let client = game[client].world().resource::<Client>();
    client.arrived_on.iter().copied().zip(client.received.iter().cloned()).collect()
}

/// Pins a link without conditions (#21): it relays every datagram in the pump that reads
/// it, so a client hears the server on the same frames as without it.
#[test]
fn an_unconditioned_link_adds_no_frames() -> Result<(), DriveError> {
    let order = RunOrder::default();
    let (host, address) = server(order.clone())?;
    let link = Link::to(address).bind()?;
    let joining = link.address();
    let mut game = Lockstep::new([host, client("a", joining, order)?]).with_link(link);
    game.step(5)?;
    assert_eq!(received(&game, 1), ["frame 2", "frame 3", "frame 4", "frame 5"]);
    Ok(())
}

/// Pins a link's delay in frames (#21): a greeting the client sends on frame 1 reaches
/// the server on frame 4, and the answer the server sends then reaches the client on
/// frame 7, three frames each way.
#[test]
fn a_link_delays_datagrams_by_frames() -> Result<(), DriveError> {
    let order = RunOrder::default();
    let (host, address) = server(order.clone())?;
    let link = Link::to(address).delay(3).bind()?;
    let joining = link.address();
    let mut game = Lockstep::new([host, client("a", joining, order)?]).with_link(link);
    game.step(6)?;
    assert!(received(&game, 1).is_empty());
    game.step(1)?;
    assert_eq!(received(&game, 1), ["frame 4"]);
    Ok(())
}

/// Pins a seeded link's loss (#21): the same seed drops the same datagrams on every run,
/// and a lossy link drops some.
#[test]
fn a_seeded_link_drops_the_same_datagrams() -> Result<(), DriveError> {
    let run = || -> Result<Vec<String>, DriveError> {
        let order = RunOrder::default();
        let (host, address) = server(order.clone())?;
        let link = Link::to(address).loss(0.3).seed(7).bind()?;
        let joining = link.address();
        let mut game = Lockstep::new([host, client("a", joining, order)?]).with_link(link);
        game.step(40)?;
        Ok(received(&game, 1))
    };
    let first = run()?;
    assert!(first.len() < 39, "a lossy link dropped nothing: {first:?}");
    assert!(!first.is_empty(), "a lossy link dropped everything");
    assert_eq!(first, run()?);
    Ok(())
}

/// Pins a seeded link's loss and jitter with several clients (#67): the link reads the
/// server's answers to each client in the order it first heard from them, so the same
/// seed drops the same datagrams for each client on every run, and each answer reaches
/// its client on the same frame. The link once kept clients in a hash map, whose order
/// changes between runs, and the answers drew their losses and delays in that order.
#[test]
fn a_seeded_link_drops_and_delays_the_same_datagrams_for_each_client() -> Result<(), DriveError> {
    let run = || -> Result<[Vec<(u32, String)>; 2], DriveError> {
        let order = RunOrder::default();
        let (host, address) = server(order.clone())?;
        let link = Link::to(address).delay(2).jitter(2).loss(0.3).seed(7).bind()?;
        let joining = link.address();
        let mut game = Lockstep::new([host, client("a", joining, order.clone())?, client("b", joining, order)?]).with_link(link);
        game.step(40)?;
        Ok([arrivals(&game, 1), arrivals(&game, 2)])
    };
    let first = run()?;
    // The answer's delay is the frame it arrived on less the server frame it names, and
    // jitter must vary it, or the runs would agree on receive frames however they drew.
    let delays: std::collections::BTreeSet<u32> = first.iter().flatten().map(|(on, text)| on - text["frame ".len()..].parse::<u32>().unwrap()).collect();
    assert!(delays.len() > 1, "jitter varied no delay: {delays:?}");
    // Two clients' answers came in either order with even odds, so ten equal runs leave
    // about one chance in 500 that hash order went unnoticed.
    for _ in 1..10 {
        assert_eq!(first, run()?);
    }
    Ok(())
}

/// A render-less TCP server that echoes every byte it reads and notes when a client
/// closes its side.
#[derive(Resource)]
struct TcpServer {
    listener: std::net::TcpListener,
    streams: Vec<std::net::TcpStream>,
    closed: bool,
}

/// A [`TcpServer`] driver on a loopback port of its own, and that port's address. The port
/// comes from a TCP bind: `free_udp_address` checks a port only for UDP, so a TCP test
/// in parallel could already hold it, which failed the bind about once in 50 runs (#100).
fn tcp_server() -> Result<(Driver, SocketAddr), DriveError> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let address = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let mut app = App::new();
    app.add_plugins(MinimalPlugins).insert_resource(TcpServer { listener, streams: Vec::new(), closed: false }).add_systems(Update, |mut server: ResMut<TcpServer>| {
        use std::io::{Read, Write};
        while let Ok((stream, _)) = server.listener.accept() {
            stream.set_nonblocking(true).unwrap();
            server.streams.push(stream);
        }
        let mut closed = false;
        for stream in &mut server.streams {
            let mut buf = [0; 256];
            loop {
                match stream.read(&mut buf) {
                    Ok(0) => { closed = true; break; }
                    Ok(len) => stream.write_all(&buf[..len]).unwrap(),
                    Err(_) => break,
                }
            }
        }
        if closed { server.closed = true; }
    });
    Ok((Driver::new(app)?, address))
}

/// A render-less TCP client that writes the next of `messages` each frame, until they
/// run out, and keeps what comes back, with the frame it arrived on.
#[derive(Resource)]
struct TcpClient {
    stream: std::net::TcpStream,
    messages: Vec<String>,
    frame: u32,
    received: Vec<(u32, String)>,
}

fn tcp_client(address: SocketAddr, messages: &[&str]) -> Result<Driver, DriveError> {
    let stream = std::net::TcpStream::connect(address).unwrap();
    stream.set_nonblocking(true).unwrap();
    let messages = messages.iter().rev().map(|m| m.to_string()).collect();
    let mut app = App::new();
    app.add_plugins(MinimalPlugins).insert_resource(TcpClient { stream, messages, frame: 0, received: Vec::new() }).add_systems(Update, |mut client: ResMut<TcpClient>| {
        use std::io::{Read, Write};
        client.frame += 1;
        let mut buf = [0; 256];
        while let Ok(len) = client.stream.read(&mut buf) {
            if len == 0 { break; }
            let (frame, text) = (client.frame, String::from_utf8_lossy(&buf[..len]).into_owned());
            client.received.push((frame, text));
        }
        if let Some(message) = client.messages.pop() { client.stream.write_all(message.as_bytes()).unwrap(); }
    });
    Driver::new(app)
}

/// Everything a TCP client received, joined.
fn tcp_text(game: &Lockstep, client: usize) -> String {
    game[client].world().resource::<TcpClient>().received.iter().map(|(_, text)| text.as_str()).collect()
}

/// Pins a link's TCP delay in frames (#21): bytes the client writes on frame 1 reach the
/// server on frame 4, and its echo reaches the client on frame 7.
#[test]
fn a_link_delays_tcp_bytes_by_frames() -> Result<(), DriveError> {
    let (server, address) = tcp_server()?;
    let link = Link::to(address).tcp().delay(3).bind()?;
    let joining = link.address();
    let mut game = Lockstep::new([server, tcp_client(joining, &["hi"])?]).with_link(link);
    game.step(8)?;
    assert_eq!(game[1].world().resource::<TcpClient>().received, [(7, "hi".to_string())]);
    Ok(())
}

/// Pins TCP order (#21): under jitter and loss stalls, every byte arrives, in the order
/// it was written.
#[test]
fn a_link_keeps_tcp_order_under_jitter_and_stalls() -> Result<(), DriveError> {
    let (server, address) = tcp_server()?;
    let link = Link::to(address).tcp().delay(2).jitter(2).loss(0.3).stall(5).seed(3).bind()?;
    let joining = link.address();
    let messages: Vec<String> = (0..30).map(|i| format!("{i},")).collect();
    let messages: Vec<&str> = messages.iter().map(String::as_str).collect();
    let mut game = Lockstep::new([server, tcp_client(joining, &messages)?]).with_link(link);
    game.step(200)?;
    assert_eq!(tcp_text(&game, 1), messages.concat());
    Ok(())
}

/// Pins a close through a link (#21): the server reads the client's last bytes and then
/// the end of its stream.
#[test]
fn a_link_passes_a_tcp_close_through() -> Result<(), DriveError> {
    let (server, address) = tcp_server()?;
    let link = Link::to(address).tcp().delay(2).bind()?;
    let joining = link.address();
    let mut game = Lockstep::new([server, tcp_client(joining, &["bye"])?]).with_link(link);
    game.step(2)?;
    game.driver(1).world_mut().resource::<TcpClient>().stream.shutdown(std::net::Shutdown::Write).unwrap();
    game.step(10)?;
    assert!(game[0].world().resource::<TcpServer>().closed, "the server never saw the close");
    assert_eq!(tcp_text(&game, 1), "bye");
    Ok(())
}

/// Makes a game that has it panic on its next update.
#[derive(Resource)]
struct PanicNow;

/// Pins a panic in a game system during a lent driver's step: the lockstep keeps every
/// driver, so it can still stop its recording, rather than losing the drivers the loan
/// held and failing again as it drops. Every report fails the call the panic ended with
/// `panicked` (#51): the lent driver's step, and the loan in its peer's report. The test
/// steps no further, since a game whose system panicked may not step again safely.
#[test]
fn a_panic_in_a_lent_driver_keeps_every_driver() -> Result<(), DriveError> {
    let game = || {
        let mut app = meadow::app(headless(DefaultPlugins.build(), default()));
        app.add_systems(Update, |now: Option<Res<PanicNow>>| assert!(now.is_none(), "the game panicked on purpose"));
        Driver::new(app)
    };
    let mut lockstep = Lockstep::new([game()?, game()?]);
    lockstep.step(2)?;
    lockstep.start_recording("panic")?;
    // A stitched video ends with its shortest view, here the one whose step panicked.
    lockstep.step(2)?;
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut lent = lockstep.driver(1);
        lent.world_mut().insert_resource(PanicNow);
        lent.step(1).map(|_| ())
    }));
    assert!(unwound.is_err(), "the game did not panic");
    assert_eq!(lockstep.len(), 2, "the lockstep lost drivers");
    assert!(!lockstep.stop_recording()?.is_empty(), "the recording wrote nothing");
    let folders: Vec<_> = (0..2).map(|i| lockstep[i].out().to_path_buf()).collect();
    drop(lockstep);
    let before = ["lockstep step(2) at 0", "lockstep start_recording(\"panic\") at 2", "lockstep step(2) at 2"];
    // The peer stepped its frame of the loan before the lent driver's game panicked.
    let peer = [&before[..], &["lockstep driver(1) at 4: panicked", "lockstep stop_recording() at 5"]].concat();
    let lent = [&before[..], &["world_mut() at 4", "step(1) at 4: panicked", "lockstep stop_recording() at 4"]].concat();
    for (folder, calls) in folders.iter().zip([peer, lent]) {
        let report = common::report(folder);
        assert_eq!(common::calls(&report), calls, "in {}", folder.display());
        assert_eq!(report["summary"]["failed_call"]["error"], "panicked");
    }
    Ok(())
}

/// Pins #51 in a lockstep: a panic in a condition fails the call it ended in every report
/// it was recorded in, with `panicked`, both for a lockstep call and for a call on a lent
/// driver, whose peers record the loan as failed. A test that catches the panic can go on,
/// and every report records the calls after it.
#[test]
fn a_caught_panic_fails_the_lockstep_call_and_later_calls_are_recorded() -> Result<(), DriveError> {
    let order = RunOrder::default();
    let mut game = Lockstep::new([Driver::new(render_less("a", order.clone()))?, Driver::new(render_less("b", order))?]);
    game.step(1)?;
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| game.step_until(5, |_| panic!("the condition panicked on purpose"))));
    assert!(unwound.is_err(), "the lockstep condition did not panic");
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| game.driver(1).step_until(5, |_| panic!("the condition panicked on purpose"))));
    assert!(unwound.is_err(), "the lent driver's condition did not panic");
    game.step(1)?;
    game.driver(1).step(1)?;
    let folders: Vec<_> = (0..2).map(|i| game[i].out().to_path_buf()).collect();
    drop(game);
    let peer = ["lockstep step(1) at 0", "lockstep step_until(5) at 1: panicked", "lockstep driver(1) at 1: panicked", "lockstep step(1) at 1", "lockstep driver(1) at 2"];
    let lent = ["lockstep step(1) at 0", "lockstep step_until(5) at 1: panicked", "step_until(5) at 1: panicked", "lockstep step(1) at 1", "step(1) at 2"];
    for (folder, calls) in folders.iter().zip([peer, lent]) {
        let report = common::report(folder);
        assert_eq!(report["summary"]["frames"], 3);
        assert_eq!(common::calls(&report), calls, "in {}", folder.display());
    }
    Ok(())
}

/// Pins a panic in a peer's game system during a loan's step, caught while the test keeps
/// the loan (#51): the peer's report fails the loan with `panicked` once the loan drops,
/// although no panic unwinds then, and the lent driver's report fails its step. The test
/// steps no further, since the peer's game may not step again safely.
#[test]
fn a_caught_panic_in_a_peer_fails_the_loan_in_its_report() -> Result<(), DriveError> {
    let order = RunOrder::default();
    let mut server = render_less("server", order.clone());
    server.add_systems(Update, (note_frame, |me: Res<AppFrames>| assert!(me.frame != 2, "the server panicked on purpose")).chain());
    let mut game = Lockstep::new([Driver::new(server)?, Driver::new(render_less("a", order))?]);
    game.step(1)?;
    {
        let mut client = game.driver(1);
        let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| client.step(1).map(|_| ())));
        assert!(unwound.is_err(), "the server did not panic");
    }
    let folders: Vec<_> = (0..2).map(|i| game[i].out().to_path_buf()).collect();
    drop(game);
    let peer = common::report(&folders[0]);
    assert_eq!(peer["summary"]["result"], "error");
    assert_eq!(common::calls(&peer), ["lockstep step(1) at 0", "lockstep driver(1) at 1: panicked"]);
    assert_eq!(common::calls(&common::report(&folders[1])), ["lockstep step(1) at 0", "step(1) at 1: panicked"]);
    Ok(())
}
