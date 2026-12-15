//! tools/xtask/src/justfile.rs
//!
//! The justfile's recipe rule, enforced by reading the file.
//!
//! ## The rule
//!
//! The justfile is a table of aliases: every recipe is one command line that
//! names the command it runs, and anything that needs a parameter, a
//! conditional, or more than one ordered command lives in `xtask` instead.
//! This was prose in the file's header and in `README.md`, and a change that
//! added `build arch=""` with a two-branch shell body broke it while
//! `just --list` still looked valid.  A rule that can be a gate belongs in a
//! gate (`AGENTS.md`), and this is the gate for that rule.
//!
//! ## What it refuses
//!
//! | Refusal | Why |
//! |---|---|
//! | a recipe parameter or attribute | logic the file is not for |
//! | more than one command line | ordered steps belong in xtask |
//! | a backslash or shell operator | a conditional or pipeline in one line |
//! | interpolation (`{{...}}`) | a value computed by `just`, not named |
//! | a commented-out recipe | a stale alias still in the file |
//! | an unknown xtask subcommand or machine | an alias that cannot run |
//! | a machine suffix that disagrees with `--machine` | a renamed copy |
//!
//! The last two read the command tree `clap` already owns and the `Machine`
//! enum's own value list, so a new xtask subcommand or machine is accepted
//! without editing this file, and a removed one leaves the alias refused.
//!
//! ## Why it is Rust and not a shell script
//!
//! A parser's refusal path is what this check exists for, and a shell `grep`
//! is a string that can only be known to fail by editing the real justfile.
//! Here every refusal is a host test over a fixture source, and the real
//! justfile is checked by the same function the gate runs.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::path::PathBuf;

use anyhow::Context as _;
use anyhow::Result;
use anyhow::bail;
use clap::CommandFactory as _;

use crate::Cli;
use crate::machine::Machine;

/// Check the repository's justfile against its one-line alias rule.
pub(crate) fn check_justfile() -> Result<()> {
    let path = justfile_path();
    let source =
        fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    let recipes = verify_source(&source)?;
    println!("check-justfile passed: {recipes} recipe(s), each one command");
    Ok(())
}

/// The justfile's path, resolved from the tool's own crate directory so the
/// command reads the tree it belongs to regardless of the working directory.
fn justfile_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../justfile")
}

