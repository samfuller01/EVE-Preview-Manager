use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixStream};

use anyhow::Result;
use x11rb::rust_connection::{DefaultStream, RustConnection};
use x11rb_protocol::parse_display::{ConnectAddress, parse_display};
use x11rb_protocol::xauth::get_auth;

pub fn connect() -> Result<(RustConnection, usize)> {
    let error = match x11rb::connect(None) {
        Ok(connection) => return Ok(connection),
        Err(error) => error,
    };

    // Some Xwayland sessions expose only an abstract Unix socket. x11rb
    // tries the filesystem socket and TCP, so try the abstract name here.
    let display = parse_display(None)?;
    for address in display.connect_instruction() {
        let ConnectAddress::Socket(path) = address else {
            continue;
        };
        let address = SocketAddr::from_abstract_name(path.as_bytes())?;
        let Ok(stream) = UnixStream::connect_addr(&address) else {
            continue;
        };

        let (stream, (family, address)) = DefaultStream::from_unix_stream(stream)?;
        let (auth_name, auth_data) =
            get_auth(family, &address, display.display)?.unwrap_or_default();
        let screen = usize::from(display.screen);
        let conn =
            RustConnection::connect_to_stream_with_auth_info(stream, screen, auth_name, auth_data)?;
        return Ok((conn, screen));
    }
    Err(error.into())
}
