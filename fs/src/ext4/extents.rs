//! fs/src/ext4/extents.rs
//!
//! The extent tree: mapping a block through it, adding one, giving all back.
//!
//! A change reads the whole tree into a list of runs, changes the list, and
//! lays the tree out again over the blocks it already had.  That is one rule
//! for every shape -- a file that still fits its inode, one that outgrows it,
//! one whose new block lands in the middle -- where an insert in place needs a
//! split per level and a case per side.  A node whose bytes come out the same
//! is not written, so an append to a long tree writes the last leaf alone.

use alloc::vec;
use alloc::vec::Vec;

use abi::Error;
use abi::Result;

use super::checksum;
use super::constants::*;
use super::fs::Ext4Fs;
use super::types::*;

/// The entries an inode's sixty bytes hold after the header.
const ROOT_ENTRIES: usize = 4;

/// The longest run an initialised extent names; a larger count in the field
/// marks the blocks as allocated and never written.
const MAX_RUN: u32 = 32768;

/// The deepest tree the format allows.
const MAX_DEPTH: u16 = 5;

/// Contiguous blocks, as one leaf entry names them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Run {
    logical: u32,
    length: u32,
    physical: u64,
    /// Allocated but never written: it reads as zeroes.
    unwritten: bool,
}

impl Run {
    fn parse(raw: &[u8; 12]) -> Self {
        let entry = parse_extent(raw);
        let count = entry.ee_len as u32;
        let unwritten = count > MAX_RUN;
        Self {
            logical: entry.ee_block,
            length: if unwritten { count - MAX_RUN } else { count },
            physical: entry.start_block(),
            unwritten,
        }
    }

    fn write(&self, raw: &mut [u8]) {
        let count = self.length + if self.unwritten { MAX_RUN } else { 0 };
        write_extent(
            raw,
            &Ext4Extent {
                ee_block: self.logical,
                ee_len: count as u16,
                ee_start_hi: (self.physical >> 32) as u16,
                ee_start_lo: self.physical as u32,
            },
        );
    }

    /// Where `logical` is in this run, when it is.
    fn find(&self, logical: u32) -> Option<u64> {
        let within = logical.checked_sub(self.logical)?;
        (within < self.length).then(|| self.physical + within as u64)
    }

    /// Whether `next` carries on where this run stops, in one entry.
    fn joins(&self, next: &Run) -> bool {
        !self.unwritten
            && !next.unwritten
            && self.logical + self.length == next.logical
            && self.physical + self.length as u64 == next.physical
            && self.length + next.length <= MAX_RUN
    }
}

/// A node's header, with its entry count checked against the node's bytes.
fn node_header(node: &[u8]) -> Result<Ext4ExtentHeader> {
    let header = parse_extent_header(node);
    if header.eh_magic != EXT4_EXT_MAGIC
        || header.eh_entries as usize > (node.len() - 12) / 12
        || header.eh_depth > MAX_DEPTH
    {
        return Err(Error::DeviceError);
    }
    Ok(header)
}

/// The twelve bytes of each entry a node holds.
fn node_entries<'a>(
    node: &'a [u8],
    header: &Ext4ExtentHeader,
) -> impl Iterator<Item = &'a [u8; 12]> {
    let (entries, _) = node[12..].as_chunks::<12>();
    entries.iter().take(header.eh_entries as usize)
}

/// Put one written block into the sorted runs, joined to what it touches.
fn insert_run(runs: &mut Vec<Run>, logical: u32, physical: u64) {
    let mut at = runs.partition_point(|run| run.logical < logical);
    runs.insert(
        at,
        Run {
            logical,
            length: 1,
            physical,
            unwritten: false,
        },
    );
    if at > 0 && runs[at - 1].joins(&runs[at]) {
        runs[at - 1].length += 1;
        runs.remove(at);
        at -= 1;
    }
    if at + 1 < runs.len() && runs[at].joins(&runs[at + 1]) {
        runs[at].length += runs[at + 1].length;
        runs.remove(at + 1);
    }
}

/// Take `logical`'s block out of the unwritten run that holds it, leaving the
/// run's two sides as they were.
fn take_unwritten(runs: &mut Vec<Run>, logical: u32) -> Option<u64> {
    let at = runs
        .iter()
        .position(|run| run.unwritten && run.find(logical).is_some())?;
    let run = runs.remove(at);
    let before = logical - run.logical;
    let after = run.length - before - 1;
    if after > 0 {
        runs.insert(
            at,
            Run {
                logical: logical + 1,
                length: after,
                physical: run.physical + before as u64 + 1,
                unwritten: true,
            },
        );
    }
    if before > 0 {
        runs.insert(
            at,
            Run {
                length: before,
                ..run
            },
        );
    }
    Some(run.physical + before as u64)
}

