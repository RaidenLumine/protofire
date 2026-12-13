//! libs/inflate/src/decoder.rs
//!
//! The decoder itself: the bit reader, the canonical Huffman walk, the
//! three block kinds and the back-references they copy.  The crate-level
//! document in `lib.rs` says what the crate is and why it sits where it
//! sits; this file is the machine those words describe.

/// Why a stream refused to decode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InflateError {
    /// The input ended in the middle of a block, a code, or a copy.
    Truncated,
    /// A length the format forbids: an invalid block type, a table that does
    /// not decode, a distance past what has been written, a stored block
    /// whose length is not its own complement.
    Corrupt,
    /// The next output byte would land past the buffer's end.  The caller
    /// sized the buffer to the stream's own declaration, so this is what a
    /// stream that disagrees with it reads as.
    OutputOverrun,
    /// The zlib wrapper's Adler-32 does not match the bytes this decoder
    /// wrote.  The stream decoded, and none of it can be trusted.
    ChecksumMismatch,
}

/// Decode a raw DEFLATE stream into `out`, answering how many bytes it
/// wrote.
///
/// The stream ends when its final block ends.  A stream that would write
/// past `out`'s end is refused rather than truncated, because the callers
/// pass the length the volume itself declared.
pub fn inflate(input: &[u8], out: &mut [u8]) -> Result<usize, InflateError> {
    let mut decoder = Decoder {
        input,
        bitpos: 0,
        out,
        written: 0,
    };
    decoder.blocks().map(|(written, _consumed)| written)
}

/// Decode a zlib stream -- RFC 1950's two-byte header, the DEFLATE body,
/// then the Adler-32 of everything the body produced -- into `out`, and
/// check the checksum.
pub fn inflate_zlib(input: &[u8], out: &mut [u8]) -> Result<usize, InflateError> {
    // The header: CMF then FLG.  CM must be 8 (deflate) and the two bytes
    // together are a multiple of 31.
    if input.len() < 6 {
        return Err(InflateError::Truncated);
    }
    let cmf = input[0] as u32;
    let flg = input[1] as u32;
    if cmf & 0x0F != 8 || !(cmf << 8 | flg).is_multiple_of(31) {
        return Err(InflateError::Corrupt);
    }

    let mut decoder = Decoder {
        input: &input[2..],
        bitpos: 0,
        out,
        written: 0,
    };
    let (written, consumed) = decoder.blocks()?;

    // The checksum follows the final block -- byte-aligned, because a
    // stored block and the end of a Huffman block both leave the bit cursor
    // on an edge the format defines as a boundary -- and the body's bytes
    // begin at 2, so the trailer is at 2 plus what the body consumed.
    let at = 2 + consumed;
    if at + 4 > input.len() {
        return Err(InflateError::Truncated);
    }
    // RFC 1950 stores the checksum most significant first.
    let stored = u32::from_be_bytes([input[at], input[at + 1], input[at + 2], input[at + 3]]);
    if adler32(&out[..written]) != stored {
        return Err(InflateError::ChecksumMismatch);
    }
    Ok(written)
}

