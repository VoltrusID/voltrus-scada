//! Questions on the terminal: passwords without echo, yes/no confirmations.

use std::io::{BufRead, IsTerminal, Write};

use super::client::{CliError, CliResult};

pub fn stdin_is_terminal() -> bool {
    std::io::stdin().is_terminal()
}

/// Read one line from stdin (`--password-stdin`, `--token-stdin`), without
/// the line ending.
pub fn read_stdin_line() -> CliResult<String> {
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    Ok(line.trim_end_matches(['\n', '\r']).to_string())
}

/// Ask a question on stderr and read the answer.
pub fn ask(question: &str) -> CliResult<String> {
    if !stdin_is_terminal() {
        return Err(CliError::usage(format!(
            "{} (no terminal to ask on: pass it as an option)",
            question.trim_end_matches([':', ' '])
        )));
    }
    eprint!("{question}");
    std::io::stderr().flush().ok();
    read_stdin_line()
}

/// Ask for a secret without showing what is typed.
pub fn ask_secret(question: &str) -> CliResult<String> {
    if !stdin_is_terminal() {
        return Err(CliError::usage(format!(
            "{} (no terminal to ask on: use --password-stdin)",
            question.trim_end_matches([':', ' '])
        )));
    }
    eprint!("{question}");
    std::io::stderr().flush().ok();
    let guard = EchoOff::new();
    let line = read_stdin_line();
    drop(guard);
    eprintln!();
    line
}

/// Ask a yes/no question; `yes` (from `--yes`) answers it. Without a
/// terminal and without `--yes` the answer is no, and the caller says how to
/// confirm in a script.
pub fn confirm(question: &str, yes: bool) -> CliResult<bool> {
    if yes {
        return Ok(true);
    }
    if !stdin_is_terminal() {
        return Err(CliError::usage(format!(
            "{question} Not confirmed: there is no terminal to ask on; pass --yes to confirm in a script"
        )));
    }
    eprint!("{question} [y/N] ");
    std::io::stderr().flush().ok();
    let a = read_stdin_line()?;
    Ok(matches!(
        a.trim().to_ascii_lowercase().as_str(),
        "y" | "yes"
    ))
}

/// Turns terminal echo off while alive.
struct EchoOff {
    #[cfg(unix)]
    saved: Option<libc::termios>,
    #[cfg(windows)]
    saved: Option<(windows_sys::Win32::Foundation::HANDLE, u32)>,
}

impl EchoOff {
    #[cfg(unix)]
    fn new() -> Self {
        // SAFETY: tcgetattr/tcsetattr on stdin with a termios we own.
        unsafe {
            let mut t: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(libc::STDIN_FILENO, &mut t) != 0 {
                return Self { saved: None };
            }
            let saved = t;
            t.c_lflag &= !libc::ECHO;
            t.c_lflag |= libc::ECHONL;
            if libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &t) != 0 {
                return Self { saved: None };
            }
            Self { saved: Some(saved) }
        }
    }

    #[cfg(windows)]
    fn new() -> Self {
        use windows_sys::Win32::System::Console::{
            ENABLE_ECHO_INPUT, GetConsoleMode, GetStdHandle, STD_INPUT_HANDLE, SetConsoleMode,
        };
        // SAFETY: console mode calls on the process's own stdin handle.
        unsafe {
            let h = GetStdHandle(STD_INPUT_HANDLE);
            let mut mode: u32 = 0;
            if GetConsoleMode(h, &mut mode) == 0 {
                return Self { saved: None };
            }
            if SetConsoleMode(h, mode & !ENABLE_ECHO_INPUT) == 0 {
                return Self { saved: None };
            }
            Self {
                saved: Some((h, mode)),
            }
        }
    }

    #[cfg(not(any(unix, windows)))]
    fn new() -> Self {
        Self {}
    }
}

impl Drop for EchoOff {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(t) = self.saved {
            // SAFETY: restores the settings read in `new`.
            unsafe {
                libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &t);
            }
        }
        #[cfg(windows)]
        if let Some((h, mode)) = self.saved {
            // SAFETY: restores the mode read in `new`.
            unsafe {
                windows_sys::Win32::System::Console::SetConsoleMode(h, mode);
            }
        }
    }
}
