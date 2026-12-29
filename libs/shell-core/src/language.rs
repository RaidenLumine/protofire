//! libs/shell-core/src/language.rs
//!
//! The shell's language state and its pure analysis.
//!
//! ## Why the state is here and not in the loop
//!
//! A shell's language needs memory that outlives one command: variables that
//! `export` and `read` write, aliases that `alias` defines, the positional
//! parameters `shift` moves, and the status `$?` reports.  The command table's
//! handlers already receive the history; the state sits behind one accessor
//! because the shell is a single-threaded program and a second parameter on
//! every handler would be a second thing the table has to agree on.
//!
//! The statement splitter, keyword reader, expansion and continuation test are
//! pure over their inputs and compile on the host too, so `cargo test -p shell`
//! checks them without a machine.

use core::cell::UnsafeCell;

/// The longest variable or alias name, in bytes.
pub const NAME_MAX: usize = 16;

/// The longest variable or alias value, in bytes.
pub const VALUE_MAX: usize = 48;

/// How many variables the shell holds.
pub const MAX_VARS: usize = 8;

/// How many aliases the shell holds.
pub const MAX_ALIASES: usize = 4;

/// How many positional parameters the shell holds.
pub const MAX_POSITIONAL: usize = 4;

/// The longest positional parameter, in bytes.
pub const POSITIONAL_BYTES: usize = 48;

/// The longest continuation block the line reader accumulates.
pub const BLOCK_BYTES: usize = 512;

/// The most statements one block is split into.
pub const MAX_STATEMENTS: usize = 48;

/// Whether `name` is a variable or alias name this shell accepts.
pub fn valid_name(name: &[u8]) -> bool {
    !name.is_empty()
        && name.len() <= NAME_MAX
        && name
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
        && !name[0].is_ascii_digit()
}

/// The shell's named variables.
pub struct Variables {
    names: [[u8; NAME_MAX]; MAX_VARS],
    name_lens: [u8; MAX_VARS],
    values: [[u8; VALUE_MAX]; MAX_VARS],
    value_lens: [u8; MAX_VARS],
    count: usize,
}

impl Default for Variables {
    fn default() -> Self {
        Self::new()
    }
}

impl Variables {
    pub const fn new() -> Self {
        Self {
            names: [[0; NAME_MAX]; MAX_VARS],
            name_lens: [0; MAX_VARS],
            values: [[0; VALUE_MAX]; MAX_VARS],
            value_lens: [0; MAX_VARS],
            count: 0,
        }
    }

    pub fn get(&self, name: &[u8]) -> Option<&[u8]> {
        for index in 0..self.count {
            let length = self.name_lens[index] as usize;
            if &self.names[index][..length] == name {
                let value_length = self.value_lens[index] as usize;
                return Some(&self.values[index][..value_length]);
            }
        }
        None
    }

    pub fn set(&mut self, name: &[u8], value: &[u8]) -> bool {
        if !valid_name(name) || value.len() > VALUE_MAX {
            return false;
        }
        for index in 0..self.count {
            let length = self.name_lens[index] as usize;
            if &self.names[index][..length] == name {
                self.values[index][..value.len()].copy_from_slice(value);
                self.value_lens[index] = value.len() as u8;
                return true;
            }
        }
        if self.count == MAX_VARS {
            return false;
        }
        let index = self.count;
        self.names[index][..name.len()].copy_from_slice(name);
        self.name_lens[index] = name.len() as u8;
        self.values[index][..value.len()].copy_from_slice(value);
        self.value_lens[index] = value.len() as u8;
        self.count += 1;
        true
    }

    pub fn count(&self) -> usize {
        self.count
    }

    pub fn entry(&self, index: usize) -> Option<(&[u8], &[u8])> {
        if index >= self.count {
            return None;
        }
        let name_length = self.name_lens[index] as usize;
        let value_length = self.value_lens[index] as usize;
        Some((
            &self.names[index][..name_length],
            &self.values[index][..value_length],
        ))
    }
}

/// The shell's command aliases.
pub struct Aliases {
    names: [[u8; NAME_MAX]; MAX_ALIASES],
    name_lens: [u8; MAX_ALIASES],
    values: [[u8; VALUE_MAX]; MAX_ALIASES],
    value_lens: [u8; MAX_ALIASES],
    count: usize,
}

impl Default for Aliases {
    fn default() -> Self {
        Self::new()
    }
}

