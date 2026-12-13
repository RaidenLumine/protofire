//! tools/xtask/src/gate/cases.rs
//!
//! The per-case verdicts of one load boot.
//!
//! The other gate lists ask questions about a whole log: did a line appear,
//! did it carry a count, did two fragments share a line.  A load boot asks a
//! different one -- of the cases it named, which ones reached a verdict, and
//! did each verdict say pass.  One case that hangs before its last line is a
//! different failure from one that answered wrong, and a wall of log text
//! does not tell a reader which.
//!
//! The vocabulary is fixed in RFC 0032.  A case writes one begin line and
//! exactly one terminal line (pass, or fail with a reason token), each in a
//! single debug write so another task cannot interleave a verdict.  After all
//! cases terminate the program writes one summary line with the count that
//! ran and the count it expected.  This module reads those lines and gives
//! every named case a verdict before it reports a failure.
//!
//! The load writes one CPU count line as well (RFC 0034).  The host compares
//! it with the CPUs it started, so a kernel that came up with fewer cannot
//! pass on case verdicts alone.

use std::fmt::Write as _;

/// The state one named case reached in the log.
#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Pass,
    Fail,
    Missing,
    Duplicated,
    NoBegin,
}

/// One named case's verdict, with the reason token if it failed.
struct CaseVerdict {
    name: String,
    state: State,
    reason: Option<String>,
}

impl CaseVerdict {
    /// The one-line rendering the failure message carries for this case.
    fn render(&self) -> String {
        match self.state {
            State::Pass => format!("  {}: pass", self.name),
            State::Fail => format!(
                "  {}: fail {}",
                self.name,
                self.reason.as_deref().unwrap_or("unknown")
            ),
            State::Missing => format!("  {}: began but wrote no terminal line", self.name),
            State::Duplicated => format!("  {}: wrote more than one terminal line", self.name),
            State::NoBegin => format!("  {}: no begin line", self.name),
        }
    }

    fn problem(&self) -> Option<String> {
        match self.state {
            State::Pass => None,
            State::Fail => Some(format!(
                "case {} failed with reason {}",
                self.name,
                self.reason.as_deref().unwrap_or("unknown")
            )),
            State::Missing => Some(format!("case {} wrote no terminal line", self.name)),
            State::Duplicated => Some(format!(
                "case {} wrote more than one terminal line",
                self.name
            )),
            State::NoBegin => Some(format!("case {} never began", self.name)),
        }
    }
}

/// The counts the summary line reports.
type Summary = Option<(usize, usize)>;

/// Read the summary line, `protofire: cases <ran> of <expected> passed`.
fn read_summary(lines: &[&str]) -> Summary {
    lines.iter().find_map(|line| {
        let tail = line.strip_prefix("protofire: cases ")?;
        let (ran, rest) = tail.split_once(" of ")?;
        let (expected, end) = rest.split_once(" passed")?;
        if !end.is_empty() {
            return None;
        }
        Some((ran.parse().ok()?, expected.parse().ok()?))
    })
}