impl Ext4Fs {
    /// Map a logical block through the tree, one node a level.
    ///
    /// `None` is a hole, and a block allocated but never written answers the
    /// same: its bytes are the last owner's, and the file's are zeroes.
    pub(super) fn map_inode_block_extents(
        &self,
        inode: &Ext4Inode,
        block_idx: usize,
    ) -> Result<Option<u64>> {
        let logical = u32::try_from(block_idx).map_err(|_| Error::InvalidArgument)?;
        let mut node = inode_block_bytes(inode).to_vec();
        let mut depth = node_header(&node)?.eh_depth;
        loop {
            let header = node_header(&node)?;
            if header.eh_depth != depth {
                return Err(Error::DeviceError);
            }
            if depth == 0 {
                return Ok(node_entries(&node, &header)
                    .map(Run::parse)
                    .filter(|run| !run.unwritten)
                    .find_map(|run| run.find(logical)));
            }
            // The entries ascend, so the child is the last that starts at or
            // before the block; a block before the first is in a hole.
            let Some(child) = node_entries(&node, &header)
                .map(|entry| parse_extent_idx(entry))
                .take_while(|index| index.ei_block <= logical)
                .last()
            else {
                return Ok(None);
            };
            node.resize(self.block_size(), 0);
            self.read_block(child.leaf_block(), &mut node)?;
            depth -= 1;
        }
    }

    /// Every run of the tree, in file order, and every block its nodes take.
    fn read_extent_tree(&self, inode: &Ext4Inode) -> Result<(Vec<Run>, Vec<u64>)> {
        let mut level = vec![inode_block_bytes(inode).to_vec()];
        let mut nodes = Vec::new();
        let mut depth = node_header(&level[0])?.eh_depth;
        while depth > 0 {
            let mut below = Vec::new();
            for node in &level {
                for entry in node_entries(node, &node_header(node)?) {
                    let child = parse_extent_idx(entry).leaf_block();
                    let mut buffer = vec![0_u8; self.block_size()];
                    self.read_block(child, &mut buffer)?;
                    if node_header(&buffer)?.eh_depth != depth - 1 {
                        return Err(Error::DeviceError);
                    }
                    nodes.push(child);
                    below.push(buffer);
                }
            }
            level = below;
            depth -= 1;
        }
        let mut runs = Vec::new();
        for node in &level {
            runs.extend(node_entries(node, &node_header(node)?).map(Run::parse));
        }
        Ok((runs, nodes))
    }

    /// Lay `runs` out as the inode's tree, over the node blocks it has.
    ///
    /// The nodes it lacks are allocated before anything is written, so a full
    /// volume leaves the tree as it was.
    fn write_extent_tree(
        &self,
        ino: u32,
        inode: &mut Ext4Inode,
        runs: &[Run],
        mut nodes: Vec<u64>,
    ) -> Result<()> {
        let block_size = self.block_size();
        let per_node = (block_size - 12) / 12;
        let mut entries: Vec<[u8; 12]> = runs
            .iter()
            .map(|run| {
                let mut raw = [0_u8; 12];
                run.write(&mut raw);
                raw
            })
            .collect();

        let mut needed = 0;
        let mut width = entries.len();
        while width > ROOT_ENTRIES {
            width = width.div_ceil(per_node);
            needed += width;
        }
        let held = nodes.len();
        while nodes.len() < needed {
            match self.allocate_for(inode) {
                Ok(block) => nodes.push(block),
                Err(error) => {
                    for block in nodes.drain(held..) {
                        self.free_for(inode, block)?;
                    }
                    return Err(error);
                }
            }
        }
        let spare = nodes.split_off(needed);

        let mut blocks = nodes.into_iter();
        let mut depth = 0;
        while entries.len() > ROOT_ENTRIES {
            let mut above = Vec::with_capacity(entries.len().div_ceil(per_node));
            for chunk in entries.chunks(per_node) {
                let block = blocks.next().ok_or(Error::InternalError)?;
                let mut node = vec![0_u8; block_size];
                fill_node(&mut node, chunk, per_node, depth);
                if let Some(seed) = self.sb.checksum_seed {
                    let seed = checksum::inode_seed(seed, ino, inode.generation);
                    checksum::seal_extent_node(seed, &mut node);
                }
                let mut current = vec![0_u8; block_size];
                self.read_block(block, &mut current)?;
                if current != node {
                    self.write_block(block, &node)?;
                }
                // An index entry: the first block its child covers, and where
                // the child is.
                let mut index = [0_u8; 12];
                index[..4].copy_from_slice(&chunk[0][..4]);
                index[4..8].copy_from_slice(&(block as u32).to_le_bytes());
                index[8..10].copy_from_slice(&((block >> 32) as u16).to_le_bytes());
                above.push(index);
            }
            entries = above;
            depth += 1;
        }
        let mut root = [0_u8; 60];
        fill_node(&mut root, &entries, ROOT_ENTRIES, depth);
        write_inode_block_bytes(inode, &root);

        for block in spare {
            self.free_for(inode, block)?;
        }
        Ok(())
    }

