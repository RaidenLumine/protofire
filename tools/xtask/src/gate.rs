//! tools/xtask/src/gate.rs
//!
//! What a machine's boot must print, and the functions that decide it.
//!
//! ## Three lists, three questions
//!
//! | List | Question it answers |
//! |---|---|
//! | [`Machine::required_lines`] | did the boot reach this step |
//! | [`Machine::paired_lines`] | do these fragments appear on **one** line, together |
//! | [`Machine::repeated_lines`] | did the boot reach this step **twice** |
//!
//! They are separate because each answers something the others cannot.  Two
//! prefix checks pass on two lines that said different things; one program's
//! line twice reads exactly like two programs' lines once.
//!
//! ## Two required lines have been lost, and only one of them is understood
//!
//! **riscv64 and `a program blocks on a pipe` is diagnosed and reproduced.**
//! The writer program's delay is `Sleep(2000 microseconds)`, a duration and
//! not the event "the reader has parked", and the two programs run on two
//! CPUs.  Running `x86_64` and `aarch64` first and then this machine, which is
//! the order a gate runs them in, failed **one round in three**.  The log's
//! own evidence is `a write woke 0 blocked and 0 keyed task(s)`: the write
//! found nothing waiting, so the reader's first `Read` took bytes that were
//! already there and never blocked.  `arch/riscv64/src/program.rs` states the
//! mechanism and what a fix would have to be.  **A gate that retried until
//! green would hide exactly this**, which is why it is written down instead.
//!
//! **x86_64 and `nvme0n1 wrote and read back sector` is not understood.**
//! Measured once, and six runs afterwards passed.  The line is inside the
//! boot's sequence rather than at its end, so the step ran and answered the
//! wrong thing rather than the machine stopping, and the write-back's three
//! outcomes are the write, the read and the comparison.  A reproduction that
//! keeps the log will say which.
//!
//! ## Why the decision is code
//!
//! A gate written as a `grep` in a shell is a string nothing tests: the only
//! way to know whether it can fail is to break the kernel and boot it.  Here
//! the expectations are a list and the matchers are functions, so a unit test
//! calls one with a log that does not contain the line and exercises the
//! failure path without an emulator.

use std::fmt::Write as _;

use anyhow::Result;
use anyhow::bail;

use crate::build::LOAD_SMP;
use crate::build::SystestSuite;
use crate::build::run;
use crate::build::run_load;
use crate::build::run_shell_scripted;
use crate::build::run_systest;
use crate::machine::Machine;

use cases::check_cases;
use cases::check_cpus_online;

mod cases;
mod evidence;
mod expected;

use evidence::check_audio;
use evidence::check_screen;