/// Check one boot log against the named cases.
///
/// Returns the verdict summary on success.  On failure the error names every
/// case and its verdict -- so a reader sees which cases passed before the one
/// that did not -- then the summary, the reason, and the whole log in that
/// order.  The log is evidence appended after the answer, never instead of it.
pub(crate) fn check_cases(log: &str, cases: &[&str]) -> std::result::Result<String, String> {
    let lines: Vec<&str> = log
        .lines()
        .map(|line| line.trim_end_matches('\r'))
        .collect();
    let mut verdicts = Vec::with_capacity(cases.len());

    for name in cases {
        let begin = format!("protofire: case {name} begin");
        let pass = format!("protofire: case {name} pass");
        let fail_prefix = format!("protofire: case {name} fail ");
        let begins = lines.iter().filter(|line| **line == begin).count();
        let passes = lines.iter().filter(|line| **line == pass).count();
        let fails: Vec<&str> = lines
            .iter()
            .filter_map(|line| line.strip_prefix(&fail_prefix))
            .collect();
        let terminals = passes + fails.len();

        let (state, reason) = if begins == 0 {
            (State::NoBegin, None)
        } else if terminals == 0 {
            (State::Missing, None)
        } else if terminals > 1 {
            (State::Duplicated, None)
        } else if let Some(reason) = fails.first() {
            (State::Fail, Some((*reason).to_owned()))
        } else {
            (State::Pass, None)
        };
        verdicts.push(CaseVerdict {
            name: (*name).to_owned(),
            state,
            reason,
        });
    }

    let summary = read_summary(&lines);
    let all_pass = verdicts.iter().all(|verdict| verdict.state == State::Pass);
    match summary {
        Some((ran, expected)) if all_pass && ran == cases.len() && expected == cases.len() => {
            Ok(format!("{} of {} cases passed", ran, expected))
        }
        _ => {
            let mut message = String::new();
            message.push_str("case verdicts:\n");
            for verdict in &verdicts {
                let _ = writeln!(message, "{}", verdict.render());
            }
            match summary {
                Some((ran, expected)) => {
                    let _ = writeln!(message, "summary: {ran} of {expected} passed");
                }
                None => message.push_str("summary: missing\n"),
            }
            let problem = verdicts
                .iter()
                .find_map(|verdict| verdict.problem())
                .unwrap_or_else(|| {
                    let (ran, expected) = summary.unwrap_or((0, 0));
                    format!(
                        "the summary counts {ran} of {expected} cases, not {} of {}",
                        cases.len(),
                        cases.len()
                    )
                });
            let _ = writeln!(message, "check failed: {problem}");
            let _ = writeln!(message, "  serial log ({} bytes):", log.len());
            for line in &lines {
                let _ = writeln!(message, "    {line}");
            }
            Err(message)
        }
    }
}

/// The online CPU count the load boot's kernel reported.
///
/// The host owns the expected value.  This matcher only reads what the guest
/// wrote and refuses a log that does not contain exactly one well-formed
/// count.  A missing or doubled line is as much a failure as a wrong number:
/// neither is evidence that the kernel reported its topology.
pub(crate) fn check_cpus_online(log: &str, expected: usize) -> Result<usize, String> {
    const PREFIX: &str = "protofire: load cpus online = ";
    let lines: Vec<&str> = log
        .lines()
        .map(|line| line.trim_end_matches('\r'))
        .collect();
    let reported: Vec<&str> = lines
        .iter()
        .filter_map(|line| line.strip_prefix(PREFIX))
        .collect();

    let problem = if reported.is_empty() {
        Some("no cpu count line".to_owned())
    } else if reported.len() > 1 {
        Some("more than one cpu count line".to_owned())
    } else {
        match reported[0].parse::<usize>() {
            Ok(found) if found == expected => None,
            Ok(found) => Some(format!("guest {found}, host {expected}")),
            Err(_) => Some(format!("malformed cpu count {}", reported[0])),
        }
    };

    match problem {
        None => Ok(expected),
        Some(problem) => {
            let mut message = format!("cpu count check failed: {problem}\n");
            let _ = writeln!(message, "  serial log ({} bytes):", log.len());
            for line in &lines {
                let _ = writeln!(message, "    {line}");
            }
            Err(message)
        }
    }
}

#[cfg(test)]
mod tests {
    //! The matcher's failure paths are the point of this module.  Each test
    //! feeds a log with one thing wrong and asserts the error names it, so a
    //! check that only ever saw a green log could not pass this suite.

    use super::check_cases;
    use super::check_cpus_online;

    const CASES: &[&str] = &["fork-wait", "file-roundtrip", "path-walk", "alloc-churn"];

    /// A log where every named case began, passed, and was counted.
    fn passing_log() -> String {
        let mut log = String::new();
        for name in CASES {
            log.push_str(&format!("protofire: case {name} begin\r\n"));
            log.push_str(&format!("protofire: case {name} pass\r\n"));
        }
        log.push_str(&format!(
            "protofire: cases {} of {} passed\r\n",
            CASES.len(),
            CASES.len()
        ));
        log
    }

    /// The all-green path returns a summary, not an error.
    #[test]
    fn every_case_passing_is_accepted() {
        let log = passing_log();
        assert_eq!(
            check_cases(&log, CASES),
            Ok("4 of 4 cases passed".to_owned())
        );
    }

