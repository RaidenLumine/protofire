//! libs/shell-core/src/records.rs
//!
//! Structured values for the shell: a small tagged value model, a fixed
//! schema, the operators a pipeline applies, and the text formatters that
//! cross back to bytes.
//!
//! ## Why this exists
//!
//! A text pipeline loses the fields the machine already knows: `ls` reads a
//! name, a kind and a size from the filesystem, formats them into one line,
//! and the next command has to parse the line back.  A record keeps those
//! fields as values, so `where` can compare a number as a number and
//! `select` can project without guessing column boundaries.
//!
//! ## Why an arena with a budget
//!
//! A row is a copyable value whose text is an offset into one byte arena the
//! set owns, and the arena, the row count and the field count all have hard
//! caps.  A set that would exceed a cap is refused before any byte is
//! written, so a pipe cannot grow without bound on a machine whose shell heap
//! never frees a block, and a failure names the limit instead of losing rows
//! quietly.  There is no interpreter and no object graph: the model stays
//! flat, fixed and cheap to copy.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// How many text bytes one record set may hold.
pub const TEXT_BUDGET: usize = 16 * 1024;
/// How many rows one record set may hold.
pub const ROW_BUDGET: usize = 512;
/// How many fields one record set may hold.
pub const FIELD_BUDGET: usize = 12;

/// A field's type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ty {
    Bool,
    Int,
    Uint,
    Text,
}

/// One field definition: its name and type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FieldDef {
    pub name: &'static str,
    pub ty: Ty,
}

/// A named schema: its fields in column order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Schema {
    pub name: &'static str,
    pub fields: &'static [FieldDef],
}

/// One directory entry, as the filesystem commands know it.
pub static ENTRY_SCHEMA: Schema = Schema {
    name: "entry",
    fields: &[
        FieldDef {
            name: "name",
            ty: Ty::Text,
        },
        FieldDef {
            name: "kind",
            ty: Ty::Text,
        },
        FieldDef {
            name: "size",
            ty: Ty::Uint,
        },
    ],
};

/// A one-row result of `count`.
pub static COUNT_SCHEMA: Schema = Schema {
    name: "count",
    fields: &[FieldDef {
        name: "count",
        ty: Ty::Uint,
    }],
};

/// One file's stat row, as `stat --records` emits it.
pub static STAT_SCHEMA: Schema = Schema {
    name: "stat",
    fields: &[
        FieldDef {
            name: "name",
            ty: Ty::Text,
        },
        FieldDef {
            name: "kind",
            ty: Ty::Text,
        },
        FieldDef {
            name: "size",
            ty: Ty::Uint,
        },
        FieldDef {
            name: "mode",
            ty: Ty::Uint,
        },
        FieldDef {
            name: "uid",
            ty: Ty::Uint,
        },
        FieldDef {
            name: "gid",
            ty: Ty::Uint,
        },
        FieldDef {
            name: "created",
            ty: Ty::Uint,
        },
        FieldDef {
            name: "modified",
            ty: Ty::Uint,
        },
        FieldDef {
            name: "accessed",
            ty: Ty::Uint,
        },
    ],
};

/// One process row, as `ps --records` emits it.
pub static PROCESS_SCHEMA: Schema = Schema {
    name: "process",
    fields: &[
        FieldDef {
            name: "pid",
            ty: Ty::Uint,
        },
        FieldDef {
            name: "parent",
            ty: Ty::Uint,
        },
        FieldDef {
            name: "state",
            ty: Ty::Text,
        },
        FieldDef {
            name: "status",
            ty: Ty::Uint,
        },
    ],
};

/// One mounted filesystem, as `df --records` emits it.
pub static MOUNT_SCHEMA: Schema = Schema {
    name: "mount",
    fields: &[
        FieldDef {
            name: "device",
            ty: Ty::Text,
        },
        FieldDef {
            name: "kind",
            ty: Ty::Text,
        },
        FieldDef {
            name: "target",
            ty: Ty::Text,
        },
    ],
};

/// One path a `find` matched.
pub static FOUND_SCHEMA: Schema = Schema {
    name: "found",
    fields: &[
        FieldDef {
            name: "path",
            ty: Ty::Text,
        },
        FieldDef {
            name: "kind",
            ty: Ty::Text,
        },
    ],
};

