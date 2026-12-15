//! Terminal helpers for macOS CLI commands.
use anyhow::{Context, Result};
use std::io::Write as _;

struct EchoGuard {
    fd: libc::c_int,
    saved: libc::termios,
}

impl Drop for EchoGuard {
    fn drop(&mut self) {
        // SAFETY: restore saved termios attributes on the same TTY fd.
        unsafe {
            let _ = libc::tcsetattr(self.fd, libc::TCSANOW, &self.saved);
        }
    }
}

/// Read a line without echo on a POSIX TTY; falls back to a plain read when
/// standard input is redirected.
pub(crate) fn read_hidden(label: &str) -> Result<String> {
    print!("{label}");
    std::io::stdout().flush()?;
    let fd = libc::STDIN_FILENO;
    let is_tty = unsafe { libc::isatty(fd) } == 1;
    let _guard = if is_tty {
        let mut termios = unsafe { std::mem::zeroed::<libc::termios>() };
        if unsafe { libc::tcgetattr(fd, &mut termios) } == 0 {
            let saved = termios;
            termios.c_lflag &= !libc::ECHO;
            if unsafe { libc::tcsetattr(fd, libc::TCSANOW, &termios) } == 0 {
                Some(EchoGuard { fd, saved })
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };
    let mut line = String::new();
    let result = std::io::stdin().read_line(&mut line);
    drop(_guard);
    if is_tty {
        println!();
    }
    result.context("读取密码失败")?;
    Ok(line.trim_end_matches(['\r', '\n']).to_owned())
}