/// The Adler-32 of `data`, as RFC 1950 defines it: two 16-bit running sums,
/// the second weighted, both modulo 65521.
fn adler32(data: &[u8]) -> u32 {
    let mut a: u32 = 1;
    let mut b: u32 = 0;
    for &byte in data {
        a = (a + byte as u32) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

/// The bits of the input stream, least-significant first, as RFC 1951 reads
/// them.
struct BitReader<'a> {
    input: &'a [u8],
    bitpos: usize,
}

impl<'a> BitReader<'a> {
    fn bits(&mut self, count: u32) -> Result<u32, InflateError> {
        let mut value = 0u32;
        for i in 0..count {
            let at = self.bitpos + i as usize;
            let byte = *self.input.get(at / 8).ok_or(InflateError::Truncated)?;
            value |= (((byte >> (at % 8)) & 1) as u32) << i;
        }
        self.bitpos += count as usize;
        Ok(value)
    }
}

/// A canonical Huffman table held as its code lengths, decoded the way RFC
/// 1951 states the encoding: codes are assigned in order of length and,
/// within a length, in symbol order, so a walk that compares the bits read
/// so far against each length's first code finds the symbol without a tree.
struct Huffman {
    /// How many codes carry each length 1..=15.
    counts: [u16; 16],
    /// The symbols in canonical order, shortest codes first and, within a
    /// length, ascending by symbol.
    symbols: [u16; 288],
}

impl Huffman {
    /// Build the table from `lengths`, one code length per symbol, zero
    /// meaning the symbol carries no code.  An over-subscribed set -- more
    /// codes than the lengths can hold -- is corrupt by construction; an
    /// under-subscribed one builds, and the stream that walks into one of
    /// its unassigned codes is refused at the walk, which is also how the
    /// one-code distance table a block with no back-references may carry
    /// stays legal.
    fn build(lengths: &[u8]) -> Result<Self, InflateError> {
        let mut counts = [0u16; 16];
        for &length in lengths {
            if length as usize > 15 {
                return Err(InflateError::Corrupt);
            }
            counts[length as usize] += 1;
        }
        let mut total = 0u32;
        for (length, count) in counts.iter().enumerate().skip(1) {
            total += (*count as u32) << (15 - length);
        }
        if total > 1 << 15 {
            return Err(InflateError::Corrupt);
        }

        let mut symbols = [0u16; 288];
        let mut at = 0usize;
        let mut next = [0usize; 16];
        for length in 1..16 {
            next[length] = at;
            at += counts[length] as usize;
        }
        for (symbol, &length) in lengths.iter().enumerate() {
            if length != 0 {
                symbols[next[length as usize]] = symbol as u16;
                next[length as usize] += 1;
            }
        }
        Ok(Huffman { counts, symbols })
    }

    /// Decode one symbol, one bit at a time, against each length's first
    /// code: `first` is that code and `index` is where its symbols start.
    fn decode(&self, bits: &mut BitReader) -> Result<u16, InflateError> {
        let mut code = 0i32;
        let mut first = 0i32;
        let mut index = 0i32;
        for length in 1..16 {
            code |= bits.bits(1)? as i32;
            let count = self.counts[length] as i32;
            if code - first < count {
                return Ok(self.symbols[(index + (code - first)) as usize]);
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err(InflateError::Corrupt)
    }
}

/// The fixed Huffman tables RFC 1951 defines, built the same way a dynamic
/// table is, from the lengths the format fixes.
fn fixed_tables() -> (Huffman, Huffman) {
    let mut lengths = [0u8; 288];
    for (symbol, length) in lengths.iter_mut().enumerate() {
        *length = match symbol {
            0..=143 => 8,
            144..=255 => 9,
            256..=279 => 7,
            _ => 8,
        };
    }
    let literal = Huffman::build(&lengths).expect("the fixed literal table is complete");
    let distance = Huffman::build(&[5u8; 30]).expect("the fixed distance table is complete");
    (literal, distance)
}

/// The base values and extra bits RFC 1951 gives the length codes 257..=285.
const LENGTH_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LENGTH_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
/// The same for the distance codes 0..=29.
const DISTANCE_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DISTANCE_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];
/// The order a dynamic block's code-length code lists its own lengths in.
const CODE_LENGTH_ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

/// The one decoder, over one stream and one output buffer.
struct Decoder<'a> {
    input: &'a [u8],
    bitpos: usize,
    out: &'a mut [u8],
    written: usize,
}

impl<'a> Decoder<'a> {
    /// Decode blocks until the final one ends, answering the bytes written
    /// and the input bytes consumed -- the second is what the zlib wrapper
    /// needs to find its checksum.
    fn blocks(&mut self) -> Result<(usize, usize), InflateError> {
        let (literal, distance) = fixed_tables();
        loop {
            let last = self.bits(1)?;
            let kind = self.bits(2)?;
            match kind {
                0 => self.stored_block()?,
                1 => self.huffman_block(&literal, &distance)?,
                2 => {
                    let (literal, distance) = self.dynamic_tables()?;
                    self.huffman_block(&literal, &distance)?;
                }
                _ => return Err(InflateError::Corrupt),
            }
            if last == 1 {
                break;
            }
        }
        Ok((self.written, self.bitpos.div_ceil(8)))
    }

    fn bits(&mut self, count: u32) -> Result<u32, InflateError> {
        let mut bits = BitReader {
            input: self.input,
            bitpos: self.bitpos,
        };
        let value = bits.bits(count)?;
        self.bitpos = bits.bitpos;
        Ok(value)
    }

    fn put_byte(&mut self, byte: u8) -> Result<(), InflateError> {
        if self.written >= self.out.len() {
            return Err(InflateError::OutputOverrun);
        }
        self.out[self.written] = byte;
        self.written += 1;
        Ok(())
    }

    /// A stored block: byte-aligned, a 16-bit length and its one's
    /// complement, then the bytes themselves.
    fn stored_block(&mut self) -> Result<(), InflateError> {
        self.bitpos = self.bitpos.div_ceil(8) * 8;
        let lo = *self
            .input
            .get(self.bitpos / 8)
            .ok_or(InflateError::Truncated)?;
        let hi = *self
            .input
            .get(self.bitpos / 8 + 1)
            .ok_or(InflateError::Truncated)?;
        let nlo = *self
            .input
            .get(self.bitpos / 8 + 2)
            .ok_or(InflateError::Truncated)?;
        let nhi = *self
            .input
            .get(self.bitpos / 8 + 3)
            .ok_or(InflateError::Truncated)?;
        self.bitpos += 32;
        let length = (lo as usize) | ((hi as usize) << 8);
        let complement = (nlo as usize) | ((nhi as usize) << 8);
        if length ^ 0xFFFF != complement {
            return Err(InflateError::Corrupt);
        }
        for _ in 0..length {
            let at = self.bitpos / 8;
            let byte = *self.input.get(at).ok_or(InflateError::Truncated)?;
            self.bitpos += 8;
            self.put_byte(byte)?;
        }
        Ok(())
    }

    /// One Huffman block: literals and lengths from `literal`, distances
    /// from `distance`, ending at the end-of-block symbol 256.
    fn huffman_block(&mut self, literal: &Huffman, distance: &Huffman) -> Result<(), InflateError> {
        let mut bits = BitReader {
            input: self.input,
            bitpos: self.bitpos,
        };
        loop {
            let symbol = literal.decode(&mut bits)?;
            self.bitpos = bits.bitpos;
            if symbol == 256 {
                return Ok(());
            }
            if symbol < 256 {
                self.put_byte(symbol as u8)?;
                continue;
            }
            let at = (symbol - 257) as usize;
            if at >= LENGTH_BASE.len() {
                return Err(InflateError::Corrupt);
            }
            let length = LENGTH_BASE[at] as usize + bits.bits(LENGTH_EXTRA[at] as u32)? as usize;
            self.bitpos = bits.bitpos;

            let dist_symbol = distance.decode(&mut bits)? as usize;
            self.bitpos = bits.bitpos;
            if dist_symbol >= DISTANCE_BASE.len() {
                return Err(InflateError::Corrupt);
            }
            let back = DISTANCE_BASE[dist_symbol] as usize
                + bits.bits(DISTANCE_EXTRA[dist_symbol] as u32)? as usize;
            self.bitpos = bits.bitpos;

            if back > self.written {
                return Err(InflateError::Corrupt);
            }
            // The reference may reach into the bytes this copy is still
            // writing, so it runs a byte at a time from `back` behind the
            // write head; each read lands before the write that uses it.
            let start = self.written - back;
            for i in 0..length {
                let byte = self.out[start + i];
                self.put_byte(byte)?;
            }
        }
    }

    /// A dynamic block's own tables: the code-length code's lengths, then
    /// the literal and distance lengths it spells out with the three repeat
    /// codes, then the two tables built from them.
    fn dynamic_tables(&mut self) -> Result<(Huffman, Huffman), InflateError> {
        let hlit = self.bits(5)? as usize + 257;
        let hdist = self.bits(5)? as usize + 1;
        let hclen = self.bits(4)? as usize + 4;
        if hlit > 286 || hdist > 30 {
            return Err(InflateError::Corrupt);
        }

        let mut code_lengths = [0u8; 19];
        let mut bits = BitReader {
            input: self.input,
            bitpos: self.bitpos,
        };
        for &slot in CODE_LENGTH_ORDER.iter().take(hclen) {
            code_lengths[slot] = bits.bits(3)? as u8;
        }
        self.bitpos = bits.bitpos;
        let code_length_table = Huffman::build(&code_lengths)?;

        // The literal table's lengths, then the distance table's, read with
        // the three repeat codes: 16 repeats the previous length 3..=6
        // times, 17 a zero length 3..=10 times, 18 a zero length 11..=138
        // times.
        let mut lengths = [0u8; 286 + 30];
        let mut at = 0usize;
        let total = hlit + hdist;
        let mut previous = 0u8;
        while at < total {
            let symbol = code_length_table.decode(&mut bits)?;
            match symbol {
                0..=15 => {
                    lengths[at] = symbol as u8;
                    previous = symbol as u8;
                    at += 1;
                }
                16 => {
                    if at == 0 {
                        return Err(InflateError::Corrupt);
                    }
                    let repeat = 3 + bits.bits(2)? as usize;
                    for _ in 0..repeat {
                        if at >= total {
                            return Err(InflateError::Corrupt);
                        }
                        lengths[at] = previous;
                        at += 1;
                    }
                }
                17 | 18 => {
                    let repeat = if symbol == 17 {
                        3 + bits.bits(3)? as usize
                    } else {
                        11 + bits.bits(7)? as usize
                    };
                    for _ in 0..repeat {
                        if at >= total {
                            return Err(InflateError::Corrupt);
                        }
                        lengths[at] = 0;
                        at += 1;
                    }
                }
                _ => return Err(InflateError::Corrupt),
            }
        }
        self.bitpos = bits.bitpos;
        if lengths[256] == 0 {
            // A literal table with no end-of-block code cannot end.
            return Err(InflateError::Corrupt);
        }
        let literal = Huffman::build(&lengths[..hlit])?;
        let distance = Huffman::build(&lengths[hlit..total])?;
        Ok((literal, distance))
    }
}
