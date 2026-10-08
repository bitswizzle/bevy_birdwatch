//! Lockstep and render-less drivers, exercised through the public API only. The server
//! and clients are small apps of their own that exchange UDP datagrams on loopback.

use std::{
    net::{SocketAddr, UdpSocket},
    sync::{Arc, Mutex},
};

use bevy::prelude::*;
use bevy_birdwatch::{free_udp_address, headless, DriveError, Driver, Lockstep};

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

/// A render-less server that answers every datagram with the frame it is on.
fn server(address: SocketAddr, order: RunOrder) -> Result<Driver, DriveError> {
    let mut app = render_less("server", order);
    app.insert_resource(Server(socket(address)))
        .add_systems(Update, (note_frame, |server: Res<Server>, me: Res<AppFrames>| {
            let mut buf = [0; 64];
            while let Ok((_, from)) = server.0.recv_from(&mut buf) {
                server.0.send_to(format!("frame {}", me.frame).as_bytes(), from).unwrap();
            }
        }).chain());
    Driver::new(app)
}

/// A render-less client that greets the server every frame and keeps its answers.
fn client(name: &str, server: SocketAddr, order: RunOrder) -> Result<Driver, DriveError> {
    let socket = socket("127.0.0.1:0");
    socket.connect(server).unwrap();
    let mut app = render_less(name, order);
    app.insert_resource(Client { socket, received: Vec::new() })
        .add_systems(Update, (note_frame, |mut client: ResMut<Client>| {
            let mut buf = [0; 64];
            while let Ok(len) = client.socket.recv(&mut buf) {
                let text = String::from_utf8_lossy(&buf[..len]).into_owned();
                client.received.push(text);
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
    let address = free_udp_address()?;
    assert!(address.ip().is_loopback());
    let order = RunOrder::default();
    let mut game = Lockstep::new([server(address, order.clone())?, client("a", address, order.clone())?, client("b", address, order.clone())?]);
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
    let address = free_udp_address()?;
    let order = RunOrder::default();
    let mut game = Lockstep::new([server(address, order.clone())?, client("a", address, order)?]);
    let steps = game.step_until(10, |drivers| !drivers[1].world().resource::<Client>().received.is_empty())?;
    assert_eq!(steps, 2);
    assert_eq!(game.step_until(3, |_| false).unwrap_err(), DriveError::NeverHeld { max_frames: 3 });
    Ok(())
}

/// Pins mixed locksteps: each rendered driver takes its own shots, and a render-less one
/// says it has no renderer.
#[test]
fn a_lockstep_mixes_rendered_and_render_less_drivers() -> Result<(), DriveError> {
    let address = free_udp_address()?;
    let order = RunOrder::default();
    let meadow = || Driver::new(meadow::app(headless(DefaultPlugins.build())));
    let mut game = Lockstep::new([server(address, order)?, meadow()?, meadow()?]);
    game[2].world_mut().resource_mut::<NextState<meadow::Screen>>().set(meadow::Screen::Playing);
    game.step(3)?;
    assert_eq!(game[0].shot().unwrap_err(), DriveError::NoRenderer);
    for rendered in [1, 2] { common::step_until_drawn(&mut game[rendered])?; }
    let (menu, round) = (game[1].shot()?, game[2].shot()?);
    assert_eq!((menu.width(), menu.height()), (1280, 720));
    assert_ne!(menu.data, round.data, "each rendered driver shows its own game");
    Ok(())
}

/// Pins separate files: every driver of a lockstep writes its own report, which records
/// the lockstep's steps as one call.
#[test]
fn each_driver_of_a_lockstep_writes_its_own_report() -> Result<(), DriveError> {
    let address = free_udp_address()?;
    let order = RunOrder::default();
    let mut game = Lockstep::new([server(address, order.clone())?, client("a", address, order)?]);
    game.step(4)?;
    let folders: Vec<_> = (0..2).map(|i| game[i].out().to_path_buf()).collect();
    assert_ne!(folders[0], folders[1]);
    drop(game);
    for folder in folders {
        let report: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(folder.join("report.json")).unwrap()).unwrap();
        assert_eq!(report["summary"]["frames"], 4);
        let calls: Vec<&str> = report["calls"].as_array().unwrap().iter().map(|c| c["call"].as_str().unwrap()).collect();
        assert_eq!(calls, ["lockstep step(4)"]);
    }
    Ok(())
}
