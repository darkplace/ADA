//! Cross-platform local IPC for single-instance coordination.
//!
//! - On Unix (`#[cfg(unix)]`): uses a Unix domain socket at `path`.
//! - On Windows / non-Unix (`#[cfg(not(unix))]`): binds a loopback TCP listener on `127.0.0.1:0`
//!   and stores `<port> <token>` in a private descriptor file at `path`. Clients authenticate with
//!   `<token>` before sending commands.

use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::path::Path;
use std::time::Duration;

#[cfg(unix)]
use std::os::unix::net::{UnixListener, UnixStream};

#[cfg(not(unix))]
use std::net::{TcpListener, TcpStream};

/// A bound local IPC listener.
pub struct IpcListener {
    #[cfg(unix)]
    inner: UnixListener,
    #[cfg(not(unix))]
    inner: TcpListener,
    #[cfg(not(unix))]
    token: String,
}

/// An accepted or connected local IPC stream.
pub struct IpcStream {
    #[cfg(unix)]
    inner: UnixStream,
    #[cfg(not(unix))]
    inner: TcpStream,
    #[cfg(not(unix))]
    expected_token: Option<String>,
}

impl IpcListener {
    /// Binds a local IPC endpoint at `path`. Returns `ErrorKind::AddrInUse` if `path` already
    /// exists (matching Unix domain socket semantics on all platforms).
    pub fn bind(path: &Path) -> io::Result<Self> {
        #[cfg(unix)]
        {
            let inner = UnixListener::bind(path)?;
            Ok(Self { inner })
        }
        #[cfg(not(unix))]
        {
            let inner = TcpListener::bind(("127.0.0.1", 0))?;
            let port = inner.local_addr()?.port();
            let token = uuid::Uuid::new_v4().to_string();
            let mut file = match crate::platform::fs::create_new_private_file(path) {
                Ok(file) => file,
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                    return Err(io::Error::new(
                        io::ErrorKind::AddrInUse,
                        "IPC endpoint already exists",
                    ));
                }
                Err(err) => return Err(err),
            };
            if let Err(err) = writeln!(file, "{port} {token}") {
                let _ = std::fs::remove_file(path);
                return Err(err);
            }
            Ok(Self { inner, token })
        }
    }

    pub fn set_nonblocking(&self, nonblocking: bool) -> io::Result<()> {
        self.inner.set_nonblocking(nonblocking)
    }

    pub fn accept(&self) -> io::Result<IpcStream> {
        #[cfg(unix)]
        {
            let (inner, _) = self.inner.accept()?;
            Ok(IpcStream { inner })
        }
        #[cfg(not(unix))]
        {
            let (inner, _) = self.inner.accept()?;
            Ok(IpcStream {
                inner,
                expected_token: Some(self.token.clone()),
            })
        }
    }
}

impl IpcStream {
    /// Connects to a local IPC endpoint at `path`.
    pub fn connect(path: &Path) -> io::Result<Self> {
        #[cfg(unix)]
        {
            let inner = UnixStream::connect(path)?;
            Ok(Self { inner })
        }
        #[cfg(not(unix))]
        {
            let text = std::fs::read_to_string(path)?;
            let mut parts = text.split_whitespace();
            let port: u16 = parts
                .next()
                .and_then(|p| p.parse().ok())
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid IPC descriptor"))?;
            let token = parts
                .next()
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing IPC token"))?
                .to_string();
            let mut inner = TcpStream::connect(("127.0.0.1", port))?;
            writeln!(inner, "{token}")?;
            Ok(Self {
                inner,
                expected_token: None,
            })
        }
    }

    pub fn set_read_timeout(&self, dur: Option<Duration>) -> io::Result<()> {
        self.inner.set_read_timeout(dur)
    }

    pub fn set_write_timeout(&self, dur: Option<Duration>) -> io::Result<()> {
        self.inner.set_write_timeout(dur)
    }

    pub fn shutdown(&self, how: Shutdown) -> io::Result<()> {
        self.inner.shutdown(how)
    }

    /// Reads the request payload, verifying the loopback token on non-Unix platforms.
    pub fn read_request(&mut self, max_bytes: usize) -> io::Result<Vec<u8>> {
        let mut buf = Vec::new();
        let mut limited = (&mut self.inner).take(max_bytes as u64);
        limited.read_to_end(&mut buf)?;
        #[cfg(not(unix))]
        {
            if let Some(expected) = &self.expected_token {
                let text = String::from_utf8_lossy(&buf);
                let mut lines = text.splitn(2, '\n');
                let got_token = lines.next().unwrap_or("").trim();
                if got_token != expected {
                    return Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "IPC token mismatch",
                    ));
                }
                return Ok(lines.next().unwrap_or("").as_bytes().to_vec());
            }
        }
        Ok(buf)
    }
}

impl Read for IpcStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.inner.read(buf)
    }
}

impl Write for IpcStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.inner.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