impl Aliases {
    pub const fn new() -> Self {
        Self {
            names: [[0; NAME_MAX]; MAX_ALIASES],
            name_lens: [0; MAX_ALIASES],
            values: [[0; VALUE_MAX]; MAX_ALIASES],
            value_lens: [0; MAX_ALIASES],
            count: 0,
        }
    }

    pub fn get(&self, name: &[u8]) -> Option<&[u8]> {
        for index in 0..self.count {
            let length = self.name_lens[index] as usize;
            if &self.names[index][..length] == name {
                let value_length = self.value_lens[index] as usize;
                return Some(&self.values[index][..value_length]);
            }
        }
        None
    }

    pub fn set(&mut self, name: &[u8], value: &[u8]) -> bool {
        if !valid_name(name) || value.len() > VALUE_MAX {
            return false;
        }
        for index in 0..self.count {
            let length = self.name_lens[index] as usize;
            if &self.names[index][..length] == name {
                self.values[index][..value.len()].copy_from_slice(value);
                self.value_lens[index] = value.len() as u8;
                return true;
            }
        }
        if self.count == MAX_ALIASES {
            return false;
        }
        let index = self.count;
        self.names[index][..name.len()].copy_from_slice(name);
        self.name_lens[index] = name.len() as u8;
        self.values[index][..value.len()].copy_from_slice(value);
        self.value_lens[index] = value.len() as u8;
        self.count += 1;
        true
    }

    pub fn remove(&mut self, name: &[u8]) -> bool {
        for index in 0..self.count {
            let length = self.name_lens[index] as usize;
            if &self.names[index][..length] == name {
                for shift in index..self.count.saturating_sub(1) {
                    self.names[shift] = self.names[shift + 1];
                    self.name_lens[shift] = self.name_lens[shift + 1];
                    self.values[shift] = self.values[shift + 1];
                    self.value_lens[shift] = self.value_lens[shift + 1];
                }
                self.count -= 1;
                return true;
            }
        }
        false
    }

    pub fn clear(&mut self) {
        self.count = 0;
    }

    pub fn count(&self) -> usize {
        self.count
    }

    pub fn entry(&self, index: usize) -> Option<(&[u8], &[u8])> {
        if index >= self.count {
            return None;
        }
        let name_length = self.name_lens[index] as usize;
        let value_length = self.value_lens[index] as usize;
        Some((
            &self.names[index][..name_length],
            &self.values[index][..value_length],
        ))
    }
}

/// The positional parameters `$1`..`$4` and `shift` move.
#[derive(Clone, Copy)]
pub struct Positional {
    items: [[u8; POSITIONAL_BYTES]; MAX_POSITIONAL],
    lens: [u8; MAX_POSITIONAL],
    count: usize,
}

impl Default for Positional {
    fn default() -> Self {
        Self::new()
    }
}

impl Positional {
    pub const fn new() -> Self {
        Self {
            items: [[0; POSITIONAL_BYTES]; MAX_POSITIONAL],
            lens: [0; MAX_POSITIONAL],
            count: 0,
        }
    }

    pub fn clear(&mut self) {
        self.count = 0;
    }

    pub fn set(&mut self, args: &[&[u8]]) -> bool {
        if args.len() > MAX_POSITIONAL {
            return false;
        }
        for arg in args {
            if arg.len() > POSITIONAL_BYTES {
                return false;
            }
        }
        self.count = args.len();
        for (index, arg) in args.iter().enumerate() {
            self.items[index][..arg.len()].copy_from_slice(arg);
            self.lens[index] = arg.len() as u8;
        }
        true
    }

    pub fn get(&self, index: usize) -> Option<&[u8]> {
        if index >= self.count {
            return None;
        }
        let length = self.lens[index] as usize;
        Some(&self.items[index][..length])
    }

    pub fn count(&self) -> usize {
        self.count
    }

    pub fn shift(&mut self, amount: usize) {
        if amount >= self.count {
            self.count = 0;
            return;
        }
        for index in 0..self.count - amount {
            self.items[index] = self.items[index + amount];
            self.lens[index] = self.lens[index + amount];
        }
        self.count -= amount;
    }
}

/// Everything the language remembers between commands.
pub struct State {
    pub vars: Variables,
    pub aliases: Aliases,
    pub positional: Positional,
    /// One saved positional set per nested `source`, kept here rather than on
    /// the one-page shell stack.
    saved_positional: [Positional; 4],
    pub last_status: bool,
    pub source_depth: u8,
}

impl Default for State {
    fn default() -> Self {
        Self::new()
    }
}