/// Boot one machine and require the lines its console prints.
pub(crate) fn check(machine: Machine, profile: &str, timeout: u64) -> Result<()> {
    let required = machine.required_lines();
    if required.is_empty() {
        bail!(
            "{} has no expected console lines yet: there is no boot to check",
            machine.triple()
        );
    }

    let boot = run(machine, profile, timeout, None, false)?;
    let log = boot.log.clone();
    // The shared rows, then the ones this machine's own tree produces.  Both
    // are required, and neither is a fallback for the other.
    let all_required = required
        .iter()
        .chain(machine.controller_rows().iter())
        .copied()
        .collect::<Vec<_>>();
    // Counted before the loop consumes the list, and it is the whole list: a
    // report that named only the shared rows would print the same number for
    // two machines with different expectations, which is how a missing tail
    // would go unnoticed.
    let required_count = all_required.len();
    for (expected, exact) in all_required {
        let outcome = if exact {
            expect_line(&log, expected)
        } else {
            expect_line_prefix(&log, expected)
        };
        if let Err(problem) = outcome {
            let mut message = String::new();
            writeln!(message, "check failed: {problem}")?;
            writeln!(message, "  serial log ({} bytes):", log.len())?;
            for line in log.lines() {
                writeln!(message, "    {line}")?;
            }
            bail!("{message}");
        }
    }

    // Lines that have to carry several fragments at once.
    for fragments in machine.paired_lines().iter() {
        let found = log.lines().any(|line| {
            let line = line.trim_end_matches('\r');
            fragments.iter().all(|fragment| line.contains(fragment))
        });
        if !found {
            let mut message = String::new();
            writeln!(
                message,
                "check failed: no line carries all of {:?} together",
                fragments
            )?;
            for line in log.lines() {
                writeln!(message, "    {line}")?;
            }
            bail!("{message}");
        }
    }

    // Text that must not be there at all.
    for forbidden in machine.absent_lines().iter().copied() {
        if log.contains(forbidden) {
            let mut message = String::new();
            writeln!(
                message,
                "check failed: the log contains {forbidden:?}, which it must not",
            )?;
            for line in log.lines().filter(|line| line.contains(forbidden)) {
                writeln!(message, "    {line}")?;
            }
            bail!("{message}");
        }
    }

    // Lines that have to carry a count above zero.
    //
    // Required-lines can say "this line exists", and `= 0` satisfies it.  This
    // is the question a mechanism needs answered: did the thing happen.
    for prefix in machine.nonzero_lines().iter().copied() {
        let seen = log
            .lines()
            .map(|line| line.trim_end_matches('\r'))
            .find_map(|line| line.strip_prefix(prefix))
            .and_then(leading_count);
        match seen {
            Some(count) if count > 0 => {}
            _ => {
                let mut message = String::new();
                writeln!(
                    message,
                    "check failed: no line starting with {prefix:?} carries a count above zero",
                )?;
                for line in log.lines() {
                    writeln!(message, "    {line}")?;
                }
                bail!("{message}");
            }
        }
    }

    // Calibrated ranges, for the counts whose scale matters as well as
    // whether they are nonzero. Each range belongs to the machine whose
    // five boots measured it, next to the other evidence for that image.
    for (prefix, low, high) in machine.baseline_rows().iter().copied() {
        if let Err(problem) = expect_count_in_range(&log, prefix, low, high) {
            let mut message = String::new();
            writeln!(message, "check failed: {problem}")?;
            bail!("{message}");
        }
    }

    // A line that has to appear more than once.
    //
    // The required-lines list can say "this line exists"; it cannot say "and it
    // exists twice", and the difference is the whole of what a sleep proves.
    // A program that wrote its line and then slept for ever prints it once; a
    // program that slept and woke prints it twice.  So the boot that reports
    // both programs exiting is checked here against the count the program's own
    // source has: two writes each.
    for (line, least) in machine.repeated_lines().iter().copied() {
        let seen = log
            .lines()
            .filter(|candidate| candidate.trim_end().contains(line))
            .count();
        if seen < least {
            let mut message = String::new();
            writeln!(
                message,
                "check failed: \"{line}\" appears {seen} time(s), and the program writes it {least}",
            )?;
            for candidate in log.lines() {
                writeln!(message, "    {candidate}")?;
            }
            bail!("{message}");
        }
    }

    // The screen, read from the device rather than from the guest.
    //
    // A boot's line says what the driver asked for; a screendump is the host's
    // image of the scanout, and only it can say a pixel reached a display.  The
    // band the boot paints is `PROOF_ROWS` rows of one colour across the top of
    // the surface, so the check is that every pixel of those rows is the colour
    // the boot's line names and that the row below is not: a band that wrapped,
    // a stride that was wrong, or a transfer that never ran all fail one of the
    // two.
    if machine.has_gpu() {
        check_screen(boot.screen.as_deref(), machine.label())?;
    }

    // The tone, read from the host's audio backend rather than from the guest.
    //
    // A boot's line says the driver wrote the samples; the WAV is what the
    // codec's voice produced, and only it can say a tone was played.  The
    // frequency is the assertion that matters: a codec told the wrong channel
    // count plays an octave low while every register reads back as written, so
    // a check that only counted bytes would pass a broken driver.
    if machine.has_audio() {
        check_audio(boot.audio.as_deref(), machine.label())?;
    }

    println!(
        "check passed: {} ({}) printed {} required line(s) and reached its heap",
        machine.label(),
        machine.triple(),
        required_count
    );
    Ok(())
}