/// Verify one justfile source and return its recipe count.
fn verify_source(source: &str) -> Result<usize> {
    let lines: Vec<&str> = source.lines().collect();
    let mut offences = Vec::new();
    if lines.first().copied() != Some("# File: justfile") {
        offences.push(
            "justfile:1: line 1 must be `# File: justfile`, the non-Rust header convention"
                .to_string(),
        );
    }
    if !lines
        .get(1)
        .is_some_and(|line| line.starts_with("# Purpose: "))
    {
        offences.push(
            "justfile:2: line 2 must start `# Purpose: `, the non-Rust header convention"
                .to_string(),
        );
    }

    let commands = xtask_commands();
    let mut names = BTreeSet::new();
    let mut recipes = 0usize;
    let mut index = 0usize;
    while index < lines.len() {
        let line = lines[index];
        let number = index + 1;
        if line.trim().is_empty() {
            index += 1;
            continue;
        }
        if line.trim_start().starts_with('#') {
            if let Some(name) = commented_recipe(line) {
                offences.push(format!(
                    "justfile:{number}: recipe `{name}` is commented out; remove it"
                ));
            }
            index += 1;
            continue;
        }
        if line.starts_with(' ') || line.starts_with('\t') {
            offences.push(format!(
                "justfile:{number}: indented line outside a recipe: {line:?}"
            ));
            index += 1;
            continue;
        }
        let Some(name) = bare_recipe_name(line) else {
            if line.ends_with(':') {
                offences.push(format!(
                    "justfile:{number}: recipe header carries a parameter or attribute: {line:?}; \
                     parameters belong in xtask"
                ));
            } else {
                offences.push(format!(
                    "justfile:{number}: expected a bare recipe header, found {line:?}"
                ));
            }
            index += 1;
            continue;
        };
        if !names.insert(name) {
            offences.push(format!("justfile:{number}: duplicate recipe `{name}`"));
        }
        recipes += 1;

        // The body is every indented line after the header.  Exactly one
        // non-empty one is allowed; the parser keeps the line numbers so the
        // refusal names the command that broke the rule.
        let mut next = index + 1;
        let mut body_lines: Vec<(usize, &str)> = Vec::new();
        while next < lines.len() && (lines[next].starts_with(' ') || lines[next].starts_with('\t'))
        {
            if !lines[next].trim().is_empty() {
                body_lines.push((next + 1, lines[next]));
            }
            next += 1;
        }
        match body_lines.as_slice() {
            [] => {
                offences.push(format!(
                    "justfile:{number}: recipe `{name}` has no command line"
                ));
            }
            [(body_number, raw_body)] => {
                if let Some(body) = raw_body.strip_prefix("    ") {
                    if body.starts_with(' ') || body.starts_with('\t') {
                        offences.push(format!(
                            "justfile:{body_number}: recipe `{name}` is indented past four spaces"
                        ));
                    }
                    check_body(name, body, *body_number, &commands, &mut offences);
                } else {
                    offences.push(format!(
                        "justfile:{body_number}: recipe `{name}` must indent its command by four spaces"
                    ));
                }
            }
            [(body_number, _), ..] => {
                offences.push(format!(
                    "justfile:{body_number}: recipe `{name}` has more than one command line; \
                     ordered steps belong in xtask"
                ));
            }
        }
        index = next;
    }

    if recipes == 0 {
        offences.push("justfile: no recipes found".to_string());
    }
    if offences.is_empty() {
        Ok(recipes)
    } else {
        bail!("justfile rule failed:\n  {}", offences.join("\n  "))
    }
}

/// A recipe header is a bare name and a colon.  Nothing else is an alias.
fn bare_recipe_name(line: &str) -> Option<&str> {
    let name = line.strip_suffix(':')?;
    is_recipe_name(name).then_some(name)
}

/// Whether `name` is a just recipe identifier this rule accepts.
fn is_recipe_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
}

/// A comment line that still looks like a recipe header.
fn commented_recipe(line: &str) -> Option<&str> {
    let mut text = line.trim_start();
    while let Some(rest) = text.strip_prefix('#') {
        text = rest.trim_start();
    }
    let name = text.strip_suffix(':')?;
    is_recipe_name(name).then_some(name)
}

/// Check one recipe body against the alias rule.
fn check_body(
    name: &str,
    body: &str,
    number: usize,
    commands: &[String],
    offences: &mut Vec<String>,
) {
    let subject = format!("justfile:{number}: recipe `{name}`");
    if body.contains('\\') {
        offences.push(format!(
            "{subject} contains a backslash; a continuation or escape belongs in xtask"
        ));
        return;
    }
    if body.contains("{{") || body.contains("}}") {
        offences.push(format!(
            "{subject} uses `{{{{...}}}}` interpolation; computed values belong in xtask"
        ));
    }
    if let Some(operator) = shell_operator(body) {
        offences.push(format!(
            "{subject} contains shell syntax `{operator}`; one recipe is one command, not a shell line"
        ));
        return;
    }
    if let Some(problem) = quote_problem(body) {
        offences.push(format!("{subject} has {problem}"));
        return;
    }

    let words: Vec<&str> = body.split_whitespace().collect();
    let Some(first) = words.first() else {
        offences.push(format!("{subject} has an empty command line"));
        return;
    };
    let program = first.strip_prefix('@').unwrap_or(first);
    if !matches!(program, "cargo" | "sh" | "just") {
        offences.push(format!(
            "{subject} starts with `{first}`; a recipe names `cargo`, `sh` or `just`"
        ));
        return;
    }
    if program == "cargo" && words.get(1) == Some(&"run") {
        check_xtask_alias(name, &words, &subject, commands, offences);
    }
}

