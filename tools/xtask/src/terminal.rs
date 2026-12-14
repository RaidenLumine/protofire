//! tools/xtask/src/terminal.rs
//!
//! The host terminal, while an interactive boot owns it.
//!
//! ## Why this process sets the mode and QEMU does not
//!
//! QEMU's `-nographic` puts a terminal in raw mode, but only when QEMU owns
//! the terminal it was given.  An interactive boot here gives QEMU the
//! terminal's **input** and a pipe for its output, because this process has to
//! read the guest's last line to know the session ended (the output is teed
//! back to the terminal).  With stdout a pipe, QEMU leaves the terminal in its
//! canonical mode: measured, a person's keystrokes arrived one line at a time,
//! after Enter, and the echo they saw was the shell's, behind the line they
//! had already finished typing.  So the mode is this process's job.
//!
//! ## Why `stty`
//!
//! `no_std` does not reach this crate and a terminal's settings are
//! `termios`, which `std` does not expose.  `stty` is the host's own control
//! for them, present wherever a serial console is: this runs it with this
//! process's stdin, saves the settings it prints, and puts them back on drop.
//! A host without `stty` is answered with no guard and a canonical terminal,
//! which is the behaviour every build had before this module existed.
//!
//! ## What raw means here
//!
//! `raw` is the mode the terminal has to be in for one keystroke to be one
//! byte: no line buffering, no signal keys, no host editing.  `-echo` is the
//! other half: the guest writes the character back, and a host that echoed it
//! too would show every keystroke twice.

/// The terminal's settings, restored when this guard drops.
pub(crate) struct Terminal {
    saved: Option<String>,
}

impl Terminal {
    /// Put this process's terminal in raw mode, answering its restorer.
    pub(crate) fn raw() -> Self {
        let saved = stty(&["-g"]);
        if saved.is_none() {
            return Self { saved: None };
        }
        let _ = stty(&["raw", "-echo"]);
        Self { saved }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        if let Some(saved) = self.saved.as_deref() {
            let _ = stty(&[saved]);
        }
    }
}

/// Run `stty` on this process's stdin, answering its stdout when it succeeds.
///
/// stdin is inherited rather than piped: `stty` acts on the terminal attached
/// to it, and this process's stdin **is** the terminal an interactive boot is
/// reading.  The restore argument is one string with spaces in it, which is
/// how `stty -g` prints the settings and how `stty` takes them back.
fn stty(arguments: &[&str]) -> Option<String> {
    let output = std::process::Command::new("stty")
        .args(arguments)
        .stdin(std::process::Stdio::inherit())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).trim().to_string())
}