impl State {
    pub const fn new() -> Self {
        Self {
            vars: Variables::new(),
            aliases: Aliases::new(),
            positional: Positional::new(),
            saved_positional: [Positional::new(); 4],
            last_status: true,
            source_depth: 0,
        }
    }

    /// Exchange the live positional set with the saved one at `depth`.
    pub fn swap_saved_positional(&mut self, depth: usize) {
        if let Some(saved) = self.saved_positional.get_mut(depth) {
            core::mem::swap(saved, &mut self.positional);
        }
    }

    /// Expand `$NAME`, `${NAME}`, `$?`, `$#`, `$*`, `$@` and `$1`..`$9`.
    pub fn expand(&self, line: &[u8], out: &mut [u8]) -> Option<usize> {
        let mut at = 0usize;
        let mut written = 0usize;
        while at < line.len() {
            if line[at] != b'$' || at + 1 >= line.len() {
                push(out, &mut written, &line[at..at + 1])?;
                at += 1;
                continue;
            }
            match line[at + 1] {
                b'?' => {
                    let text = if self.last_status { b"0" } else { b"1" };
                    push(out, &mut written, text)?;
                    at += 2;
                }
                b'#' => {
                    push_usize(out, &mut written, self.positional.count())?;
                    at += 2;
                }
                b'*' | b'@' => {
                    for index in 0..self.positional.count() {
                        if index > 0 {
                            push(out, &mut written, b" ")?;
                        }
                        if let Some(item) = self.positional.get(index) {
                            push(out, &mut written, item)?;
                        }
                    }
                    at += 2;
                }
                b'{' => {
                    let mut end = at + 2;
                    while end < line.len() && line[end] != b'}' {
                        end += 1;
                    }
                    if end >= line.len() {
                        push(out, &mut written, b"$")?;
                        at += 1;
                        continue;
                    }
                    let name = &line[at + 2..end];
                    if !name.is_empty() && name.iter().all(|byte| byte.is_ascii_digit()) {
                        let index = parse_index(name).unwrap_or(0);
                        if index > 0
                            && let Some(value) = self.positional.get(index - 1)
                        {
                            push(out, &mut written, value)?;
                        }
                    } else if let Some(value) = self.vars.get(name) {
                        push(out, &mut written, value)?;
                    }
                    at = end + 1;
                }
                b'0'..=b'9' => {
                    let mut end = at + 1;
                    while end < line.len() && line[end].is_ascii_digit() {
                        end += 1;
                    }
                    let index = parse_index(&line[at + 1..end]).unwrap_or(0);
                    if index > 0
                        && let Some(value) = self.positional.get(index - 1)
                    {
                        push(out, &mut written, value)?;
                    }
                    at = end;
                }
                b'A'..=b'Z' | b'a'..=b'z' | b'_' => {
                    let mut end = at + 1;
                    while end < line.len()
                        && (line[end].is_ascii_alphanumeric() || line[end] == b'_')
                    {
                        end += 1;
                    }
                    if let Some(value) = self.vars.get(&line[at + 1..end]) {
                        push(out, &mut written, value)?;
                    }
                    at = end;
                }
                _ => {
                    push(out, &mut written, b"$")?;
                    at += 1;
                }
            }
        }
        Some(written)
    }

    /// Replace a leading alias name with its value, keeping the arguments.
    pub fn alias_expand(&self, line: &[u8], out: &mut [u8]) -> Option<usize> {
        let mut end = 0usize;
        while end < line.len() && line[end] != b' ' && line[end] != b'\t' {
            end += 1;
        }
        if end == 0 {
            return None;
        }
        let value = self.aliases.get(&line[..end])?;
        let mut written = 0usize;
        push(out, &mut written, value)?;
        let rest = &line[end..];
        if !rest.is_empty() {
            if rest[0] != b' ' && rest[0] != b'\t' {
                push(out, &mut written, b" ")?;
            }
            push(out, &mut written, rest)?;
        }
        Some(written)
    }
}

/// Parse a decimal index.
fn parse_index(bytes: &[u8]) -> Option<usize> {
    if bytes.is_empty() {
        return None;
    }
    let mut value = 0usize;
    for byte in bytes {
        if !byte.is_ascii_digit() {
            return None;
        }
        value = value.checked_mul(10)?.checked_add((byte - b'0') as usize)?;
    }
    Some(value)
}

fn push(out: &mut [u8], written: &mut usize, bytes: &[u8]) -> Option<()> {
    if *written + bytes.len() > out.len() {
        return None;
    }
    out[*written..*written + bytes.len()].copy_from_slice(bytes);
    *written += bytes.len();
    Some(())
}