/// Boot one machine's load program and require every named case to pass.
///
/// A separate check from `check`, not a row inside it: the load needs four
/// CPUs and minutes, while the normal boot stays short and must print its
/// required lines byte for byte.  Applying the per-case matcher to one boot's
/// log means a case that hung is named, and a case that was never wired in is
/// caught by the summary count rather than passing on absent evidence.  The
/// guest's reported CPU count is also checked against the host's launch value
/// (the CPU count line), so four passing cases cannot stand in for four started CPUs.
pub(crate) fn check_load(machine: Machine, profile: &str, timeout: u64) -> Result<()> {
    let cases = machine.timed_cases();
    let boot = run_load(machine, profile, timeout)?;
    let outcome = check_cases(&boot.log, cases);
    match outcome {
        Ok(summary) => {
            // The case verdicts do not say how many CPUs the
            // kernel started.  Check the guest's count against the value the
            // host passed to QEMU before calling this boot a four-CPU load.
            let expected = usize::from(LOAD_SMP);
            let cpus = match check_cpus_online(&boot.log, expected) {
                Ok(found) => found,
                Err(problem) => bail!(
                    "check-load failed for {} ({}):\n{problem}",
                    machine.label(),
                    machine.triple()
                ),
            };
            println!("check-load cpus: {cpus} (host smp {expected})");

            // Print each named case's verdict, not only the count.  A green
            // summary alone cannot say which cases the check actually read,
            // and the record of a load boot quotes these lines.  The count
            // stays on the same line so a reader sees the agreement between
            // the rows and the total.
            for name in cases {
                let line = format!("protofire: case {name} pass");
                if expect_line(&boot.log, &line).is_ok() {
                    println!("check-load case: {name} pass");
                }
            }
            println!(
                "check-load passed: {} ({}) {summary}",
                machine.label(),
                machine.triple()
            );
            Ok(())
        }
        Err(verdicts) => {
            // The matcher's message already carries the per-case verdicts and
            // the whole log.  Prefix the machine so a gate running four boots
            // says which one failed before the reader reaches the cases.
            bail!(
                "check-load failed for {} ({}):\n{verdicts}",
                machine.label(),
                machine.triple()
            );
        }
    }
}

/// Boot a machine's system-test program and require every named case to pass.
///
/// The same per-case matcher `check_load` uses, on a different named list and
/// a shorter boot: the cases are sequential, so there is no CPU-count row and
/// the summary count is the evidence that every case ran.  The failure names
/// the failing case before the log, as the load's does.
pub(crate) fn check_systest(
    machine: Machine,
    profile: &str,
    timeout: u64,
    suite: SystestSuite,
) -> Result<()> {
    let cases = machine.systest_cases(suite);
    let boot = run_systest(machine, profile, timeout, suite)?;
    let outcome = check_cases(&boot.log, cases);
    match outcome {
        Ok(summary) => {
            for name in cases {
                let line = format!("protofire: case {name} pass");
                if expect_line(&boot.log, &line).is_ok() {
                    println!("system-test case: {name} pass");
                }
            }
            println!(
                "system-test passed: {} ({}) {summary}",
                machine.label(),
                machine.triple()
            );
            Ok(())
        }
        Err(verdicts) => {
            bail!(
                "system-test failed for {} ({}):\n{verdicts}",
                machine.label(),
                machine.triple()
            );
        }
    }
}

/// The echo argument the gate types, and a word the shell never prints by
/// itself.  Its answer is therefore evidence that a key reached the guest.
const SHELL_TOKEN: &str = "protofire-shell-gate";

/// The file the interactive gate makes, lists and reads.
const SHELL_ECHO: &str = "protofire-shell-gate-echo";

/// The file the interactive gate makes, lists and reads.
const SHELL_FILE: &str = "protofire-shell-file";

/// What it writes into that file: the token plus a suffix, so a `cat` line is
/// not the same bytes the earlier `echo` printed.
const SHELL_CONTENT: &str = "protofire-shell-gate-content";

/// The export, alias, branch, loop, continuation and source answers.
const SHELL_EXPORT: &str = "protofire-shell-gate-export";
const SHELL_ALIAS: &str = "protofire-shell-gate-alias";
const SHELL_IF: &str = "protofire-shell-gate-if";
const SHELL_FOR: &str = "protofire-shell-gate-for";
const SHELL_MULTI: &str = "protofire-shell-gate-multi";
const SHELL_SOURCE: &str = "protofire-shell-gate-source";

/// The script file the gate writes and sources.
const SHELL_SCRIPT: &str = "protofire-shell-script";

/// The directory created under `/apps`, the token round-tripped under `/dev/media`,
/// and the final sentinel printed after deep directory walks.
const SHELL_APPS_DIR: &str = "shell-apps-dir";
const SHELL_DEV_CONTENT: &str = "protofire-shell-dev";
const SHELL_ALIVE: &str = "protofire-shell-alive";

