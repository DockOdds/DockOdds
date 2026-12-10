use std::{
    io::{self, BufRead, BufReader, Write},
    net::{Ipv4Addr, SocketAddr, TcpStream},
    time::Duration,
};

fn main() -> io::Result<()> {
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, 8080));
    let timeout = Duration::from_secs(1);
    let mut stream = TcpStream::connect_timeout(&address, timeout)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    stream.write_all(b"GET /healthz HTTP/1.0\r\nHost: localhost\r\n\r\n")?;
    let mut status = String::new();
    BufReader::new(stream).read_line(&mut status)?;
    if status.split_ascii_whitespace().nth(1) == Some("204") {
        return Ok(());
    }
    Err(io::Error::other("DockOdds is not ready"))
}
