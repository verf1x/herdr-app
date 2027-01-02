//! The first line is separate from requests. Neither credentials nor their
//! contents belong in saved calls, environment variables or diagnostics.
use crate::local::Stream;
use std::io::{self, Read, Write};
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

/// One private line for this run, even for callers without a window.
pub type Opening = [u8; 33];

/// Read it after connecting. A missing or unreadable file is never a
/// reason to send a request without introducing ourselves.
pub fn opening(socket: &Path) -> io::Result<Opening> {
    #[cfg(windows)]
    let mut file = crate::private::open_read(&socket.with_extension("key"))?;
    #[cfg(unix)]
    let mut file = std::fs::File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(socket.with_extension("key"))?;
    let meta = file.metadata()?;
    // SAFETY: getuid takes no arguments and cannot fail.
    #[cfg(unix)]
    if !meta.is_file()
        || meta.nlink() != 1
        || meta.uid() != unsafe { libc::getuid() }
        || meta.mode() & 0o077 != 0
    {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let mut line = [0; 33];
    if meta.len() != line.len() as u64 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    file.read_exact(&mut line)?;
    if line[32] != b'\n' || !line[..32].iter().all(u8::is_ascii_hexdigit) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(line)
}

pub fn connect(socket: impl AsRef<Path>) -> io::Result<Stream> {
    let socket = socket.as_ref();
    let mut stream = Stream::connect(socket)?;
    introduce(socket, &mut stream)?;
    Ok(stream)
}

fn introduce(socket: &Path, stream: &mut Stream) -> io::Result<()> {
    stream.write_all(&opening(socket)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local::Listener;
    use std::net::Shutdown;
    #[cfg(unix)]
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn a_missing_redirected_shared_or_malformed_key_sends_nothing() -> io::Result<()> {
        let home = tempfile::tempdir()?;
        let socket = home.path().join("engine");
        let listener = Listener::bind(&socket)?;
        let key = socket.with_extension("key");
        let valid = b"0102030405060708090a0b0c0d0e0f10\n";
        let silent = || -> io::Result<()> {
            // Winsock can reset a local connection dropped before accept.
            // Keep both ends alive until the peer has observed the exact bytes.
            let mut client = Stream::connect(&socket)?;
            let mut peer = listener.accept()?.0;
            assert!(introduce(&socket, &mut client).is_err());
            client.shutdown(Shutdown::Write)?;
            assert_eq!(peer.read(&mut [0])?, 0);
            Ok(())
        };
        silent()?;
        let other = home.path().join("copy");
        crate::create_private(&other, valid)?;
        #[cfg(unix)]
        {
            symlink(&other, &key)?;
            silent()?;
            std::fs::remove_file(&key)?;
        }
        std::fs::hard_link(&other, &key)?;
        silent()?;
        crate::replace_private(&key, valid)?;
        #[cfg(unix)]
        {
            std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o644))?;
            silent()?;
        }
        for bytes in [&b"short"[..], &[0; 33], &[b'a'; 33], &[b'b'; 34]] {
            crate::replace_private(&key, bytes)?;
            silent()?;
        }
        crate::replace_private(&key, valid)?;
        let client = connect(&socket)?;
        let mut peer = listener.accept()?.0;
        client.shutdown(Shutdown::Write)?;
        let mut bytes = vec![];
        peer.read_to_end(&mut bytes)?;
        assert_eq!(&bytes, valid);
        Ok(())
    }
}