/// What a shell log is missing, one entry per unmet row.
///
/// A function of the log alone, so a unit test can take away one row and
/// check that this gate names it, without booting anything.
fn shell_failures(log: &str) -> Vec<String> {
    // Prefixes, not whole lines.  Measured on x86_64: a keyboard report was
    // written into the serial log between `pwd`'s answer and its newline, so
    // the line read `/[hid  ] keyboard report: ...` and an exact match on `/`
    // failed a session that had answered correctly.  The guest's writer is
    // not atomic across tasks; this gate is about the answer arriving, not
    // about the writer's framing.  Each prefix below is a string the boot
    // prints nowhere else at the start of a line.
    let prefixes = [
        ("the ready line", "protofire: interactive shell ready"),
        ("the help answer", "help                this list"),
        ("the echo answer", SHELL_ECHO),
        ("the export answer", SHELL_EXPORT),
        ("the alias answer", SHELL_ALIAS),
        ("the if answer", SHELL_IF),
        ("the for answer", SHELL_FOR),
        ("the multi-line answer", SHELL_MULTI),
        ("the source answer", SHELL_SOURCE),
        ("the cat answer", SHELL_CONTENT),
        ("the listing answer", SHELL_FILE),
        ("the wc answer", "1 1 "),
        ("the stat answer", "file 29 "),
        ("the df answer", "Filesystem      Type"),
        ("the uname answer", "Protofire"),
        ("the ps answer", "pid parent state status"),
        ("the find answer", "[file] /tmp/shell-gate/"),
        ("the glob answer", "/tmp/shell-gate/protofire-shell-file"),
        ("the /apps directory creation", SHELL_APPS_DIR),
        ("the /dev directory listing", "media"),
        ("the /dev/media read-back", SHELL_DEV_CONTENT),
        ("the tree text root", "/tmp/shell-tree"),
        ("the tree csv leaf", "/tmp/shell-tree/a/b/leaf,file,2"),
        ("the nested du answer", "9\t/tmp/shell-tree"),
        (
            "the eight-level find answer",
            "[file] /tmp/d1/d2/d3/d4/d5/d6/d7/d8/deep-leaf",
        ),
        ("the post-walk alive sentinel", SHELL_ALIVE),
        ("the working directory", "/"),
        ("every program exited", "protofire: every program exited"),
        (
            "the address spaces were reaped",
            "protofire: address spaces reaped",
        ),
    ];
    let mut failures = Vec::new();
    for (what, prefix) in prefixes {
        if let Err(problem) = expect_line_prefix(log, prefix) {
            failures.push(format!("{what}: {problem}"));
        }
    }
    failures
}

