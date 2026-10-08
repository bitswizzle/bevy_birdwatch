//! Networking helpers for driving networked games.

use std::net::{SocketAddr, UdpSocket};

use crate::DriveError;

/// A UDP address on loopback that no socket was bound to when this returned, for a test's
/// server to bind. It binds port 0 and releases the port the system chose, so another
/// process can take the port before the server binds it, which is rare. Fails with
/// [`DriveError::Io`] when no UDP socket can be bound on loopback.
pub fn free_udp_address() -> Result<SocketAddr, DriveError> {
    let socket = UdpSocket::bind("127.0.0.1:0").map_err(|e| DriveError::Io(format!("cannot find a free UDP port: {e}")))?;
    socket.local_addr().map_err(|e| DriveError::Io(format!("cannot read the free UDP port: {e}")))
}
