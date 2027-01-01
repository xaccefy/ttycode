//! The terminal device: raw mode, its size, and writing to it.

use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::time::{Duration, Instant};

/// The size of the terminal: cells, and pixels when it tells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Size {
    pub cols: u32,
    pub rows: u32,
    /// The size of a cell in pixels.
    pub cell: (u32, u32),
}

impl Size {
    /// The area the cells cover, in pixels.
    pub fn pixels(&self) -> (u32, u32) {
        (self.cols * self.cell.0, self.rows * self.cell.1)
    }
}

pub struct Tty {
    file: File,
    saved: Option<libc::termios>,
}

static RESIZED: AtomicBool = AtomicBool::new(false);
static WAKE: AtomicI32 = AtomicI32::new(-1);
static QUIT: AtomicI32 = AtomicI32::new(0);

extern "C" fn on_signal(signal: libc::c_int) {
    if signal == libc::SIGWINCH {
        RESIZED.store(true, Ordering::SeqCst);
    } else {
        QUIT.store(signal, Ordering::SeqCst);
    }
    let fd = WAKE.load(Ordering::SeqCst);
    if fd >= 0 {
        // SAFETY: write is async-signal-safe, and the descriptor stays open for the whole run.
        unsafe { libc::write(fd, [0u8].as_ptr().cast(), 1) };
    }
}

/// Whether the terminal changed size since the last call.
pub fn take_resized() -> bool {
    RESIZED.swap(false, Ordering::SeqCst)
}

/// The signal that asked the program to end, if any.
pub fn quit_signal() -> Option<i32> {
    match QUIT.load(Ordering::SeqCst) {
        0 => None,
        signal => Some(signal),
    }
}

impl Tty {
    /// Opens the terminal this process runs in.
    pub fn open() -> io::Result<Tty> {
        let path = std::env::var_os("TTYCODE_TTY").unwrap_or_else(|| "/dev/tty".into());
        let file = File::options().read(true).write(true).open(path)?;
        Ok(Tty { file, saved: None })
    }

    pub fn fd(&self) -> RawFd {
        self.file.as_raw_fd()
    }

    /// Turns off echo and line editing until [`Tty::restore`].
    pub fn raw(&mut self) -> io::Result<()> {
        if self.saved.is_some() {
            return Ok(());
        }
        // SAFETY: tcgetattr fills the struct before it is read, on an open descriptor.
        unsafe {
            let mut settings: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(self.fd(), &mut settings) < 0 {
                return Err(io::Error::last_os_error());
            }
            self.saved = Some(settings);
            libc::cfmakeraw(&mut settings);
            settings.c_cc[libc::VMIN] = 1;
            settings.c_cc[libc::VTIME] = 0;
            if libc::tcsetattr(self.fd(), libc::TCSADRAIN, &settings) < 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }

    pub fn restore(&mut self) {
        if let Some(settings) = self.saved.take() {
            // SAFETY: the settings came from tcgetattr on this descriptor.
            unsafe { libc::tcsetattr(self.fd(), libc::TCSAFLUSH, &settings) };
        }
    }

    /// The size in cells, with the pixel size of a cell when the terminal reports one.
    pub fn size(&self) -> io::Result<Size> {
        // SAFETY: ioctl fills the struct before it is read.
        let raw = unsafe {
            let mut raw: libc::winsize = std::mem::zeroed();
            if libc::ioctl(self.fd(), libc::TIOCGWINSZ as _, &mut raw) < 0 {
                return Err(io::Error::last_os_error());
            }
            raw
        };
        let (cols, rows) = (u32::from(raw.ws_col).max(1), u32::from(raw.ws_row).max(1));
        let cell = (u32::from(raw.ws_xpixel) / cols, u32::from(raw.ws_ypixel) / rows);
        Ok(Size { cols, rows, cell })
    }

    pub fn write_all(&self, bytes: &[u8]) -> io::Result<()> {
        (&self.file).write_all(bytes)
    }

    /// Reads what is there within `timeout`; an empty answer means nothing came.
    pub fn read_timeout(&self, buf: &mut [u8], timeout: Duration) -> io::Result<usize> {
        if !readable(self.fd(), timeout)? {
            return Ok(0);
        }
        match (&self.file).read(buf) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => Ok(0),
            other => other,
        }
    }

    /// Writes `query` and collects the answer until `done` finds what it wants in it.
    pub fn ask<T>(
        &self,
        query: &[u8],
        idle: Duration,
        limit: Duration,
        mut done: impl FnMut(&[u8]) -> Option<T>,
    ) -> io::Result<(Vec<u8>, Option<T>)> {
        self.write_all(query)?;
        let started = Instant::now();
        let mut heard = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let left = limit.saturating_sub(started.elapsed()).min(idle);
            if left.is_zero() {
                return Ok((heard, None));
            }
            let read = self.read_timeout(&mut buf, left)?;
            if read == 0 {
                return Ok((heard, None));
            }
            heard.extend_from_slice(&buf[..read]);
            if let Some(found) = done(&heard) {
                return Ok((heard, Some(found)));
            }
        }
    }

    /// Reports `SIGWINCH` and the signals that end a program by writing to `wake`.
    pub fn watch_signals(wake: RawFd) {
        WAKE.store(wake, Ordering::SeqCst);
        // SAFETY: the handler only touches atomics and calls write.
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = on_signal as *const () as usize;
            action.sa_flags = libc::SA_RESTART;
            libc::sigemptyset(&mut action.sa_mask);
            for signal in [libc::SIGWINCH, libc::SIGTERM, libc::SIGHUP, libc::SIGINT] {
                libc::sigaction(signal, &action, std::ptr::null_mut());
            }
        }
    }

    pub fn try_clone(&self) -> io::Result<Tty> {
        Ok(Tty { file: self.file.try_clone()?, saved: None })
    }
}

impl Drop for Tty {
    fn drop(&mut self) {
        self.restore();
    }
}

/// Waits until `fd` can be read.
pub fn readable(fd: RawFd, timeout: Duration) -> io::Result<bool> {
    let mut poll = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
    let ms = timeout.as_millis().min(i32::MAX as u128) as i32;
    // SAFETY: one initialized pollfd is passed with a count of one.
    match unsafe { libc::poll(&mut poll, 1, ms) } {
        n if n < 0 => {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted { Ok(false) } else { Err(error) }
        }
        0 => Ok(false),
        _ => Ok(true),
    }
}