/// The first shell operator in a body, if any.
///
/// Quotes suppress the operators they make literal, with one asymmetry the
/// shell itself has: inside double quotes `$` and the backtick still expand a
/// variable or run a command, so they are refused there too.  Only single
/// quotes make those characters literal.
fn shell_operator(body: &str) -> Option<char> {
    let mut quote = None;
    for ch in body.chars() {
        match quote {
            Some('\'') if ch == '\'' => quote = None,
            Some('\'') => {}
            Some('"') if ch == '"' => quote = None,
            Some('"') if matches!(ch, '`' | '$') => return Some(ch),
            Some('"') => {}
            Some(_) => {}
            None if ch == '\'' || ch == '"' => quote = Some(ch),
            None if matches!(
                ch,
                ';' | '|' | '&' | '<' | '>' | '`' | '$' | '#' | '(' | ')'
            ) =>
            {
                return Some(ch);
            }
            None => {}
        }
    }
    None
}

/// An unbalanced quote in a body, if any.
fn quote_problem(body: &str) -> Option<&'static str> {
    let mut quote = None;
    for ch in body.chars() {
        match quote {
            Some(open) if ch == open => quote = None,
            Some(_) => {}
            None if ch == '\'' => quote = Some('\''),
            None if ch == '"' => quote = Some('"'),
            None => {}
        }
    }
    match quote {
        Some('\'') => Some("an unclosed single quote"),
        Some('"') => Some("an unclosed double quote"),
        _ => None,
    }
}

/// Check an xtask alias: its subcommand and machine have to exist, and its
/// name has to say which command or machine it runs.
fn check_xtask_alias(
    name: &str,
    words: &[&str],
    subject: &str,
    commands: &[String],
    offences: &mut Vec<String>,
) {
    let Some(separator) = words.iter().position(|word| *word == "--") else {
        offences.push(format!(
            "{subject} lacks `--` between cargo and the xtask subcommand"
        ));
        return;
    };
    if !words[..separator]
        .windows(2)
        .any(|pair| pair == ["-p", "xtask"])
    {
        offences.push(format!(
            "{subject} names cargo run without `-p xtask`; an alias must call this tree's tool"
        ));
        return;
    }
    let tail = &words[separator + 1..];
    let Some(&subcommand) = tail.first() else {
        offences.push(format!("{subject} has no xtask subcommand after `--`"));
        return;
    };
    if !commands.iter().any(|command| command == subcommand) {
        offences.push(format!(
            "{subject} names xtask subcommand `{subcommand}`, which xtask does not have"
        ));
    }
    if tail[1..].contains(&"--") {
        offences.push(format!(
            "{subject} has a second `--` after the xtask subcommand"
        ));
    }

    let Some(machine_at) = tail.iter().position(|word| *word == "--machine") else {
        offences.push(format!(
            "{subject} does not pass `--machine`; an alias must name the machine it runs"
        ));
        return;
    };
    let Some(&machine) = tail.get(machine_at + 1) else {
        offences.push(format!(
            "{subject} ends in `--machine` with no machine name"
        ));
        return;
    };
    let canonical = <Machine as clap::ValueEnum>::from_str(machine, false)
        .ok()
        .and_then(|parsed| <Machine as clap::ValueEnum>::to_possible_value(&parsed))
        .map(|value| value.get_name().to_string());
    let Some(canonical) = canonical else {
        offences.push(format!(
            "{subject} names machine `{machine}`, which this tree does not build for"
        ));
        return;
    };
    let expected = format!("{subcommand}-{canonical}");
    if name != subcommand && name != expected {
        offences.push(format!(
            "{subject} does not match xtask subcommand `{subcommand}` and machine \
             `{canonical}`; name the recipe `{subcommand}` or `{expected}`"
        ));
    }
    if canonical != machine {
        offences.push(format!(
            "{subject} spells machine `{machine}`; use the canonical `{canonical}`"
        ));
    }
}

