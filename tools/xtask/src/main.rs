//! tools/xtask/src/main.rs
//!
//! The command line, and the things it can ask for.
//!
//! ## The files
//!
//! | File | What it holds |
//! |---|---|
//! | [`mod@machine`] | the triple, the emulator, the arguments that describe a machine |
//! | [`mod@build`] | building an image and booting it |
//! | [`mod@gate`] | what a boot must print, and the matchers that decide it |
//! | [`mod@justfile`] | the justfile rule: every recipe is one command alias |
//! | [`mod@terminal`] | the host terminal an interactive boot owns |
//! | this file | the CLI and the dispatch |
//!
//! The split is by subject, and the subject that made it necessary is the
//! gate's: a list of every line a machine's boot must print is six hundred
//! lines of its own, and a reader asking how an image is built should not have
//! to scroll past it.
//!
//! ## Why this is Rust and not a script
//!
//! Thirty-odd `scripts/check-*.sh`, each the same shape, build, start QEMU,
//! capture the log, grep for a line, has a fine shape and the wrong medium.  An
//! assertion written as a `grep` is a string in a shell, and the only way to
//! know whether it can fail is to break the kernel and boot it.

mod build;
mod gate;
mod hotplug;
mod justfile;
mod machine;
mod terminal;

use std::path::PathBuf;

use anyhow::Result;
use clap::Parser;

use crate::build::SystestSuite;
use crate::build::build;
use crate::build::run;
use crate::build::run_shell;
use crate::gate::check;
use crate::gate::check_load;
use crate::gate::check_shell;
use crate::gate::check_systest;
use crate::hotplug::hotplug;
use crate::justfile::check_justfile;
use crate::machine::Machine;

#[derive(Parser)]
#[command(about = "Build, boot and check the Protofire images")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(clap::Subcommand)]
enum Commands {
    /// Build one machine's image.
    Build {
        #[arg(long, value_enum, default_value = "x86_64")]
        machine: Machine,
        #[arg(long, default_value = "debug")]
        profile: String,
    },
    /// Boot one machine's image and keep its serial output.
    Run {
        #[arg(long, value_enum, default_value = "x86_64")]
        machine: Machine,
        #[arg(long, default_value = "debug")]
        profile: String,
        /// How long to let the machine run, in seconds.
        ///
        /// Sixty, and not the fifteen the boot used to get: the boot now
        /// enumerates four disks' worth of controllers, the xHCI one's
        /// port walk and the USB keyboard's reports cost the window the
        /// most, and the shell the gate types at runs ten command lines
        /// before a supervised service takes its own two runs.  A window
        /// the boot finishes inside -- with time left for the keys the
        /// monitor types after it -- is the one a gate can assert in.
        #[arg(long, default_value_t = 60)]
        timeout: u64,
        /// Keep the serial log at this path instead of a temporary file.
        #[arg(long)]
        log: Option<PathBuf>,
    },
    /// Boot the shell as the first program and connect it to this terminal.
    ///
    /// The terminal is QEMU's serial port: the guest reads the line's bytes
    /// with `ReadSerial`, and every machine this tree boots has a UART.  The
    /// session ends on the shell's `exit`; there is no gate deadline.
    Shell {
        #[arg(long, value_enum, default_value = "x86_64")]
        machine: Machine,
        #[arg(long, default_value = "debug")]
        profile: String,
    },
    /// Boot one machine's image and require its first console line.
    Check {
        #[arg(long, value_enum, default_value = "x86_64")]
        machine: Machine,
        #[arg(long, default_value = "debug")]
        profile: String,
        #[arg(long, default_value_t = 60)]
        timeout: u64,
    },
    /// Boot a machine's load program and check its per-case verdicts.
    ///
    /// A separate boot from `check`: four CPUs and a longer deadline, with the
    /// load program as the first process.  The normal boot stays short.
    CheckLoad {
        #[arg(long, value_enum, default_value = "x86_64")]
        machine: Machine,
        #[arg(long, default_value = "debug")]
        profile: String,
        /// How long to let the load run, in seconds.
        #[arg(long, default_value_t = 180)]
        timeout: u64,
    },
    /// Boot the system-test program and check its per-case verdicts.
    ///
    /// Its own boot rather than a step of `check`: the cases are named one at
    /// a time and each has a verdict, while the normal boot's log stays short
    /// and fixed.  `--suite quick` is the p2 list; `full` adds the heavier
    /// p3 cases.
    SystemTest {
        #[arg(long, value_enum, default_value = "x86_64")]
        machine: Machine,
        #[arg(long, default_value = "debug")]
        profile: String,
        #[arg(long, value_enum, default_value = "quick")]
        suite: SystestSuite,
        /// How long to let the cases run, in seconds.
        #[arg(long, default_value_t = 120)]
        timeout: u64,
    },
    /// Boot the interactive shell, type a fixed script, and check its answers.
    ///
    /// The same image and serial terminal as `shell`, with a fixed script and
    /// a deadline so a gate cannot hang on a shell that never reached `exit`.
    CheckShell {
        #[arg(long, value_enum, default_value = "x86_64")]
        machine: Machine,
        #[arg(long, default_value = "debug")]
        profile: String,
        #[arg(long, default_value_t = 120)]
        timeout: u64,
    },
    /// Check that every justfile recipe is a one-line command alias.
    CheckJustfile,
    /// Boot one machine, unplug its USB stick and plug it back.
    ///
    /// Its own command rather than a step of `check`, and the reason is
    /// measured: the unplug compacts the block-device list, so doing it during
    /// a boot changes what a program reports, and waiting for the boot to
    /// finish leaves no tick to drain the controller's event ring.  It also
    /// needs its own time, because the geometry probe a re-insertion triggers
    /// is a SCSI exchange.
    Hotplug {
        #[arg(long, value_enum, default_value = "x86_64")]
        machine: Machine,
        #[arg(long, default_value = "debug")]
        profile: String,
        #[arg(long, default_value_t = 90)]
        timeout: u64,
    },
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Commands::Build { machine, profile } => build(machine, &profile),
        Commands::Run {
            machine,
            profile,
            timeout,
            log,
        } => {
            // `run` streams the serial log while the machine boots, which is
            // the point of the command: a person watching sees progress, not
            // a blank terminal until the deadline.  It has already printed
            // every line by the time it returns, so printing `boot.log` here
            // a second time would show the whole boot twice.  `check` is the
            // command that asserts; this one shows.
            run(machine, &profile, timeout, log.as_deref(), true)?;
            Ok(())
        }
        Commands::Shell { machine, profile } => {
            run_shell(machine, &profile)?;
            Ok(())
        }
        Commands::Check {
            machine,
            profile,
            timeout,
        } => check(machine, &profile, timeout),
        Commands::CheckLoad {
            machine,
            profile,
            timeout,
        } => check_load(machine, &profile, timeout),
        Commands::CheckShell {
            machine,
            profile,
            timeout,
        } => check_shell(machine, &profile, timeout),
        Commands::SystemTest {
            machine,
            profile,
            suite,
            timeout,
        } => check_systest(machine, &profile, timeout, suite),
        Commands::CheckJustfile => check_justfile(),
        Commands::Hotplug {
            machine,
            profile,
            timeout,
        } => hotplug(machine, &profile, timeout),
    }
}