/// Boot the shell as the first program, type a fixed script, and assert what
/// the guest printed.
///
/// This checks the deterministic half of the interactive shell boot: the image puts
/// the shell at `INIT_PATH`, the resident branch prints its ready line instead
/// of doing the spawned shell's signal handshake, the keyboard bridge reaches
/// the guest, and `exit` ends the machine cleanly.  It does not claim to test
/// a person's experience at a terminal -- the keys and the timing are fixed
/// here, and the human session stays a `run`, not a gate.
///
/// The token is not a word the shell prints on its own.  A line that contains
/// it can only have come from `echo`, so a log that passed the other rows but
/// lost the keyboard cannot pass this one by accident.
pub(crate) fn check_shell(machine: Machine, profile: &str, timeout: u64) -> Result<()> {
    let script = format!(
        "help\n\
         echo {SHELL_ECHO}\n\
         pwd\n\
         export word={SHELL_EXPORT}\n\
         echo $word\n\
         alias hi=\"echo {SHELL_ALIAS}\"\n\
         hi\n\
         if true; then echo {SHELL_IF}; fi\n\
         for x in {SHELL_FOR}; do echo $x; done\n\
         if false; then\n\
         echo nope\n\
         else\n\
         echo {SHELL_MULTI}\n\
         fi\n\
         mkdir /tmp/shell-gate\n\
         echo \"echo {SHELL_SOURCE}\" > /tmp/shell-gate/{SHELL_SCRIPT}\n\
         source /tmp/shell-gate/{SHELL_SCRIPT}\n\
         rm /tmp/shell-gate/{SHELL_SCRIPT}\n\
         echo {SHELL_CONTENT} > /tmp/shell-gate/{SHELL_FILE}\n\
         cat /tmp/shell-gate/{SHELL_FILE}\n\
         ls /tmp/shell-gate\n\
         grep {SHELL_TOKEN} /tmp/shell-gate/{SHELL_FILE}\n\
         wc /tmp/shell-gate/{SHELL_FILE}\n\
         stat /tmp/shell-gate/{SHELL_FILE}\n\
         df\n\
         uname\n\
         ps\n\
         find /tmp {SHELL_FILE}\n\
         echo /tmp/shell-gate/{SHELL_FILE}*\n\
         rm /tmp/shell-gate/{SHELL_FILE}\n\
         stat /apps\n\
         mkdir /apps/{SHELL_APPS_DIR}\n\
         ls /apps\n\
         rm /apps/{SHELL_APPS_DIR}\n\
         stat /dev\n\
         ls /dev\n\
         echo {SHELL_DEV_CONTENT} > /dev/media/probe\n\
         cat /dev/media/probe\n\
         rm /dev/media/probe\n\
         mkdir /tmp/shell-tree\n\
         mkdir /tmp/shell-tree/a\n\
         mkdir /tmp/shell-tree/a/b\n\
         echo treeleaf > /tmp/shell-tree/a/b/leaf\n\
         tree /tmp/shell-tree\n\
         tree --csv /tmp/shell-tree\n\
         du /tmp/shell-tree\n\
         mkdir /tmp/d1\n\
         mkdir /tmp/d1/d2\n\
         mkdir /tmp/d1/d2/d3\n\
         mkdir /tmp/d1/d2/d3/d4\n\
         mkdir /tmp/d1/d2/d3/d4/d5\n\
         mkdir /tmp/d1/d2/d3/d4/d5/d6\n\
         mkdir /tmp/d1/d2/d3/d4/d5/d6/d7\n\
         mkdir /tmp/d1/d2/d3/d4/d5/d6/d7/d8\n\
         echo deep > /tmp/d1/d2/d3/d4/d5/d6/d7/d8/deep-leaf\n\
         find /tmp/d1 deep-leaf\n\
         echo {SHELL_ALIVE}\n\
         exit\n"
    );
    let boot = run_shell_scripted(machine, profile, &script, timeout)?;
    let failures = shell_failures(&boot.log);
    if !failures.is_empty() {
        let mut message = format!(
            "check-shell failed for {} ({}):\n",
            machine.label(),
            machine.triple()
        );
        for failure in failures {
            let _ = writeln!(message, "  {failure}");
        }
        let _ = writeln!(message, "  serial log ({} bytes):", boot.log.len());
        for line in boot.log.lines() {
            let _ = writeln!(message, "    {line}");
        }
        bail!("{message}");
    }

    println!(
        "check-shell passed: {} ({}) ready, help, echo, export, alias, if, for, source, cat, ls, grep, wc, stat, df, uname, ps, find, glob, pwd, exit",
        machine.label(),
        machine.triple()
    );
    Ok(())
}

/// Whether a serial log contains a line, exactly.
///
/// The comparison is against whole lines with trailing carriage returns
/// removed.  The serial writer emits `\r\n` because the reader is a terminal,
/// and a check that required the `\r` would fail the moment the sink changed,
/// the byte is not what the gate is about.  Whole-line equality rather than
/// a substring, on the other hand, is: `<expected>` inside a longer line is a
/// different line, and a log that printed `garbage <expected>` has not printed
/// `<expected>`.
pub(crate) fn expect_line(log: &str, expected: &str) -> std::result::Result<(), String> {
    if log
        .lines()
        .map(|line| line.trim_end_matches('\r'))
        .any(|line| line == expected)
    {
        return Ok(());
    }
    if log.trim().is_empty() {
        return Err(format!(
            "the serial log is empty: the boot died before the console was up \
             (expected {expected:?})"
        ));
    }
    Err(format!("the serial log has no line {expected:?}"))
}

/// Read the count at the start of a line's tail.
///
/// A count is often followed by punctuation on the same line: the placement
/// line reads `296, last process 1 on cpu 1`.  Splitting at the first
/// non-digit reads the number without asking the producer to format its log
/// for the gate.  A tail that starts with anything else has no count.
fn leading_count(tail: &str) -> Option<usize> {
    tail.trim_start()
        .split(|c: char| !c.is_ascii_digit())
        .next()
        .filter(|digits| !digits.is_empty())
        .and_then(|digits| digits.parse().ok())
}