/// The xtask subcommand names `clap` defines, read from the live command tree
/// so the check moves with the CLI.
fn xtask_commands() -> Vec<String> {
    Cli::command()
        .get_subcommands()
        .map(|command| command.get_name().to_string())
        .filter(|name| name != "help")
        .collect()
}

#[cfg(test)]
mod tests {
    //! The refusal paths this check exists for, exercised without `just`.

    use super::verify_source;

    const HEADER: &str = "# File: justfile\n# Purpose: tests\n";

    fn check(recipes: &str) -> anyhow::Result<usize> {
        verify_source(&format!("{HEADER}\n{recipes}"))
    }

    fn refusal(recipes: &str) -> String {
        check(recipes)
            .expect_err("the justfile rule should refuse this")
            .to_string()
    }

    #[test]
    fn the_trees_justfile_passes() {
        let recipes = verify_source(include_str!("../../../justfile")).expect("justfile");
        assert!(recipes > 0);
    }

    #[test]
    fn one_command_aliases_are_accepted() {
        let recipes = check(
            "build-x86_64:\n    cargo run --offline --quiet -p xtask -- build --machine x86_64\n\n\
             verify:\n    sh scripts/verify.sh p0\n",
        )
        .expect("valid aliases");
        assert_eq!(recipes, 2);
    }

    #[test]
    fn a_recipe_parameter_is_refused() {
        let error = refusal("build arch=\"\":\n    cargo build --offline --workspace\n");
        assert!(error.contains("parameter"), "{error}");
    }

    #[test]
    fn more_than_one_command_line_is_refused() {
        let error = refusal(
            "build:\n    if true; then\n        cargo build --offline --workspace\n    fi\n",
        );
        assert!(error.contains("more than one command line"), "{error}");
    }

    #[test]
    fn shell_syntax_in_one_line_is_refused() {
        let error = refusal("build:\n    cargo build --offline --workspace && cargo test\n");
        assert!(error.contains("shell syntax"), "{error}");
    }

    #[test]
    fn shell_expansion_inside_double_quotes_is_refused() {
        let error = refusal("build:\n    cargo build --offline --workspace \"$(echo x)\"\n");
        assert!(error.contains("shell syntax"), "{error}");
    }

    #[test]
    fn an_xtask_alias_without_a_machine_is_refused() {
        let error = refusal("build-aarch64:\n    cargo run --offline --quiet -p xtask -- build\n");
        assert!(error.contains("--machine"), "{error}");
    }

    #[test]
    fn a_backslash_continuation_is_refused() {
        let error = refusal("build:\n    cargo build --offline --workspace \\\n");
        assert!(error.contains("backslash"), "{error}");
    }

    #[test]
    fn a_commented_out_recipe_is_refused() {
        let error = refusal(
            "# build-old:\n#     cargo build --offline --workspace\n\n\
             build:\n    cargo build --offline --workspace\n",
        );
        assert!(error.contains("commented out"), "{error}");
    }

    #[test]
    fn an_unknown_xtask_subcommand_is_refused() {
        let error = refusal(
            "build-x86_64:\n    cargo run --offline --quiet -p xtask -- frobnicate --machine x86_64\n",
        );
        assert!(error.contains("frobnicate"), "{error}");
    }

    #[test]
    fn an_unknown_machine_is_refused() {
        let error = refusal(
            "build-x86_64:\n    cargo run --offline --quiet -p xtask -- build --machine mips64\n",
        );
        assert!(error.contains("mips64"), "{error}");
    }

    #[test]
    fn a_machine_suffix_that_disagrees_is_refused() {
        let error = refusal(
            "build-aarch64:\n    cargo run --offline --quiet -p xtask -- build --machine x86_64\n",
        );
        assert!(error.contains("build-x86_64"), "{error}");
    }

    #[test]
    fn a_recipe_named_for_another_subcommand_is_refused() {
        let error = refusal(
            "boot-x86_64:\n    cargo run --offline --quiet -p xtask -- run --machine x86_64\n",
        );
        assert!(error.contains("run-x86_64"), "{error}");
    }
}
