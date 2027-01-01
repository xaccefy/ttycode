//! Programs in terminals of their own, for the integrated terminal.

use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};

/// Columns, rows, and the size of a cell in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PtySize {
    pub columns: u16,
    pub rows: u16,
    pub cell: (u16, u16),
}

impl PtySize {
    fn raw(self) -> libc::winsize {
        libc::winsize { ws_col: self.columns, ws_row: self.rows, ws_xpixel: self.columns.saturating_mul(self.cell.0), ws_ypixel: self.rows.saturating_mul(self.cell.1) }
    }
}

/// Starts a program with a new terminal as its controlling one. Returns our side of it.
pub fn spawn(mut command: Command, size: PtySize) -> io::Result<(File, Child)> {
    let (mut master, mut slave) = (0, 0);
    let mut raw = size.raw();
    // SAFETY: openpty fills two descriptors, which are owned from here on.
    let (master, slave) = unsafe {
        if libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null_mut(), &mut raw) < 0 {
            return Err(io::Error::last_os_error());
        }
        libc::fcntl(master, libc::F_SETFD, libc::FD_CLOEXEC);
        libc::fcntl(slave, libc::F_SETFD, libc::FD_CLOEXEC);
        (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave))
    };
    command.stdin(Stdio::from(slave.try_clone()?)).stdout(Stdio::from(slave.try_clone()?)).stderr(Stdio::from(slave));
    // SAFETY: only calls that are safe between fork and exec.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                return Err(io::Error::last_os_error());
            }
            for signal in [libc::SIGCHLD, libc::SIGHUP, libc::SIGINT, libc::SIGQUIT, libc::SIGTERM, libc::SIGALRM, libc::SIGPIPE] {
                libc::signal(signal, libc::SIG_DFL);
            }
            Ok(())
        });
    }
    let child = command.spawn()?;
    Ok((File::from(master), child))
}

pub fn resize(master: &File, size: PtySize) {
    let raw = size.raw();
    // SAFETY: TIOCSWINSZ reads one winsize.
    unsafe { libc::ioctl(master.as_raw_fd(), libc::TIOCSWINSZ, &raw) };
}

/// The process group in the foreground of the terminal: what runs in it at the moment.
pub fn foreground(master: &File) -> Option<i32> {
    // SAFETY: takes a descriptor and returns a number.
    let group = unsafe { libc::tcgetpgrp(master.as_raw_fd()) };
    (group > 0).then_some(group)
}

/// The name of a process.
pub fn process_name(pid: i32) -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        // As it was called: some name their threads, and the first of those is what `comm` has.
        let line = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
        let called = String::from_utf8_lossy(line.split(|b| *b == 0).next().unwrap_or_default()).into_owned();
        let name = if called.starts_with('/') { called.rsplit('/').next() } else { called.split(' ').next() };
        match name.filter(|n| !n.is_empty()) {
            Some(name) => Some(name.trim_end_matches(':').to_string()),
            None => std::fs::read_to_string(format!("/proc/{pid}/comm")).ok().map(|n| n.trim_end().to_string()),
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let output = Command::new("ps").args(["-o", "comm=", "-p", &pid.to_string()]).output().ok()?;
        let name = String::from_utf8_lossy(&output.stdout).trim().trim_start_matches('-').to_string();
        (!name.is_empty()).then(|| name.rsplit('/').next().unwrap_or(&name).to_string())
    }
}

/// Whether a shell started something that still runs, other than shells and what draws prompts.
pub fn has_children(pid: i32) -> bool {
    let children = std::fs::read_to_string(format!("/proc/{pid}/task/{pid}/children")).unwrap_or_default();
    children.split_whitespace().filter_map(|c| process_name(c.parse().ok()?)).any(|name| !matches!(name.as_str(), "starship" | "oh-my-posh" | "bash" | "zsh"))
}

/// The folder a process is in.
pub fn process_folder(pid: i32) -> Option<std::path::PathBuf> {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
    }
    #[cfg(not(target_os = "linux"))]
    {
        let output = Command::new("lsof").args(["-a", "-d", "cwd", "-Fn", "-p", &pid.to_string()]).output().ok()?;
        String::from_utf8_lossy(&output.stdout).lines().find_map(|l| l.strip_prefix('n').map(Into::into))
    }
}
