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
//! canonical mode: a keystroke would wait for Enter and the shell would never
//! see the byte that is still in the host's line discipline.
//!
//! ## Why `stty`
//!
//! `std` does not expose a terminal's `termios`, and this crate takes no
//! dependency to reach it.  `stty` is the host's own control for those
//! settings, present wherever a serial console is: this runs it with this
//! process's stdin, saves the settings it prints, and puts them back on drop.
//! A host without `stty`, or one whose stdin is not a terminal, is answered
//! with no guard and the mode it already had.
//!
//! ## What raw means here
//!
//! No line buffering, no host editing, no echo, no signal keys: one keystroke
//! is one byte for the guest, and the guest writes the character back.  The
//! settings are named one flag at a time rather than as `raw`, because a
//! `stty` that does not implement the bundled name would fail silently and
//! leave the terminal canonical; after they are set the result is **read
//! back**, and a terminal that stayed canonical says so on stderr rather than
//! leaving a person to wonder why their typing is invisible.

/// The terminal's settings, restored when this guard drops.
pub(crate) struct Terminal {
    saved: Option<String>,
}

impl Terminal {
    /// Put this process's terminal in raw mode, answering its restorer.
    pub(crate) fn raw() -> Self {
        let Some(saved) = stty(&["-g"]) else {
            eprintln!(
                "xtask: stdin is not a terminal this process can read settings from; \
                 typing will arrive a line at a time"
            );
            return Self { saved: None };
        };
        let _ = stty(&[
            "-icanon", "-echo", "-isig", "-ixon", "-icrnl", "-opost", "min", "1", "time", "0",
        ]);
        if !canonical_off() {
            // A `stty` that grouped the flags itself under `raw` but not the
            // individual names, or one that ignored them: try the name the
            // host documents, and read the result back either way.
            let _ = stty(&["raw", "-echo"]);
        }
        if !canonical_off() {
            eprintln!("xtask: the terminal stayed canonical; typing will arrive a line at a time");
        }
        Self { saved: Some(saved) }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        if let Some(saved) = self.saved.as_deref() {
            let _ = stty(&[saved]);
        }
    }
}

/// Whether the settings read back as canonical with no echo.
fn canonical_off() -> bool {
    stty(&["-a"])
        .map(|all| all.contains("-icanon") && all.contains("-echo"))
        .unwrap_or(false)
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