    /// A fail terminal fails the check, naming both the case and its reason.
    #[test]
    fn one_failing_case_names_the_case_and_reason() {
        let log = passing_log().replace(
            "protofire: case file-roundtrip pass",
            "protofire: case file-roundtrip fail timeout",
        );
        let error = check_cases(&log, CASES).unwrap_err();
        assert!(error.contains("file-roundtrip"), "{error}");
        assert!(error.contains("timeout"), "{error}");
        assert!(error.contains("summary: 4 of 4 passed"), "{error}");
    }

    /// A case that began but never terminated is the stalled case, and it is
    /// named rather than left to a log dump.
    #[test]
    fn a_begin_with_no_terminal_names_the_case() {
        let log = passing_log().replace("protofire: case path-walk pass\r\n", "");
        let error = check_cases(&log, CASES).unwrap_err();
        assert!(error.contains("path-walk"), "{error}");
        assert!(error.contains("no terminal line"), "{error}");
    }

    /// A case reporting twice cannot be trusted, even when both reports pass.
    #[test]
    fn a_duplicated_terminal_is_refused() {
        let mut log = passing_log();
        log.push_str("protofire: case fork-wait pass\r\n");
        let error = check_cases(&log, CASES).unwrap_err();
        assert!(error.contains("fork-wait"), "{error}");
        assert!(error.contains("more than one terminal"), "{error}");
    }

    /// A summary that counts fewer cases than were named means a case was
    /// dropped, which is the defect this check exists to catch.
    #[test]
    fn a_wrong_summary_count_is_refused() {
        let log = passing_log().replace("cases 4 of 4 passed", "cases 3 of 4 passed");
        let error = check_cases(&log, CASES).unwrap_err();
        assert!(error.contains("summary counts 3 of 4"), "{error}");
    }

    /// An empty log fails with every case named as never begun.
    #[test]
    fn an_empty_log_names_every_case() {
        let error = check_cases("", CASES).unwrap_err();
        for name in CASES {
            assert!(error.contains(name), "missing {name} in {error}");
        }
    }

    /// The mutation the RFC asks for: take one terminal line out of an
    /// otherwise complete log and show the check failing with that case named.
    #[test]
    fn removing_one_terminal_from_a_complete_log_is_detected() {
        let log = passing_log().replace("protofire: case alloc-churn pass\r\n", "");
        let error = check_cases(&log, CASES).unwrap_err();
        assert!(error.contains("alloc-churn"), "{error}");
        assert!(error.contains("check failed:"), "{error}");
    }

    /// A case the gate did not name, reported in the summary as one extra, is
    /// refused: the count is the check that a case cannot be slipped in.
    #[test]
    fn an_unnamed_case_in_the_summary_is_refused() {
        let log = passing_log().replace("cases 4 of 4 passed", "cases 5 of 5 passed");
        let error = check_cases(&log, CASES).unwrap_err();
        assert!(error.contains("summary counts 5 of 5"), "{error}");
    }

    /// A log with one matching count line is the green path.
    #[test]
    fn a_matching_cpu_count_is_accepted() {
        assert_eq!(
            check_cpus_online("protofire: load cpus online = 4\r\n", 4),
            Ok(4)
        );
    }

    /// The mutation the RFC asks for: a guest that reports fewer CPUs than
    /// the host started must not pass on its case verdicts.
    #[test]
    fn a_wrong_cpu_count_names_both_numbers() {
        let error = check_cpus_online("protofire: load cpus online = 2\r\n", 4).unwrap_err();
        assert!(error.contains("guest 2, host 4"), "{error}");
    }

    /// No line at all is not a shared default; it is missing evidence.
    #[test]
    fn a_missing_cpu_count_line_is_refused() {
        let error = check_cpus_online("", 4).unwrap_err();
        assert!(error.contains("no cpu count line"), "{error}");
    }

    /// A count that is not a number cannot be compared with the host value.
    #[test]
    fn a_malformed_cpu_count_is_refused() {
        let error = check_cpus_online("protofire: load cpus online = many\r\n", 4).unwrap_err();
        assert!(error.contains("malformed cpu count many"), "{error}");
    }

    /// Two count lines leave the reader without one value to believe.
    #[test]
    fn a_duplicated_cpu_count_line_is_refused() {
        let log = "protofire: load cpus online = 4\r\nprotofire: load cpus online = 4\r\n";
        let error = check_cpus_online(log, 4).unwrap_err();
        assert!(error.contains("more than one cpu count line"), "{error}");
    }
}