    /// Give `logical`, which no written run maps, a block of its own.
    pub(super) fn allocate_extent_block(
        &self,
        ino: u32,
        inode: &mut Ext4Inode,
        logical: usize,
    ) -> Result<u64> {
        let logical = u32::try_from(logical).map_err(|_| Error::InvalidArgument)?;
        let (mut runs, nodes) = self.read_extent_tree(inode)?;
        if let Some(block) = take_unwritten(&mut runs, logical) {
            insert_run(&mut runs, logical, block);
            self.write_extent_tree(ino, inode, &runs, nodes)?;
            return Ok(block);
        }
        let block = self.allocate_for(inode)?;
        insert_run(&mut runs, logical, block);
        if let Err(error) = self.write_extent_tree(ino, inode, &runs, nodes) {
            self.free_for(inode, block)?;
            return Err(error);
        }
        Ok(block)
    }

    /// Free every block the tree names, and every block it is made of.
    pub(super) fn free_extent_blocks(&self, inode: &Ext4Inode) -> Result<()> {
        let (runs, nodes) = self.read_extent_tree(inode)?;
        for run in runs {
            for block in run.physical..run.physical + run.length as u64 {
                self.free_block(block)?;
            }
        }
        for block in nodes {
            self.free_block(block)?;
        }
        Ok(())
    }
}

/// Write a node's header and entries over a zeroed buffer.
fn fill_node(node: &mut [u8], entries: &[[u8; 12]], capacity: usize, depth: u16) {
    write_extent_header(
        node,
        &Ext4ExtentHeader {
            eh_magic: EXT4_EXT_MAGIC,
            eh_entries: entries.len() as u16,
            eh_max: capacity as u16,
            eh_depth: depth,
            eh_generation: 0,
        },
    );
    let (slots, _) = node[12..].as_chunks_mut::<12>();
    slots[..entries.len()].copy_from_slice(entries);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(logical: u32, length: u32, physical: u64, unwritten: bool) -> Run {
        Run {
            logical,
            length,
            physical,
            unwritten,
        }
    }

    /// A block that fills the gap between two runs leaves one; a block that
    /// touches neither stands alone.
    #[test]
    fn a_block_joins_the_runs_it_touches() {
        let mut runs = vec![run(0, 2, 100, false), run(3, 1, 103, false)];
        insert_run(&mut runs, 2, 102);
        assert_eq!(runs, [run(0, 4, 100, false)]);
        insert_run(&mut runs, 4, 200);
        assert_eq!(runs, [run(0, 4, 100, false), run(4, 1, 200, false)]);
        let mut full = vec![run(0, MAX_RUN, 100, false)];
        insert_run(&mut full, MAX_RUN, 100 + MAX_RUN as u64);
        assert_eq!(full.len(), 2, "a count past the limit means unwritten");
    }

    /// Writing the middle of a preallocated run takes that block alone.
    #[test]
    fn an_unwritten_run_splits_around_the_block_written() {
        let mut runs = vec![run(5, 4, 50, true)];
        assert_eq!(take_unwritten(&mut runs, 9), None);
        assert_eq!(take_unwritten(&mut runs, 6), Some(51));
        assert_eq!(runs, [run(5, 1, 50, true), run(7, 2, 52, true)]);
        let mut raw = [0_u8; 12];
        runs[1].write(&mut raw);
        assert_eq!(Run::parse(&raw), runs[1], "the mark survives the disk");
    }
}