/// One entry of a `tree` walk, with its depth under the root.
pub static TREE_SCHEMA: Schema = Schema {
    name: "tree",
    fields: &[
        FieldDef {
            name: "path",
            ty: Ty::Text,
        },
        FieldDef {
            name: "kind",
            ty: Ty::Text,
        },
        FieldDef {
            name: "depth",
            ty: Ty::Uint,
        },
    ],
};

/// A process state as `ps` names it.
pub fn process_state_name(state: crate::sys::ProcessState) -> &'static [u8] {
    use crate::sys::ProcessState;
    match state {
        ProcessState::Runnable => b"runnable",
        ProcessState::Sleeping => b"sleeping",
        ProcessState::Blocked => b"blocked",
        ProcessState::Waiting => b"waiting",
        ProcessState::Finished => b"finished",
        ProcessState::Unknown => b"unknown",
    }
}

/// A directory entry's kind as the text the shell already prints.
pub fn kind_name(kind: crate::sys::FileKind) -> &'static [u8] {
    use crate::sys::FileKind;
    match kind {
        FileKind::Directory => b"directory",
        FileKind::File => b"file",
        FileKind::Device => b"device",
        FileKind::Symlink => b"symlink",
        FileKind::Other => b"unknown",
    }
}

/// A text value's place in its set's arena: where it starts and how long it
/// is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextRef {
    offset: u32,
    len: u32,
}

/// One field's value.
///
/// Copy, because text is a reference into the set's arena and not a buffer
/// the value owns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Value {
    Null,
    Bool(bool),
    Int(i64),
    Uint(u64),
    Text(TextRef),
}

/// One cell a caller hands `push_row`, before it lands in the arena.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cell<'a> {
    Null,
    Bool(bool),
    Int(i64),
    Uint(u64),
    Text(&'a [u8]),
}

/// A set of rows sharing one schema, with a bounded text arena.
#[derive(Clone, Debug)]
pub struct RecordSet {
    name: &'static str,
    fields: Vec<FieldDef>,
    /// Rows packed back to back, `fields.len()` values each.
    values: Vec<Value>,
    /// The arena the `Text` values point into.
    text: Vec<u8>,
}

impl RecordSet {
    /// An empty set over `schema`'s fields.
    pub fn new(schema: &Schema) -> Self {
        Self {
            name: schema.name,
            fields: schema.fields.to_vec(),
            values: Vec::new(),
            text: Vec::new(),
        }
    }

    /// A set over an explicit field list, which a projection builds.
    fn with_fields(name: &'static str, fields: Vec<FieldDef>) -> Self {
        Self {
            name,
            fields,
            values: Vec::new(),
            text: Vec::new(),
        }
    }