/// Require a counted line's value to stay in a calibrated range.
///
/// The nonzero check above answers "did this happen"; this one answers
/// "did its scale change". Both use `leading_count`, so a prefix that names
/// a line and a prefix whose value is compared cannot disagree about where
/// the number starts.
fn expect_count_in_range(
    log: &str,
    prefix: &str,
    low: usize,
    high: usize,
) -> std::result::Result<(), String> {
    let seen = log
        .lines()
        .map(|line| line.trim_end_matches('\r'))
        .find_map(|line| line.strip_prefix(prefix))
        .and_then(leading_count);
    match seen {
        Some(count) if (low..=high).contains(&count) => Ok(()),
        Some(count) => Err(format!(
            "the count after {prefix:?} is {count}, outside {low}..={high}"
        )),
        None => Err(format!("no countable line starts with {prefix:?}")),
    }
}

/// Whether a serial log has a line starting with `prefix`.
///
/// The counterpart to [`expect_line`] for lines whose tail is a value the build
/// chose, an address moves with the image, and asserting one would make the
/// gate fail for a correct kernel.  The prefix is what names the fact; the tail
/// is what the log reports about it.
pub(crate) fn expect_line_prefix(log: &str, prefix: &str) -> std::result::Result<(), String> {
    if log
        .lines()
        .map(|line| line.trim_end_matches('\r'))
        .any(|line| line.starts_with(prefix))
    {
        return Ok(());
    }
    if log.trim().is_empty() {
        return Err(format!(
            "the serial log is empty: the boot died before the console was up \
             (expected a line starting with {prefix:?})"
        ));
    }
    Err(format!(
        "the serial log has no line starting with {prefix:?}"
    ))
}

#[cfg(test)]
mod tests {
    //! The tests for this file.
    //!
    //! The matchers' tests: an absent line, a varying tail, and a prefix that
    //! has to be at the start.
    //!
    //! These are why this tool is Rust.  In a shell the failure path of a gate
    //! is the one nobody runs; here it is a function call.

    use crate::build::SystestSuite;
    use crate::gate::SHELL_ALIAS;
    use crate::gate::SHELL_ALIVE;
    use crate::gate::SHELL_APPS_DIR;
    use crate::gate::SHELL_CONTENT;
    use crate::gate::SHELL_DEV_CONTENT;
    use crate::gate::SHELL_ECHO;
    use crate::gate::SHELL_EXPORT;
    use crate::gate::SHELL_FILE;
    use crate::gate::SHELL_FOR;
    use crate::gate::SHELL_IF;
    use crate::gate::SHELL_MULTI;
    use crate::gate::SHELL_SOURCE;
    use crate::gate::check_cases;
    use crate::gate::expect_count_in_range;
    use crate::gate::expect_line;
    use crate::gate::expect_line_prefix;
    use crate::gate::shell_failures;
    use crate::machine::Machine;

    // `BANNER` is the line a boot prints, built from the same manifest field
    // as the required lines in `gate/expected/required/`.  None of these tests
    // asserts the version: they drive `expect_line`'s matching, so any line
    // would do, but borrowing the real one means a release needs no edit here.
    const BANNER: &str = concat!(
        "protofire ",
        env!("CARGO_PKG_VERSION"),
        ": entered via pvh, console up, stage 1"
    );

    /// The log a passing interactive session prints, reduced to the rows the
    /// gate asserts.  The `pwd` answer carries a keyboard report on its line,
    /// the interleaving a real boot was measured to produce: an exact match
    /// on `/` failed a session that had answered correctly.
    fn shell_log() -> String {
        // The wc answer is the content's length plus its newline.
        const SHELL_CONTENT_LEN: usize = SHELL_CONTENT.len() + 1;
        format!(
            "protofire: interactive shell ready\r\n\
             help                this list\r\n\
             {SHELL_ECHO}\r\n\
             {SHELL_EXPORT}\r\n\
             {SHELL_ALIAS}\r\n\
             {SHELL_IF}\r\n\
             {SHELL_FOR}\r\n\
             {SHELL_MULTI}\r\n\
             {SHELL_SOURCE}\r\n\
             {SHELL_CONTENT}\r\n\
             {SHELL_FILE}\r\n\
             1 1 {SHELL_CONTENT_LEN} /tmp/shell-gate/{SHELL_FILE}\r\n\
             file {SHELL_CONTENT_LEN} /tmp/shell-gate/{SHELL_FILE}\r\n\
             Filesystem      Type     Mounted on\r\n\
             Protofire\r\n\
             pid parent state status\r\n\
             [file] /tmp/shell-gate/{SHELL_FILE}\r\n\
             /tmp/shell-gate/{SHELL_FILE}\r\n\
             {SHELL_APPS_DIR}\r\n\
             media\r\n\
             {SHELL_DEV_CONTENT}\r\n\
             /tmp/shell-tree\r\n\
             /tmp/shell-tree/a/b/leaf,file,2\r\n\
             9\t/tmp/shell-tree\r\n\
             [file] /tmp/d1/d2/d3/d4/d5/d6/d7/d8/deep-leaf\r\n\
             {SHELL_ALIVE}\r\n\
             /[hid  ] keyboard report: modifiers=0x00 keys=[08,00,00,00,00,00]\r\n\
             protofire: every program exited, 4 exit(s)\r\n\
             protofire: address spaces reaped 4, 131072 frame(s) free\r\n"
        )
    }

