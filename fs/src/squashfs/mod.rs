//! fs/src/squashfs/mod.rs
//!
//! SquashFS: a compressed filesystem, read in full and written in the one
//! shape whose length does not move.  The superblock's flags name the
//! compressor, LZ4 and ZSTD are the two this driver decodes, and each codec
//! lives in this module, because the roadmap promises no shared compression
//! abstraction until a third user appears.
//!
//! The write path is intentionally minimal: a
//! write into the single uncompressed block a file already has, which changes
//! no length and so moves nothing after the block.  A compressed block, a file
//! of more than one block, a growth and every metadata mutation are refused,
//! each with the reason in its own doc comment.

pub(crate) mod fs;
#[cfg(test)]
mod tests;
pub(crate) mod types;
mod volume;
pub(crate) mod zstd;

pub use volume::SquashfsVolume;
