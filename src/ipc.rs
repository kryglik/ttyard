#[cfg(unix)]
mod platform {
    use std::{
        fs, io,
        os::unix::{
            fs::FileTypeExt,
            net::{UnixListener, UnixStream},
        },
        path::{Path, PathBuf},
    };

    pub type Stream = UnixStream;

    pub struct Listener {
        socket: UnixListener,
        path: PathBuf,
    }

    impl Listener {
        pub fn bind(dir: &Path) -> io::Result<(Self, PathBuf)> {
            let path = dir.join("server.sock");
            match fs::symlink_metadata(&path) {
                Ok(entry) if entry.file_type().is_socket() => fs::remove_file(&path)?,
                Ok(_) => return Err(io::Error::new(io::ErrorKind::AlreadyExists, "server.sock is not a socket")),
                Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                Err(err) => return Err(err),
            }
            let socket = UnixListener::bind(&path)?;
            socket.set_nonblocking(true)?;
            Ok((Self { socket, path: path.clone() }, path))
        }

        pub fn accept(&mut self) -> io::Result<Option<Stream>> {
            match self.socket.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(false)?;
                    Ok(Some(stream))
                }
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => Ok(None),
                Err(err) => Err(err),
            }
        }
    }

    impl Drop for Listener {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.path);
        }
    }

    pub fn connect(path: &Path) -> io::Result<Option<Stream>> {
        match UnixStream::connect(path) {
            Ok(stream) => Ok(Some(stream)),
            Err(err) if matches!(err.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused) => Ok(None),
            Err(err) => Err(err),
        }
    }
}

#[cfg(windows)]
mod platform {
    use std::{
        fs::File,
        io::{self, Read, Write},
        os::windows::{
            ffi::OsStrExt,
            fs::OpenOptionsExt,
            io::{AsRawHandle, FromRawHandle},
        },
        path::{Path, PathBuf},
        ptr::{null, null_mut},
        thread,
        time::{Duration, Instant},
    };
    use windows_sys::Win32::{
        Foundation::{ERROR_BROKEN_PIPE, ERROR_NO_DATA, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, ERROR_PIPE_LISTENING, INVALID_HANDLE_VALUE},
        Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX, SECURITY_IDENTIFICATION},
        System::Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, PIPE_NOWAIT, PIPE_REJECT_REMOTE_CLIENTS, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
            PeekNamedPipe, SetNamedPipeHandleState, WaitNamedPipeW,
        },
    };

    pub struct Stream {
        file: File,
        read_timeout: Duration,
    }

    impl Stream {
        fn new(file: File) -> Self {
            Self { file, read_timeout: Duration::from_secs(5) }
        }

        pub fn set_read_timeout(&mut self, timeout: Option<Duration>) -> io::Result<()> {
            self.read_timeout = timeout.unwrap_or(Duration::MAX);
            Ok(())
        }
    }

    impl Read for Stream {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            if buffer.is_empty() {
                return Ok(0);
            }
            let start = Instant::now();
            loop {
                let mut available = 0;
                // The file owns a connected pipe handle. We only query the queued byte count.
                let ok = unsafe {
                    PeekNamedPipe(self.file.as_raw_handle(), null_mut(), 0, null_mut(), &mut available, null_mut())
                };
                if ok == 0 {
                    let err = io::Error::last_os_error();
                    return if err.raw_os_error() == Some(ERROR_BROKEN_PIPE as i32) { Ok(0) } else { Err(err) };
                }
                if available != 0 {
                    return self.file.read(buffer);
                }
                if start.elapsed() >= self.read_timeout {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                thread::sleep(Duration::from_millis(2));
            }
        }
    }

    impl Write for Stream {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.file.write(bytes)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.file.flush()
        }
    }

    pub struct Listener {
        name: Vec<u16>,
        pending: File,
    }

    impl Listener {
        pub fn bind(_: &Path) -> io::Result<(Self, PathBuf)> {
            let id: String = crate::protocol::random_token()
                .map_err(|err| io::Error::other(err.to_string()))?
                .iter().map(|byte| format!("{byte:02x}")).collect();
            let path = PathBuf::from(format!(r"\\.\pipe\LOCAL\shellkeep-{id}"));
            let name = wide_path(&path);
            let pending = new_instance(&name, FILE_FLAG_FIRST_PIPE_INSTANCE)?;
            Ok((Self { name, pending }, path))
        }

        pub fn accept(&mut self) -> io::Result<Option<Stream>> {
            // The pending instance uses PIPE_NOWAIT until a client arrives.
            let connected = unsafe { ConnectNamedPipe(self.pending.as_raw_handle(), null_mut()) };
            if connected == 0 {
                let err = io::Error::last_os_error();
                match err.raw_os_error().map(|code| code as u32) {
                    Some(ERROR_PIPE_LISTENING) => return Ok(None),
                    Some(ERROR_NO_DATA) => {
                        self.pending = new_instance(&self.name, 0)?;
                        return Ok(None);
                    }
                    Some(ERROR_PIPE_CONNECTED) => {}
                    _ => return Err(err),
                }
            }
            let file = std::mem::replace(&mut self.pending, new_instance(&self.name, 0)?);
            // Once attached, use blocking reads and writes on this instance.
            let ok = unsafe { SetNamedPipeHandleState(file.as_raw_handle(), &PIPE_WAIT, null(), null()) };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Some(Stream::new(file)))
        }
    }

    pub fn connect(path: &Path) -> io::Result<Option<Stream>> {
        let deadline = Instant::now() + Duration::from_millis(250);
        loop {
            let file = File::options()
                .read(true)
                .write(true)
                .security_qos_flags(SECURITY_IDENTIFICATION)
                .open(path);
            match file {
                Ok(file) => return Ok(Some(Stream::new(file))),
                Err(err) if err.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                    let remaining = deadline.saturating_duration_since(Instant::now()).as_millis() as u32;
                    if remaining == 0 {
                        return Ok(None);
                    }
                    let name = wide_path(path);
                    // A concurrent client may have taken the pending instance.
                    if unsafe { WaitNamedPipeW(name.as_ptr(), remaining) } == 0 {
                        return Ok(None);
                    }
                }
                Err(err) if err.kind() == io::ErrorKind::NotFound => {
                    return Ok(None);
                }
                Err(err) => return Err(err),
            }
        }
    }

    fn wide_path(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
    }

    fn new_instance(name: &[u16], flags: u32) -> io::Result<File> {
        // The name is null-terminated and remains valid for the call.
        let handle = unsafe {
            CreateNamedPipeW(name.as_ptr(), PIPE_ACCESS_DUPLEX | flags, PIPE_NOWAIT | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES, 65536, 65536, 0, null())
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // Transfer ownership of the newly created handle to File.
        Ok(unsafe { File::from_raw_handle(handle) })
    }
}

pub use platform::{Listener, Stream, connect};