    pub fn name(&self) -> &'static str {
        self.name
    }

    pub fn fields(&self) -> &[FieldDef] {
        &self.fields
    }

    /// How many columns a row has.
    pub fn width(&self) -> usize {
        self.fields.len()
    }

    /// How many rows the set holds.
    pub fn len(&self) -> usize {
        if self.width() == 0 {
            0
        } else {
            self.values.len() / self.width()
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// One row's values, or an empty slice for a row the set lacks.
    pub fn row(&self, index: usize) -> &[Value] {
        let width = self.width();
        if width == 0 || index >= self.len() {
            return &[];
        }
        let start = index * width;
        &self.values[start..start + width]
    }

    /// The bytes a text value names, or an empty slice for a non-text value.
    pub fn text_of(&self, value: &Value) -> &[u8] {
        match value {
            Value::Text(reference) => {
                let start = reference.offset as usize;
                let end = start + reference.len as usize;
                self.text.get(start..end).unwrap_or(&[])
            }
            _ => &[],
        }
    }

    /// The column index of `name`, or `None` when the schema lacks it.
    pub fn field_index(&self, name: &str) -> Option<usize> {
        self.fields.iter().position(|field| field.name == name)
    }

    /// Put bytes in the arena, answering where they landed.
    fn intern(&mut self, bytes: &[u8]) -> Result<TextRef, &'static str> {
        let end = self
            .text
            .len()
            .checked_add(bytes.len())
            .ok_or("record set is full")?;
        if end > TEXT_BUDGET {
            return Err("record set is full");
        }
        let offset = self.text.len() as u32;
        self.text.extend_from_slice(bytes);
        Ok(TextRef {
            offset,
            len: bytes.len() as u32,
        })
    }

    /// Why a row of `cells` cannot land in the set, if it cannot.
    fn floor_check(&self, cells: &[Cell<'_>]) -> Result<(), &'static str> {
        if cells.len() != self.width() {
            return Err("row width does not match schema");
        }
        if self.len() >= ROW_BUDGET {
            return Err("record set is full");
        }
        let need: usize = cells
            .iter()
            .map(|cell| match cell {
                Cell::Text(bytes) => bytes.len(),
                _ => 0,
            })
            .sum();
        if self.text.len().saturating_add(need) > TEXT_BUDGET {
            return Err("record set is full");
        }
        Ok(())
    }

    /// Append one row, refusing a width that does not match the schema or a
    /// row that would exceed the set's budget.
    pub fn push_row(&mut self, cells: &[Cell<'_>]) -> Result<(), &'static str> {
        self.floor_check(cells)?;
        let before = self.text.len();
        let mut row = [Value::Null; FIELD_BUDGET];
        for (index, cell) in cells.iter().enumerate() {
            row[index] = match cell {
                Cell::Null => Value::Null,
                Cell::Bool(value) => Value::Bool(*value),
                Cell::Int(value) => Value::Int(*value),
                Cell::Uint(value) => Value::Uint(*value),
                Cell::Text(bytes) => match self.intern(bytes) {
                    Ok(reference) => Value::Text(reference),
                    Err(error) => {
                        self.text.truncate(before);
                        return Err(error);
                    }
                },
            };
        }
        self.values.extend_from_slice(&row[..cells.len()]);
        Ok(())
    }

    /// Append a row copied out of `source`, interning its text again in this
    /// set's arena.
    fn append_row_from(&mut self, source: &RecordSet, row: &[Value]) -> Result<(), &'static str> {
        if row.len() != self.width() {
            return Err("row width does not match schema");
        }
        if self.len() >= ROW_BUDGET {
            return Err("record set is full");
        }
        let need: usize = row
            .iter()
            .map(|value| match value {
                Value::Text(reference) => reference.len as usize,
                _ => 0,
            })
            .sum();
        if self.text.len().saturating_add(need) > TEXT_BUDGET {
            return Err("record set is full");
        }
        let before = self.text.len();
        for value in row {
            let copied = match value {
                Value::Text(_) => {
                    let bytes = source.text_of(value);
                    match self.intern(bytes) {
                        Ok(reference) => Value::Text(reference),
                        Err(error) => {
                            self.text.truncate(before);
                            return Err(error);
                        }
                    }
                }
                other => *other,
            };
            self.values.push(copied);
        }
        Ok(())
    }
}

/// The structured channel carried through a pipeline instead of a pipe's
/// bytes.
///
/// One bus lives in the context for the whole line, so the left command's
/// records are what the right command takes.  `piped` says whether the line
/// is a pipe, which is what tells a producer to emit records rather than
/// render text for a terminal.  `next_structured` says whether the next stage
/// reads records: an operator that has another record stage after it hands
/// its result back to the bus, and one that ends the line renders it.
#[derive(Default)]
pub struct RecordBus {
    set: Option<RecordSet>,
    piped: bool,
    next_structured: bool,
}

impl RecordBus {
    pub const fn new() -> Self {
        Self {
            set: None,
            piped: false,
            next_structured: false,
        }
    }

    /// Enter a pipe: from here a producer emits records and an operator may
    /// take them.
    pub fn begin_pipe(&mut self) {
        self.piped = true;
        self.next_structured = false;
        self.set = None;
    }

    /// Leave a pipe, dropping any records nobody took.
    pub fn end_pipe(&mut self) {
        self.piped = false;
        self.next_structured = false;
        self.set = None;
    }

    pub fn piped(&self) -> bool {
        self.piped
    }

    /// Tell the current stage whether the next stage reads records.
    pub fn set_next_structured(&mut self, next_structured: bool) {
        self.next_structured = next_structured;
    }

    /// Whether the next stage reads records.
    pub fn next_structured(&self) -> bool {
        self.next_structured
    }

    pub fn put(&mut self, set: RecordSet) {
        self.set = Some(set);
    }

    pub fn take(&mut self) -> Option<RecordSet> {
        self.set.take()
    }
}

/// The comparison a `where` clause applies to one field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompareOp {
    Eq,
    Ne,
    Gt,
    Ge,
    Lt,
    Le,
}

/// Parse a comparison word.  Both the word and the symbolic spelling are
/// accepted, because the tokenizer leaves a quoted symbol intact and the
/// unquoted ones are redirection operators.
pub fn parse_compare_op(token: &[u8]) -> Option<CompareOp> {
    match token {
        b"eq" | b"==" => Some(CompareOp::Eq),
        b"ne" | b"!=" => Some(CompareOp::Ne),
        b"gt" | b">" => Some(CompareOp::Gt),
        b"ge" | b">=" => Some(CompareOp::Ge),
        b"lt" | b"<" => Some(CompareOp::Lt),
        b"le" | b"<=" => Some(CompareOp::Le),
        _ => None,
    }
}

fn parse_u64(bytes: &[u8]) -> Option<u64> {
    core::str::from_utf8(bytes).ok()?.parse::<u64>().ok()
}

fn parse_i64(bytes: &[u8]) -> Option<i64> {
    core::str::from_utf8(bytes).ok()?.parse::<i64>().ok()
}

fn parse_bool(bytes: &[u8]) -> Option<bool> {
    match bytes {
        b"true" | b"1" => Some(true),
        b"false" | b"0" => Some(false),
        _ => None,
    }
}

/// Compare a field value to a literal of the field's own type.
fn compare_literal(
    set: &RecordSet,
    ty: Ty,
    value: &Value,
    literal: &[u8],
) -> Option<core::cmp::Ordering> {
    match (ty, value) {
        (Ty::Uint, Value::Uint(v)) => Some(v.cmp(&parse_u64(literal)?)),
        (Ty::Int, Value::Int(v)) => Some(v.cmp(&parse_i64(literal)?)),
        (Ty::Bool, Value::Bool(v)) => Some(v.cmp(&parse_bool(literal)?)),
        (Ty::Text, Value::Text(_)) => Some(set.text_of(value).cmp(literal)),
        _ => None,
    }
}

fn matches_op(op: CompareOp, ordering: core::cmp::Ordering) -> bool {
    use core::cmp::Ordering;
    match op {
        CompareOp::Eq => ordering == Ordering::Equal,
        CompareOp::Ne => ordering != Ordering::Equal,
        CompareOp::Gt => ordering == Ordering::Greater,
        CompareOp::Ge => ordering != Ordering::Less,
        CompareOp::Lt => ordering == Ordering::Less,
        CompareOp::Le => ordering != Ordering::Greater,
    }
}

/// `where`: keep the rows whose `field` satisfies `op literal`.
pub fn where_filter(
    set: &RecordSet,
    field: &str,
    op: CompareOp,
    literal: &[u8],
) -> Result<RecordSet, String> {
    let Some(index) = set.field_index(field) else {
        return Err(format!("no such field: {field}"));
    };
    let ty = set.fields[index].ty;
    let mut out = RecordSet::with_fields(set.name, set.fields.clone());
    for row_index in 0..set.len() {
        let row = set.row(row_index);
        if let Some(ordering) = compare_literal(set, ty, &row[index], literal)
            && matches_op(op, ordering)
        {
            out.append_row_from(set, row).map_err(String::from)?;
        }
    }
    Ok(out)
}

/// `select`: project the named fields, in the order they are named.
pub fn select_fields(set: &RecordSet, names: &[&str]) -> Result<RecordSet, String> {
    if names.len() > FIELD_BUDGET {
        return Err(format!("too many fields: the most is {FIELD_BUDGET}"));
    }
    let mut indices = Vec::new();
    let mut fields = Vec::new();
    for name in names {
        let Some(index) = set.field_index(name) else {
            return Err(format!("no such field: {name}"));
        };
        indices.push(index);
        fields.push(set.fields[index]);
    }
    let mut out = RecordSet::with_fields(set.name, fields);
    for row_index in 0..set.len() {
        let row = set.row(row_index);
        let mut projected = [Value::Null; FIELD_BUDGET];
        for (at, &index) in indices.iter().enumerate() {
            projected[at] = row[index];
        }
        out.append_row_from(set, &projected[..indices.len()])
            .map_err(String::from)?;
    }
    Ok(out)
}

fn compare_values(set: &RecordSet, ty: Ty, a: &Value, b: &Value) -> Option<core::cmp::Ordering> {
    match (ty, a, b) {
        (Ty::Uint, Value::Uint(x), Value::Uint(y)) => Some(x.cmp(y)),
        (Ty::Int, Value::Int(x), Value::Int(y)) => Some(x.cmp(y)),
        (Ty::Bool, Value::Bool(x), Value::Bool(y)) => Some(x.cmp(y)),
        (Ty::Text, Value::Text(_), Value::Text(_)) => Some(set.text_of(a).cmp(set.text_of(b))),
        _ => None,
    }
}

/// `sort`: order the rows by one field.
pub fn sort_rows(set: &RecordSet, field: &str, reverse: bool) -> Result<RecordSet, String> {
    let Some(index) = set.field_index(field) else {
        return Err(format!("no such field: {field}"));
    };
    let ty = set.fields[index].ty;
    let mut order: Vec<usize> = (0..set.len()).collect();
    order.sort_by(|&a, &b| {
        let ordering = compare_values(set, ty, &set.row(a)[index], &set.row(b)[index])
            .unwrap_or(core::cmp::Ordering::Equal);
        if reverse {
            ordering.reverse()
        } else {
            ordering
        }
    });
    let mut out = RecordSet::with_fields(set.name, set.fields.clone());
    for row_index in order {
        out.append_row_from(set, set.row(row_index))
            .map_err(String::from)?;
    }
    Ok(out)
}

/// `count`: a one-row, one-field set holding the number of rows.
pub fn count_rows(set: &RecordSet) -> RecordSet {
    let mut out = RecordSet::new(&COUNT_SCHEMA);
    let _ = out.push_row(&[Cell::Uint(set.len() as u64)]);
    out
}

/// Append `value` in base 10 without pulling `core::fmt::Formatter` onto the
/// shell's single-page stack.
fn push_u64(out: &mut Vec<u8>, mut value: u64) {
    let mut digits = [0u8; 20];
    let mut at = digits.len();
    loop {
        at -= 1;
        digits[at] = b'0' + (value % 10) as u8;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    out.extend_from_slice(&digits[at..]);
}

/// Append signed `value` in base 10 without `core::fmt::Formatter`.
fn push_i64(out: &mut Vec<u8>, value: i64) {
    if value < 0 {
        out.push(b'-');
    }
    push_u64(out, value.unsigned_abs());
}

/// A value's bytes as text.
fn value_text(set: &RecordSet, value: &Value) -> Vec<u8> {
    match value {
        Value::Null => Vec::new(),
        Value::Bool(true) => b"true".to_vec(),
        Value::Bool(false) => b"false".to_vec(),
        Value::Int(v) => {
            let mut buf = Vec::new();
            push_i64(&mut buf, *v);
            buf
        }
        Value::Uint(v) => {
            let mut buf = Vec::new();
            push_u64(&mut buf, *v);
            buf
        }
        Value::Text(_) => set.text_of(value).to_vec(),
    }
}

fn write_table_row(out: &mut Vec<u8>, set: &RecordSet, row: &[Value], widths: &[usize]) {
    for (index, value) in row.iter().enumerate() {
        let cell = value_text(set, value);
        out.extend_from_slice(&cell);
        if index + 1 < row.len() {
            let pad = widths[index].saturating_sub(cell.len()) + 2;
            out.extend(core::iter::repeat_n(b' ', pad));
        }
    }
    out.push(b'\n');
}

/// Render the set as an aligned text table with a header row.
pub fn format_table(set: &RecordSet) -> Vec<u8> {
    let mut widths: Vec<usize> = set.fields.iter().map(|f| f.name.len()).collect();
    for row_index in 0..set.len() {
        for (index, value) in set.row(row_index).iter().enumerate() {
            widths[index] = widths[index].max(value_text(set, value).len());
        }
    }
    let mut out = Vec::new();
    write_table_header(&mut out, &set.fields, &widths);
    for row_index in 0..set.len() {
        write_table_row(&mut out, set, set.row(row_index), &widths);
    }
    out
}

fn write_table_header(out: &mut Vec<u8>, fields: &[FieldDef], widths: &[usize]) {
    for (index, field) in fields.iter().enumerate() {
        out.extend_from_slice(field.name.as_bytes());
        if index + 1 < fields.len() {
            let pad = widths[index].saturating_sub(field.name.len()) + 2;
            out.extend(core::iter::repeat_n(b' ', pad));
        }
    }
    out.push(b'\n');
}

fn write_csv_row(out: &mut Vec<u8>, cells: &[Vec<u8>]) {
    for (index, cell) in cells.iter().enumerate() {
        if index > 0 {
            out.push(b',');
        }
        let needs_quote = cell
            .iter()
            .any(|&byte| byte == b',' || byte == b'"' || byte == b'\n');
        if needs_quote {
            out.push(b'"');
            for &byte in cell {
                if byte == b'"' {
                    out.push(b'"');
                }
                out.push(byte);
            }
            out.push(b'"');
        } else {
            out.extend_from_slice(cell);
        }
    }
    out.push(b'\n');
}

/// Render the set as comma-separated text with a header row.
pub fn format_csv(set: &RecordSet) -> Vec<u8> {
    let mut out = Vec::new();
    let header: Vec<Vec<u8>> = set
        .fields
        .iter()
        .map(|field| field.name.as_bytes().to_vec())
        .collect();
    write_csv_row(&mut out, &header);
    for row_index in 0..set.len() {
        let cells: Vec<Vec<u8>> = set
            .row(row_index)
            .iter()
            .map(|value| value_text(set, value))
            .collect();
        write_csv_row(&mut out, &cells);
    }
    out
}

fn write_json_string(out: &mut Vec<u8>, bytes: &[u8]) {
    out.push(b'"');
    for &byte in bytes {
        match byte {
            b'"' => out.extend_from_slice(b"\\\""),
            b'\\' => out.extend_from_slice(b"\\\\"),
            b'\n' => out.extend_from_slice(b"\\n"),
            b'\r' => out.extend_from_slice(b"\\r"),
            b'\t' => out.extend_from_slice(b"\\t"),
            0x00..=0x1f => {
                const HEX: &[u8; 16] = b"0123456789abcdef";
                out.extend_from_slice(b"\\u00");
                out.push(HEX[(byte >> 4) as usize]);
                out.push(HEX[(byte & 0x0f) as usize]);
            }
            _ => out.push(byte),
        }
    }
    out.push(b'"');
}

/// Render the set as a JSON array of objects, one per row.
pub fn format_json(set: &RecordSet) -> Vec<u8> {
    let mut out = Vec::new();
    out.push(b'[');
    for row_index in 0..set.len() {
        if row_index > 0 {
            out.push(b',');
        }
        out.push(b'{');
        for (column, field) in set.fields.iter().enumerate() {
            if column > 0 {
                out.push(b',');
            }
            write_json_string(&mut out, field.name.as_bytes());
            out.push(b':');
            let value = set.row(row_index)[column];
            match value {
                Value::Null => out.extend_from_slice(b"null"),
                Value::Bool(true) => out.extend_from_slice(b"true"),
                Value::Bool(false) => out.extend_from_slice(b"false"),
                Value::Int(v) => push_i64(&mut out, v),
                Value::Uint(v) => push_u64(&mut out, v),
                Value::Text(_) => write_json_string(&mut out, set.text_of(&value)),
            }
        }
        out.push(b'}');
    }
    out.push(b']');
    out.push(b'\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    fn sample() -> RecordSet {
        let mut set = RecordSet::new(&ENTRY_SCHEMA);
        set.push_row(&[Cell::Text(b"a.txt"), Cell::Text(b"file"), Cell::Uint(10)])
            .unwrap();
        set.push_row(&[Cell::Text(b"dir"), Cell::Text(b"directory"), Cell::Uint(0)])
            .unwrap();
        set.push_row(&[Cell::Text(b"b.txt"), Cell::Text(b"file"), Cell::Uint(5)])
            .unwrap();
        set
    }

    #[test]
    fn where_filters_a_numeric_field() {
        let sample = sample();
        let kept = where_filter(&sample, "size", CompareOp::Gt, b"6").unwrap();
        assert_eq!(kept.len(), 1);
        assert_eq!(kept.text_of(&kept.row(0)[0]), b"a.txt");
    }

    #[test]
    fn where_filters_a_text_field() {
        let kept = where_filter(&sample(), "kind", CompareOp::Eq, b"file").unwrap();
        assert_eq!(kept.len(), 2);
    }

    #[test]
    fn select_projects_the_named_fields_in_order() {
        let picked = select_fields(&sample(), &["size", "name"]).unwrap();
        assert_eq!(picked.fields()[0].name, "size");
        assert_eq!(picked.fields()[1].name, "name");
        assert_eq!(picked.len(), 3);
        assert_eq!(picked.text_of(&picked.row(0)[1]), b"a.txt");
    }

    #[test]
    fn sort_orders_by_number_not_by_text() {
        let sorted = sort_rows(&sample(), "size", false).unwrap();
        let sizes: Vec<Value> = (0..sorted.len()).map(|i| sorted.row(i)[2]).collect();
        assert_eq!(sizes, vec![Value::Uint(0), Value::Uint(5), Value::Uint(10)]);
    }

    #[test]
    fn sort_reverses_when_asked() {
        let sorted = sort_rows(&sample(), "size", true).unwrap();
        assert_eq!(sorted.row(0)[2], Value::Uint(10));
    }

    #[test]
    fn table_alignment_and_csv_rendering_are_stable() {
        let sample = sample();
        let table = format_table(&sample);
        let text = core::str::from_utf8(&table).unwrap();
        assert!(text.starts_with("name "), "header starts the table");
        assert!(text.contains("a.txt"));
        let csv = format_csv(&sample);
        let text = core::str::from_utf8(&csv).unwrap();
        assert!(text.starts_with("name,kind,size\n"));
        assert!(text.contains("a.txt,file,10\n"));
    }

    #[test]
    fn count_is_a_one_row_schema() {
        let counted = count_rows(&sample());
        assert_eq!(counted.len(), 1);
        assert_eq!(counted.row(0)[0], Value::Uint(3));
    }

    #[test]
    fn json_renders_typed_values_and_escapes_text() {
        let mut set = RecordSet::new(&ENTRY_SCHEMA);
        set.push_row(&[Cell::Text(b"a\"b"), Cell::Text(b"file"), Cell::Uint(10)])
            .unwrap();
        let json = format_json(&set);
        assert_eq!(
            json,
            b"[{\"name\":\"a\\\"b\",\"kind\":\"file\",\"size\":10}]\n"
        );
    }

    #[test]
    fn the_arena_refuses_a_row_past_the_budget() {
        let mut set = RecordSet::new(&ENTRY_SCHEMA);
        for _ in 0..ROW_BUDGET {
            set.push_row(&[Cell::Text(b"x"), Cell::Text(b"file"), Cell::Uint(1)])
                .unwrap();
        }
        assert_eq!(
            set.push_row(&[Cell::Text(b"x"), Cell::Text(b"file"), Cell::Uint(1)]),
            Err("record set is full")
        );
        assert_eq!(set.len(), ROW_BUDGET);
    }

    #[test]
    fn the_arena_refuses_text_past_the_budget() {
        let mut set = RecordSet::new(&ENTRY_SCHEMA);
        let big = vec![b'x'; TEXT_BUDGET];
        assert_eq!(
            set.push_row(&[Cell::Text(&big), Cell::Text(b"file"), Cell::Uint(1)]),
            Err("record set is full")
        );
        assert_eq!(set.len(), 0, "no partial row survives a refusal");
        assert_eq!(
            set.push_row(&[Cell::Text(b"ok"), Cell::Text(b"file"), Cell::Uint(1)]),
            Ok(()),
            "the arena is untouched after a refusal"
        );
    }
}