fn push_usize(out: &mut [u8], written: &mut usize, value: usize) -> Option<()> {
    let mut digits = [0u8; 20];
    let mut at = digits.len();
    let mut value = value;
    loop {
        at -= 1;
        digits[at] = b'0' + (value % 10) as u8;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    push(out, written, &digits[at..])
}

/// Split a block into statements at unquoted `;` and newlines.
pub fn split_statements(block: &[u8], out: &mut [(u16, u16); MAX_STATEMENTS]) -> usize {
    let mut count = 0usize;
    let mut at = 0usize;
    let mut start = 0usize;
    let mut quoted = false;
    while at < block.len() {
        let byte = block[at];
        if byte == b'"' {
            quoted = !quoted;
            at += 1;
            continue;
        }
        if !quoted && (byte == b';' || byte == b'\n') {
            push_statement(block, start, at, out, &mut count);
            start = at + 1;
        }
        at += 1;
    }
    push_statement(block, start, block.len(), out, &mut count);
    count
}

fn push_statement(
    block: &[u8],
    start: usize,
    end: usize,
    out: &mut [(u16, u16); MAX_STATEMENTS],
    count: &mut usize,
) {
    let mut a = start;
    while a < end && matches!(block[a], b' ' | b'\t' | b'\r') {
        a += 1;
    }
    let mut b = end;
    while b > a && matches!(block[b - 1], b' ' | b'\t' | b'\r') {
        b -= 1;
    }
    if a < b && *count < out.len() {
        out[*count] = (a as u16, b as u16);
        *count += 1;
    }
}

/// The control-flow keyword a statement starts with, and the rest.
pub fn keyword(statement: &[u8]) -> Option<(&'static str, &[u8])> {
    let mut end = 0usize;
    while end < statement.len() && statement[end] != b' ' && statement[end] != b'\t' {
        end += 1;
    }
    let word = &statement[..end];
    let keyword = match word {
        b"if" => "if",
        b"then" => "then",
        b"elif" => "elif",
        b"else" => "else",
        b"fi" => "fi",
        b"for" => "for",
        b"in" => "in",
        b"do" => "do",
        b"done" => "done",
        b"while" => "while",
        b"until" => "until",
        _ => return None,
    };
    let mut rest = &statement[end..];
    while let Some((first, tail)) = rest.split_first() {
        if *first == b' ' || *first == b'\t' {
            rest = tail;
        } else {
            break;
        }
    }
    Some((keyword, rest))
}

/// Whether a block has an opener still waiting for its closer.
pub fn needs_continuation(block: &[u8]) -> bool {
    let mut ranges = [(0u16, 0u16); MAX_STATEMENTS];
    let count = split_statements(block, &mut ranges);
    let mut depth = 0usize;
    for range in &ranges[..count] {
        let statement = &block[range.0 as usize..range.1 as usize];
        if let Some((keyword, _)) = keyword(statement) {
            match keyword {
                "if" | "for" | "while" | "until" => depth += 1,
                "fi" | "done" => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
    }
    depth != 0
}

struct Global(UnsafeCell<State>);

// SAFETY: the shell is one ring-3 process with one execution thread; every
// access goes through the accessor below and no reference outlives a command.
unsafe impl Sync for Global {}

static STATE: Global = Global(UnsafeCell::new(State::new()));

/// The shell's one language state.
pub fn state() -> &'static mut State {
    // SAFETY: the shell has one thread; callers use the reference for one
    // command or one expansion and do not hold it across another call.
    unsafe { &mut *STATE.0.get() }
}

struct Block {
    bytes: [u8; BLOCK_BYTES],
    len: usize,
}

struct BlockCell(UnsafeCell<Block>);

// SAFETY: the block is written only while lines are accumulated and read
// only while one accumulated block executes; the shell has one thread.
unsafe impl Sync for BlockCell {}

static BLOCK: BlockCell = BlockCell(UnsafeCell::new(Block {
    bytes: [0; BLOCK_BYTES],
    len: 0,
}));

/// Forget the accumulated continuation block.
pub fn block_clear() {
    // SAFETY: one thread, and no block slice is live across this call.
    let block = unsafe { &mut *BLOCK.0.get() };
    block.len = 0;
}

/// Append one submitted line to the continuation block.
pub fn block_append(line: &[u8]) {
    // SAFETY: one thread, and no block slice is live during accumulation.
    let block = unsafe { &mut *BLOCK.0.get() };
    if line.is_empty() {
        return;
    }
    if block.len != 0 && block.len < BLOCK_BYTES {
        block.bytes[block.len] = b'\n';
        block.len += 1;
    }
    let room = BLOCK_BYTES - block.len;
    let take = line.len().min(room);
    block.bytes[block.len..block.len + take].copy_from_slice(&line[..take]);
    block.len += take;
}

/// The accumulated block, as one slice.
pub fn block_bytes() -> &'static [u8] {
    // SAFETY: the block is not mutated while a block slice is evaluated.
    let block = unsafe { &*BLOCK.0.get() };
    &block.bytes[..block.len]
}

/// Whether a continuation block is waiting for more lines.
pub fn block_open() -> bool {
    // SAFETY: one thread; the length is a plain read.
    let block = unsafe { &*BLOCK.0.get() };
    block.len != 0
}

#[cfg(test)]
mod tests {
    use std::prelude::v1::*;

    use super::Aliases;
    use super::Positional;
    use super::State;
    use super::Variables;
    use super::keyword;
    use super::needs_continuation;
    use super::split_statements;

    #[test]
    fn variables_are_set_read_and_updated() {
        let mut vars = Variables::new();
        assert!(vars.set(b"name", b"world"));
        assert_eq!(vars.get(b"name"), Some(b"world".as_slice()));
        assert!(vars.set(b"name", b"shell"));
        assert_eq!(vars.get(b"name"), Some(b"shell".as_slice()));
        assert!(!vars.set(b"1bad", b"x"));
        assert!(!vars.set(b"ok", &[b'x'; 64]));
        assert_eq!(vars.count(), 1);
    }

    #[test]
    fn expansion_reads_variables_positionals_and_status() {
        let mut state = State::new();
        assert!(state.vars.set(b"who", b"world"));
        let mut positional = Positional::new();
        assert!(positional.set(&[b"one".as_slice(), b"two".as_slice()]));
        state.positional = positional;
        state.last_status = false;
        let mut out = [0u8; 64];
        let length = state
            .expand(b"hi $who ${who} $1 $# $? $*", &mut out)
            .expect("fits");
        assert_eq!(&out[..length], b"hi world world one 2 1 one two");
    }

    #[test]
    fn an_alias_keeps_its_arguments() {
        let mut aliases = Aliases::new();
        assert!(aliases.set(b"ll", b"ls /tmp"));
        assert_eq!(aliases.get(b"ll"), Some(b"ls /tmp".as_slice()));
        let mut state = State::new();
        state.aliases = aliases;
        let mut out = [0u8; 32];
        let length = state.alias_expand(b"ll /data", &mut out).expect("alias");
        assert_eq!(&out[..length], b"ls /tmp /data");
        assert!(state.alias_expand(b"ls /tmp", &mut out).is_none());
    }

    #[test]
    fn statements_split_at_semicolons_and_newlines_outside_quotes() {
        let block = b"if true; then echo \"a;b\"; fi\nfor x in a b; do echo $x; done";
        let mut ranges = [(0u16, 0u16); super::MAX_STATEMENTS];
        let count = split_statements(block, &mut ranges);
        let statements: Vec<&[u8]> = ranges[..count]
            .iter()
            .map(|range| &block[range.0 as usize..range.1 as usize])
            .collect();
        assert_eq!(
            statements,
            vec![
                b"if true".as_slice(),
                b"then echo \"a;b\"".as_slice(),
                b"fi".as_slice(),
                b"for x in a b".as_slice(),
                b"do echo $x".as_slice(),
                b"done".as_slice()
            ]
        );
        assert_eq!(keyword(b"if true"), Some(("if", b"true".as_slice())));
        assert_eq!(keyword(b"ifconfig"), None);
    }

    #[test]
    fn an_unclosed_block_needs_continuation() {
        assert!(needs_continuation(b"if true; then"));
        assert!(!needs_continuation(b"if true; then echo yes; fi"));
        assert!(needs_continuation(b"for x in a b; do"));
        assert!(!needs_continuation(b"for x in a b; do echo $x; done"));
        assert!(!needs_continuation(b"echo if for while"));
    }

    #[test]
    fn positional_parameters_shift_left() {
        let mut positional = Positional::new();
        assert!(positional.set(&[b"a".as_slice(), b"b".as_slice(), b"c".as_slice()]));
        positional.shift(1);
        assert_eq!(positional.count(), 2);
        assert_eq!(positional.get(0), Some(b"b".as_slice()));
        positional.shift(5);
        assert_eq!(positional.count(), 0);
    }
}