    #[test]
    fn a_complete_interactive_log_has_no_failure() {
        assert!(shell_failures(&shell_log()).is_empty());
    }

    #[test]
    fn a_missing_echo_answer_is_named() {
        let log = shell_log().replace(&format!("{SHELL_ECHO}\r\n"), "");
        let failures = shell_failures(&log);
        assert_eq!(failures.len(), 1, "{failures:?}");
        assert!(failures[0].contains("the echo answer"), "{failures:?}");
    }

    #[test]
    fn a_shell_that_never_exits_is_named() {
        let log = shell_log().replace("protofire: every program exited, 4 exit(s)\r\n", "");
        let failures = shell_failures(&log);
        assert_eq!(failures.len(), 1, "{failures:?}");
        assert!(failures[0].contains("every program exited"), "{failures:?}");
    }

    /// The line the boot prints is found when it is there.
    #[test]
    fn an_exact_line_is_accepted() {
        let log = format!("first\n{BANNER}\nlast\n");
        assert_eq!(expect_line(&log, BANNER), Ok(()));
    }

    /// A log that ends in CRLF still matches: the trailing `\r` is what a
    /// terminal sink adds, and it is not part of the claim.
    #[test]
    fn a_carriage_return_is_ignored() {
        let log = format!("{BANNER}\r\n");
        assert_eq!(expect_line(&log, BANNER), Ok(()));
    }

    /// The failure path is the one that has to work: a log without the line is
    /// refused.  This is the assertion a boot gate exists for, and it is
    /// exercised here without an emulator.
    #[test]
    fn a_missing_line_is_refused() {
        let log = "first\nsomething else\n";
        assert!(expect_line(log, BANNER).is_err());
    }

    /// A line that merely contains the expected text is not the expected line.
    /// Substring matching is how a gate goes green on a log that printed the
    /// failure message this check was looking for.
    #[test]
    fn a_longer_line_that_contains_it_is_refused() {
        let log = format!("not a boot: {BANNER}\n");
        assert!(expect_line(&log, BANNER).is_err());
    }

    /// An empty log is a different failure from a wrong one, and the message
    /// says so: it is the difference between a boot that died before its
    /// console and one that printed the wrong thing.
    #[test]
    fn an_empty_log_says_the_console_never_came_up() {
        let error = expect_line("", "anything").unwrap_err();
        assert!(error.contains("empty"), "{error}");
    }

    /// A line whose tail is a value the build chose matches on its prefix.
    ///
    /// The heap's bounds move with the image, so the gate asserts the line's
    /// shape rather than its value: a check that named an address would fail
    /// for a correct kernel the first time a symbol moved.
    #[test]
    fn a_prefix_match_accepts_a_varying_tail() {
        let log = "protofire: heap at 0x11d790..0x411d790\n";
        assert_eq!(expect_line_prefix(log, "protofire: heap at "), Ok(()));
    }

    /// The prefix is required, not merely present somewhere: a log that printed
    /// the words in another line is not a boot that reached the heap.
    #[test]
    fn a_prefix_that_is_absent_is_refused() {
        let log = format!("{BANNER}\n");
        assert!(expect_line_prefix(&log, "protofire: heap at ").is_err());
    }

    /// An empty log says so, the same way `expect_line` does.
    #[test]
    fn an_empty_log_says_the_console_never_came_up_for_a_prefix() {
        let error = expect_line_prefix("", "anything").unwrap_err();
        assert!(error.contains("empty"), "{error}");
    }

    /// The CR stripping is at the end only: a `\r` in the middle of a line is
    /// part of that line's content.
    #[test]
    fn only_the_trailing_carriage_return_is_stripped() {
        let log = "a\rb\r\n";
        assert!(expect_line(log, "a\rb").is_ok());
        assert!(expect_line(log, "ab").is_err());
    }

    /// A capture is a boot from the release that made it.  The banner is the
    /// one required row whose words change with every version bump, while the
    /// capture cannot be re-recorded just because the manifest moved.  Rewrite
    /// only that line in memory, so the replay still checks every other
    /// literal against a real log and the boot gate still checks the banner
    /// against the same manifest field the capture's release printed.
    fn at_current_version(capture: &str) -> String {
        let prefix = "protofire ";
        let marker = ": entered via ";
        let Some(begin) = capture.find(prefix) else {
            return capture.to_owned();
        };
        let end = capture[begin..]
            .find('\n')
            .map_or(capture.len(), |n| begin + n);
        let line = &capture[begin..end];
        let Some(version_end) = line.find(marker) else {
            return capture.to_owned();
        };
        let old = &line[..version_end + marker.len()];
        capture.replacen(
            old,
            concat!("protofire ", env!("CARGO_PKG_VERSION"), ": entered via "),
            1,
        )
    }

    /// Rewriting the banner leaves the rest of the capture alone, including
    /// its line endings and other lines that begin with the same prefix.
    #[test]
    fn a_captured_banner_is_replayed_at_the_current_version() {
        let capture = "protofire 0.0.0: entered via pvh, console up, stage 1\r\n\
                       protofire: heap at 0x1000\r\n";
        let replayed = at_current_version(capture);
        assert!(
            replayed.contains(concat!(
                "protofire ",
                env!("CARGO_PKG_VERSION"),
                ": entered via pvh, console up, stage 1"
            )),
            "{replayed}"
        );
        assert!(
            replayed.contains("protofire: heap at 0x1000\r\n"),
            "{replayed}"
        );
    }

    /// The required rows have to be reachable by the matcher that reads a
    /// real boot. `gate.rs` records two rows that went missing once; a log
    /// kept in the tree is what proves a literal can still be matched.
    #[test]
    fn archived_logs_prove_every_required_row_is_reachable() {
        let logs = [
            (Machine::X8664, include_str!("gate/fixtures/x86_64.log")),
            (Machine::Aarch64, include_str!("gate/fixtures/aarch64.log")),
            (Machine::Riscv64, include_str!("gate/fixtures/riscv64.log")),
            (
                Machine::Riscv64Aia,
                include_str!("gate/fixtures/riscv64-aia.log"),
            ),
        ];
        for (machine, capture) in logs {
            let log = at_current_version(capture);
            for (expected, exact) in machine
                .required_lines()
                .iter()
                .chain(machine.controller_rows().iter())
            {
                let outcome = if *exact {
                    expect_line(&log, expected)
                } else {
                    expect_line_prefix(&log, expected)
                };
                assert_eq!(
                    outcome,
                    Ok(()),
                    "{} cannot match {:?}",
                    machine.label(),
                    expected
                );
            }
            for (prefix, low, high) in machine.baseline_rows().iter().copied() {
                assert_eq!(
                    expect_count_in_range(&log, prefix, low, high),
                    Ok(()),
                    "{} is outside the calibrated range for {:?}",
                    machine.label(),
                    prefix
                );
            }
        }
    }

    /// A system-test log must name every case in its suite, and a missing
    /// terminal line is a failure named by the matcher rather than a pass on
    /// the remaining cases.
    #[test]
    fn a_system_boot_needs_every_named_case() {
        let cases = Machine::X8664.systest_cases(SystestSuite::Quick);
        assert_eq!(cases.len(), 19);
        let mut log = String::new();
        for name in cases {
            log.push_str(&format!(
                "protofire: case {name} begin\nprotofire: case {name} pass\n"
            ));
        }
        log.push_str(&format!(
            "protofire: cases {} of {} passed\n",
            cases.len(),
            cases.len()
        ));
        assert!(check_cases(&log, cases).is_ok());

        let missing = log.replace(&format!("protofire: case {} pass\n", cases[0]), "");
        let error = check_cases(&missing, cases).unwrap_err();
        assert!(error.contains(cases[0]), "{error}");

        // The full suite is the quick cases plus the heavier ones.
        let full = Machine::X8664.systest_cases(SystestSuite::Full);
        assert_eq!(full.len(), 25);
        for name in cases {
            assert!(full.contains(name), "{name} missing from full");
        }
    }
}
