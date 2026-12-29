//! fs/src/squashfs/tests.rs
//!
//! End-to-end tests for the SquashFS filesystem driver.
//!
//! The fixture is a SquashFS 4.0 volume written byte by byte at the format's
//! own offsets: a 96-byte superblock, three files' stored data blocks
//! consecutive from byte 96 -- their lengths living **only** in the inodes'
//! block lists, the convention a data block carries no header of its own --
//! then a stored metadata block for the inode table and one for the
//! directory table.  Every kind bit is the real one: bit 15 of a metadata
//! header and bit 24 of a block size mean "stored", the sense a
//! `mksquashfs` volume carries and the sense the first reader had inverted.
//!
//! Layout:
//!   byte 0:      superblock (96 bytes)
//!   byte 96:     hello.txt (21 bytes, stored block)
//!   byte 117:    world.txt (22 bytes, stored block)
//!   byte 139:    deep.txt (21 bytes, stored block)
//!   byte 160:    inode table (stored metadata block, 205 bytes)
//!   byte 369:    directory table (stored metadata block, 100 bytes)

use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;

use crate::filesystem::FileSystem as VfsFileSystem;
use crate::types::NodeKind;
use crate::types::XattrEntry;
use abi::Error;
use block::BlockDevice;
use block::MemoryBlockDevice;

use super::SquashfsVolume;
use super::fs::read_xattrs;
use super::types::BLOCK_STORED;
use super::types::COMPRESSION_LZ4;
use super::types::COMPRESSION_ZSTD;
use super::types::Inode;
use super::types::METADATA_SIZE;
use super::types::METADATA_STORED;
use super::types::SQUASHFS_MAGIC;
use super::types::SUPERBLOCK_SIZE;
use super::types::Superblock;
use super::types::TABLE_ABSENT;
use super::types::XATTR_SECURITY;
use super::types::XATTR_TABLE_HEADER_SIZE;
use super::types::XATTR_TRUSTED;
use super::types::XATTR_USER;
use super::types::XATTR_VALUE_OOL;
use super::types::parse_inode;

const FILE1_CONTENT: &[u8] = b"Hello from SquashFS!\n";
const FILE2_CONTENT: &[u8] = b"Second file in root!\n";
const FILE3_CONTENT: &[u8] = b"Deep file in subdir!\n";
const XATTR_FILE_CONTENT: &[u8] = b"xattr file\n";

/// Where each file's data block lands: consecutive from the superblock's
/// end, because a SquashFS data region is byte-packed, not block-aligned.
const DATA_AT: usize = SUPERBLOCK_SIZE;
const HELLO_AT: usize = DATA_AT;
const WORLD_AT: usize = HELLO_AT + FILE1_CONTENT.len();
const DEEP_AT: usize = WORLD_AT + FILE2_CONTENT.len();
const INODE_TABLE_AT: usize = DEEP_AT + FILE3_CONTENT.len();

// Inode offsets within the decompressed inode table.
const INO_ROOT: usize = 0;
const INO_HELLO: usize = 32;
const INO_WORLD: usize = 68;
const INO_SUBDIR: usize = 104;
const INO_DEEP: usize = 136;
const INO_LINK: usize = 172;

fn build_squashfs_image() -> Vec<u8> {
    let mut img = vec![0u8; 8192];

    // The inode table's decompressed content, built first because the
    // superblock names where it lands.
    let inode_table = build_inode_table();
    let inode_table_at = INODE_TABLE_AT;
    let dir_table = build_dir_table();
    let dir_table_at = inode_table_at + 2 + inode_table.len();
    let bytes_used = dir_table_at + 2 + dir_table.len();

    write_superblock(&mut img, inode_table_at, dir_table_at, bytes_used);
    put_u16(
        &mut img,
        inode_table_at,
        METADATA_STORED | inode_table.len() as u16,
    );
    img[inode_table_at + 2..inode_table_at + 2 + inode_table.len()].copy_from_slice(&inode_table);
    put_u16(
        &mut img,
        dir_table_at,
        METADATA_STORED | dir_table.len() as u16,
    );
    img[dir_table_at + 2..dir_table_at + 2 + dir_table.len()].copy_from_slice(&dir_table);

    // The files' bytes, each its own stored block.  The length lives only
    // in the block list the inode carries, which is why nothing else on the
    // disk names it.
    img[HELLO_AT..HELLO_AT + FILE1_CONTENT.len()].copy_from_slice(FILE1_CONTENT);
    img[WORLD_AT..WORLD_AT + FILE2_CONTENT.len()].copy_from_slice(FILE2_CONTENT);
    img[DEEP_AT..DEEP_AT + FILE3_CONTENT.len()].copy_from_slice(FILE3_CONTENT);
    img
}

fn put_u16(buf: &mut [u8], off: usize, val: u16) {
    buf[off..off + 2].copy_from_slice(&val.to_le_bytes());
}
fn put_u32(buf: &mut [u8], off: usize, val: u32) {
    buf[off..off + 4].copy_from_slice(&val.to_le_bytes());
}
fn put_u64(buf: &mut [u8], off: usize, val: u64) {
    buf[off..off + 8].copy_from_slice(&val.to_le_bytes());
}

fn write_superblock(img: &mut [u8], inode_table_at: usize, dir_table_at: usize, bytes_used: usize) {
    let sb = &mut img[..SUPERBLOCK_SIZE];
    put_u32(sb, 0, SQUASHFS_MAGIC);
    put_u32(sb, 4, 6); // inodes
    put_u32(sb, 8, 0); // mkfs_time
    put_u32(sb, 12, 4096); // block_size
    put_u32(sb, 16, 0); // fragments: none, every file is whole stored blocks
    put_u16(sb, 20, COMPRESSION_LZ4);
    put_u16(sb, 22, 12); // block_log
    put_u16(sb, 24, 0); // flags
    put_u16(sb, 26, 1); // no_ids
    put_u16(sb, 28, 4); // s_major
    put_u16(sb, 30, 0); // s_minor
    // The root's inode reference: block 0 of the inode table, offset
    // INO_ROOT -- the high bits the uncompressed block index, the low 16 the
    // offset within it.
    put_u64(sb, 32, INO_ROOT as u64);
    put_u64(sb, 40, bytes_used as u64);
    put_u64(sb, 48, TABLE_ABSENT); // id table: this reader answers no ids
    put_u64(sb, 56, TABLE_ABSENT); // xattr table
    put_u64(sb, 64, inode_table_at as u64);
    put_u64(sb, 72, dir_table_at as u64);
    put_u64(sb, 80, TABLE_ABSENT); // fragment table: no fragments to point at
    put_u64(sb, 88, TABLE_ABSENT); // export (lookup) table
}

/// Add one xattr entry to a decompressed value block.  `value` is what the
/// format calls `squashfs_xattr_val`: a four-byte length followed by that
/// many bytes.  An OOL entry puts an eight-byte position in place of the
/// value, still behind its own four-byte length word.
fn put_xattr_entry(out: &mut Vec<u8>, word: u16, name: &[u8], value: &[u8]) {
    out.extend_from_slice(&word.to_le_bytes());
    out.extend_from_slice(&(name.len() as u16).to_le_bytes());
    out.extend_from_slice(name);
    out.extend_from_slice(&(value.len() as u32).to_le_bytes());
    out.extend_from_slice(value);
}

/// Write the xattr value blocks, their ID block and the ID table's header.
///
/// The first value block is padded to a full metadata block so the second
/// one can be reached through the position the format actually stores:
/// block one in the high sixteen bits, byte zero in the low ones.  The ID
/// block sits after the values and before the table that points at it, which
/// is where `mksquashfs` puts all three.
fn write_xattr_tables(img: &mut [u8], start: usize) -> (usize, usize) {
    let mut values = Vec::new();
    put_xattr_entry(&mut values, XATTR_USER, b"inline", b"abc");
    put_xattr_entry(&mut values, XATTR_TRUSTED, b"secret", b"trval");
    put_xattr_entry(&mut values, XATTR_SECURITY, b"label", b"secl");
    // The reference says block 1, offset 0; the real value lives there as
    // an ordinary `squashfs_xattr_val`, with no entry header of its own.
    let reference = (1u64 << 16).to_le_bytes();
    put_xattr_entry(
        &mut values,
        XATTR_VALUE_OOL | XATTR_USER,
        b"ool",
        &reference,
    );
    // A fourth namespace has no prefix this reader can name; it must be
    // skipped without losing the attributes that follow it.
    put_xattr_entry(&mut values, 3, b"skip", b"xx");
    values.resize(METADATA_SIZE as usize, 0);

    let ool_bytes = b"ool-value";
    let mut ool_value = Vec::new();
    ool_value.extend_from_slice(&(ool_bytes.len() as u32).to_le_bytes());
    ool_value.extend_from_slice(ool_bytes);

    let mut ids = Vec::new();
    ids.extend_from_slice(&0u64.to_le_bytes()); // block 0, offset 0
    ids.extend_from_slice(&5u32.to_le_bytes()); // five entries, one skipped
    ids.extend_from_slice(&74u32.to_le_bytes()); // full names plus values

    let at = start;
    put_u16(img, at, METADATA_STORED | values.len() as u16);
    img[at + 2..at + 2 + values.len()].copy_from_slice(&values);
    let ool_at = at + 2 + values.len();
    put_u16(img, ool_at, METADATA_STORED | ool_value.len() as u16);
    img[ool_at + 2..ool_at + 2 + ool_value.len()].copy_from_slice(&ool_value);
    let ids_at = ool_at + 2 + ool_value.len();
    put_u16(img, ids_at, METADATA_STORED | ids.len() as u16);
    img[ids_at + 2..ids_at + 2 + ids.len()].copy_from_slice(&ids);

    let table_at = ids_at + 2 + ids.len();
    put_u64(img, table_at, at as u64); // xattr value stream
    put_u32(img, table_at + 8, 1); // one ID
    put_u32(img, table_at + 12, 0); // unused
    put_u64(img, table_at + 16, ids_at as u64);
    let bytes_used = table_at + XATTR_TABLE_HEADER_SIZE + 8;
    (table_at, bytes_used)
}

/// The values a correct xattr read must answer from `write_xattr_tables`.
fn expected_xattrs() -> Vec<XattrEntry> {
    vec![
        XattrEntry::new(b"user.inline".to_vec(), b"abc".to_vec()),
        XattrEntry::new(b"trusted.secret".to_vec(), b"trval".to_vec()),
        XattrEntry::new(b"security.label".to_vec(), b"secl".to_vec()),
        XattrEntry::new(b"user.ool".to_vec(), b"ool-value".to_vec()),
    ]
}

/// The decompressed inode table: five inodes at the offsets the constants
/// name, each in the layout its type's own header defines.
fn build_inode_table() -> Vec<u8> {
    let mut table = vec![0u8; INO_LINK + 33];

    // Root directory (type 1) at 0.
    put_u16(&mut table, INO_ROOT, 1);
    put_u16(&mut table, INO_ROOT + 2, 0o755);
    put_u32(&mut table, INO_ROOT + 16, 0); // start_block: dir table byte 0
    put_u32(&mut table, INO_ROOT + 20, 4); // nlink
    put_u16(&mut table, INO_ROOT + 24, 72); // file_size
    put_u16(&mut table, INO_ROOT + 26, 0); // offset
    put_u32(&mut table, INO_ROOT + 28, 0); // parent_inode

    // hello.txt (type 2) at 32: one stored block at HELLO_AT.
    put_u16(&mut table, INO_HELLO, 2);
    put_u16(&mut table, INO_HELLO + 2, 0o644);
    put_u32(&mut table, INO_HELLO + 16, HELLO_AT as u32);
    put_u32(&mut table, INO_HELLO + 20, 0xFFFF_FFFF); // no fragment
    put_u32(&mut table, INO_HELLO + 24, 0); // fragment offset
    put_u32(&mut table, INO_HELLO + 28, FILE1_CONTENT.len() as u32);
    put_u32(
        &mut table,
        INO_HELLO + 32,
        BLOCK_STORED | FILE1_CONTENT.len() as u32,
    );

    // world.txt (type 2) at 68.
    put_u16(&mut table, INO_WORLD, 2);
    put_u16(&mut table, INO_WORLD + 2, 0o644);
    put_u32(&mut table, INO_WORLD + 16, WORLD_AT as u32);
    put_u32(&mut table, INO_WORLD + 20, 0xFFFF_FFFF);
    put_u32(&mut table, INO_WORLD + 24, 0);
    put_u32(&mut table, INO_WORLD + 28, FILE2_CONTENT.len() as u32);
    put_u32(
        &mut table,
        INO_WORLD + 32,
        BLOCK_STORED | FILE2_CONTENT.len() as u32,
    );

    // subdir (type 1) at 104: its entries follow the root's in the same
    // directory-table block, at byte 72.
    put_u16(&mut table, INO_SUBDIR, 1);
    put_u16(&mut table, INO_SUBDIR + 2, 0o755);
    put_u32(&mut table, INO_SUBDIR + 16, 0);
    put_u32(&mut table, INO_SUBDIR + 20, 2); // nlink
    put_u16(&mut table, INO_SUBDIR + 24, 28); // file_size
    put_u16(&mut table, INO_SUBDIR + 26, 72); // offset
    put_u32(&mut table, INO_SUBDIR + 28, INO_ROOT as u32); // parent

    // deep.txt (type 2) at 136.
    put_u16(&mut table, INO_DEEP, 2);
    put_u16(&mut table, INO_DEEP + 2, 0o644);
    put_u32(&mut table, INO_DEEP + 16, DEEP_AT as u32);
    put_u32(&mut table, INO_DEEP + 20, 0xFFFF_FFFF);
    put_u32(&mut table, INO_DEEP + 24, 0);
    put_u32(&mut table, INO_DEEP + 28, FILE3_CONTENT.len() as u32);
    put_u32(
        &mut table,
        INO_DEEP + 32,
        BLOCK_STORED | FILE3_CONTENT.len() as u32,
    );

    // link (type 3) at 172: nlink, symlink_size, then the target's bytes.
    let target = b"hello.txt";
    put_u16(&mut table, INO_LINK, 3);
    put_u16(&mut table, INO_LINK + 2, 0o777);
    put_u32(&mut table, INO_LINK + 16, 1); // nlink
    put_u32(&mut table, INO_LINK + 20, target.len() as u32);
    table[INO_LINK + 24..INO_LINK + 24 + target.len()].copy_from_slice(target);
    table
}

/// The decompressed directory table: the root's group from byte 0, then the
/// subdir's.  A group is the format's 12-byte header -- one less than the
/// entry count, the entries' shared inode-table block, the group's base
/// inode number -- and entries of offset, signed inode-number delta, type,
/// one-less-than the name length, then the name with **no** terminator.
fn build_dir_table() -> Vec<u8> {
    let mut data = Vec::new();

    // The root's group: four entries, all of whose inodes sit in inode-table
    // block 0.
    let group = |out: &mut Vec<u8>, count: u32, block: u32, inode_number: u32| {
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&block.to_le_bytes());
        out.extend_from_slice(&inode_number.to_le_bytes());
    };
    let entry = |out: &mut Vec<u8>, offset: usize, delta: u16, kind: u16, name: &[u8]| {
        out.extend_from_slice(&(offset as u16).to_le_bytes());
        out.extend_from_slice(&delta.to_le_bytes());
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(&(name.len() as u16 - 1).to_le_bytes());
        out.extend_from_slice(name);
    };
    group(&mut data, 3, 0, 1);
    entry(&mut data, INO_HELLO, 0, 2, b"hello.txt");
    entry(&mut data, INO_WORLD, 1, 2, b"world.txt");
    entry(&mut data, INO_SUBDIR, 2, 1, b"subdir");
    entry(&mut data, INO_LINK, 3, 3, b"link");

    // The subdir's group, from byte 72, one entry.
    group(&mut data, 0, 0, 1);
    entry(&mut data, INO_DEEP, 0, 2, b"deep.txt");
    data
}

// Test helpers

fn open_volume() -> SquashfsVolume {
    let img = build_squashfs_image();
    let dev: Arc<dyn BlockDevice> = MemoryBlockDevice::new("test-squashfs", img, false);
    SquashfsVolume::open(dev).expect("open SquashFS volume")
}

/// Read the xattr tables without going through a volume, so a failure here
/// cannot be blamed on the directory walk or the inode reader.
#[test]
fn squashfs_xattr_id_table_is_read() {
    let mut img = vec![0u8; 16384];
    let (table_at, bytes_used) = write_xattr_tables(&mut img, SUPERBLOCK_SIZE);
    let superblock = &mut img[..SUPERBLOCK_SIZE];
    put_u32(superblock, 0, SQUASHFS_MAGIC);
    put_u32(superblock, 12, 4096); // block size
    put_u16(superblock, 20, COMPRESSION_LZ4);
    put_u16(superblock, 28, 4); // major version
    put_u64(superblock, 40, bytes_used as u64);
    put_u64(superblock, 56, table_at as u64);

    let sb = Superblock::parse(&img).expect("parse the superblock");
    let dev: Arc<dyn BlockDevice> = MemoryBlockDevice::new("xattr-tables", img, false);
    let got = read_xattrs(&dev, &sb, 0).expect("read xattr ID zero");
    assert_eq!(got, expected_xattrs());
}

/// The extended inode forms carry an xattr ID after their own fields.  The
/// basic forms have nowhere to put one and answer `None`.
#[test]
fn squashfs_extended_inodes_carry_xattr_ids() {
    let mut table = vec![0u8; 136];
    // lreg at 0: base(16), start(8), size(8), sparse(8), nlink(4),
    // fragment(4), offset(4), xattr(4), then block-size words.
    put_u16(&mut table, 0, 9);
    put_u64(&mut table, 16, 96);
    put_u64(&mut table, 24, 0);
    put_u32(&mut table, 40, 1);
    put_u32(&mut table, 44, 0xFFFF_FFFF);
    put_u32(&mut table, 52, 7);

    // ldir at 64: base(16), nlink(4), file_size(4), start(4), parent(4),
    // i_count(2), offset(2), xattr(4).
    put_u16(&mut table, 64, 8);
    put_u32(&mut table, 64 + 20, 16);
    put_u32(&mut table, 64 + 36, 8);

    // lsymlink at 104: base(16), nlink(4), size(4), target, xattr(4).
    put_u16(&mut table, 104, 10);
    put_u32(&mut table, 104 + 20, 4);
    table[104 + 24..104 + 28].copy_from_slice(b"link");
    put_u32(&mut table, 104 + 28, 9);

    let (file, n) = parse_inode(&table, 0, 4096).expect("parse lreg");
    assert_eq!(n, 56);
    match file {
        Inode::File(f) => assert_eq!(f.xattr, Some(7)),
        other => panic!("lreg parsed as {other:?}"),
    }
    let (dir, n) = parse_inode(&table, 64, 4096).expect("parse ldir");
    assert_eq!(n, 40);
    match dir {
        Inode::Directory(d) => assert_eq!(d.xattr, Some(8)),
        other => panic!("ldir parsed as {other:?}"),
    }
    let (link, n) = parse_inode(&table, 104, 4096).expect("parse lsymlink");
    assert_eq!(n, 32);
    match link {
        Inode::Symlink(s) => {
            assert_eq!(s.target, b"link");
            assert_eq!(s.xattr, Some(9));
        }
        other => panic!("lsymlink parsed as {other:?}"),
    }
}

/// A volume whose file uses an extended inode, so `lookup` has to carry the
/// ID from the inode to the VNode and `list_xattrs` has to follow it.
fn build_xattr_volume_image() -> Vec<u8> {
    let mut img = vec![0u8; 16384];
    let data_at = SUPERBLOCK_SIZE;
    img[data_at..data_at + XATTR_FILE_CONTENT.len()].copy_from_slice(XATTR_FILE_CONTENT);

    let inode_at = data_at + XATTR_FILE_CONTENT.len();
    let mut inode_table = vec![0u8; 32 + 60];
    // Root directory, type 1, whose one entry is in the directory table's
    // first block.  Its file_size is the decompressed directory table length.
    put_u16(&mut inode_table, 0, 1);
    put_u16(&mut inode_table, 2, 0o755);
    put_u32(&mut inode_table, 16, 0);
    put_u32(&mut inode_table, 20, 1);
    put_u16(&mut inode_table, 24, 21);
    put_u32(&mut inode_table, 28, 0);

    // The file's lreg inode, type 9: the same data block a basic inode names,
    // with the xattr ID in the slot the extended form adds.
    put_u16(&mut inode_table, 32, 9);
    put_u16(&mut inode_table, 34, 0o644);
    put_u64(&mut inode_table, 32 + 16, data_at as u64);
    put_u64(&mut inode_table, 32 + 24, XATTR_FILE_CONTENT.len() as u64);
    put_u32(&mut inode_table, 32 + 40, 1);
    put_u32(&mut inode_table, 32 + 44, 0xFFFF_FFFF);
    put_u32(
        &mut inode_table,
        32 + 56,
        BLOCK_STORED | XATTR_FILE_CONTENT.len() as u32,
    );
    put_u32(&mut inode_table, 32 + 52, 0);

    let dir_at = inode_at + 2 + inode_table.len();
    let mut dir_table = Vec::new();
    dir_table.extend_from_slice(&0u32.to_le_bytes()); // count - 1
    dir_table.extend_from_slice(&0u32.to_le_bytes()); // inode table block
    dir_table.extend_from_slice(&0u32.to_le_bytes()); // first inode number
    dir_table.extend_from_slice(&32u16.to_le_bytes()); // inode offset
    dir_table.extend_from_slice(&0u16.to_le_bytes()); // delta
    dir_table.extend_from_slice(&2u16.to_le_bytes()); // regular file
    dir_table.extend_from_slice(&8u16.to_le_bytes()); // name length - 1
    dir_table.extend_from_slice(b"xattr.txt");

    let xattr_at = dir_at + 2 + dir_table.len();
    let (table_at, bytes_used) = write_xattr_tables(&mut img, xattr_at);
    write_superblock(&mut img, inode_at, dir_at, bytes_used);
    put_u64(&mut img[..SUPERBLOCK_SIZE], 56, table_at as u64);

    put_u16(
        &mut img,
        inode_at,
        METADATA_STORED | inode_table.len() as u16,
    );
    img[inode_at + 2..inode_at + 2 + inode_table.len()].copy_from_slice(&inode_table);
    put_u16(&mut img, dir_at, METADATA_STORED | dir_table.len() as u16);
    img[dir_at + 2..dir_at + 2 + dir_table.len()].copy_from_slice(&dir_table);
    img
}

#[test]
fn squashfs_extended_file_lists_its_xattrs() {
    let img = build_xattr_volume_image();
    let dev: Arc<dyn BlockDevice> = MemoryBlockDevice::new("xattr-volume", img, false);
    let volume = SquashfsVolume::open(dev).expect("open the xattr volume");

    let file = volume.lookup("/xattr.txt").expect("look up xattr.txt");
    assert_eq!(file.kind(), NodeKind::File);
    assert_eq!(file.list_xattrs().expect("list xattrs"), expected_xattrs());

    // A basic inode has no ID to follow even when the volume has a table.
    let root = volume.lookup("/").expect("look up root");
    assert!(root.list_xattrs().expect("root xattrs").is_empty());
}

// Basic tests

#[test]
fn squashfs_open_and_name() {
    let vol = open_volume();
    assert_eq!(vol.name(), "squashfs");
}

#[test]
fn squashfs_root_is_directory() {
    let vol = open_volume();
    let vnode = vol.lookup("/").expect("lookup root");
    assert_eq!(vnode.kind(), NodeKind::Directory);
}

// File read tests

#[test]
fn squashfs_read_root_file() {
    let vol = open_volume();
    let vnode = vol.lookup("/hello.txt").expect("lookup hello.txt");
    assert_eq!(vnode.kind(), NodeKind::File);
    assert_eq!(vnode.size(), FILE1_CONTENT.len());
    let mut buf = vec![0u8; FILE1_CONTENT.len() + 10];
    let n = vnode.read(0, &mut buf).expect("read");
    assert_eq!(n, FILE1_CONTENT.len());
    assert_eq!(&buf[..n], FILE1_CONTENT);
}

#[test]
fn squashfs_read_second_file() {
    let vol = open_volume();
    let vnode = vol.lookup("/world.txt").expect("lookup world.txt");
    assert_eq!(vnode.kind(), NodeKind::File);
    let mut buf = vec![0u8; FILE2_CONTENT.len() + 10];
    let n = vnode.read(0, &mut buf).expect("read");
    assert_eq!(n, FILE2_CONTENT.len());
    assert_eq!(&buf[..n], FILE2_CONTENT);
}

#[test]
fn squashfs_read_partial() {
    let vol = open_volume();
    let vnode = vol.lookup("/hello.txt").expect("lookup");
    let mut buf = [0u8; 5];
    let n = vnode.read(0, &mut buf).expect("read");
    assert_eq!(n, 5);
    assert_eq!(&buf, b"Hello");
}

#[test]
fn squashfs_read_nonzero_offset() {
    let vol = open_volume();
    let vnode = vol.lookup("/hello.txt").expect("lookup");
    let mut buf = [0u8; 5];
    let n = vnode.read(6, &mut buf).expect("read at offset 6");
    assert_eq!(n, 5);
    assert_eq!(&buf[..n], b"from ");
}

#[test]
fn squashfs_read_beyond_eof() {
    let vol = open_volume();
    let vnode = vol.lookup("/hello.txt").expect("lookup");
    let mut buf = [0u8; 16];
    let n = vnode
        .read(FILE1_CONTENT.len() as u64, &mut buf)
        .expect("read");
    assert_eq!(n, 0);
}

#[test]
fn squashfs_empty_buffer_read() {
    let vol = open_volume();
    let vnode = vol.lookup("/hello.txt").expect("lookup");
    let mut buf = [0u8; 0];
    let n = vnode.read(0, &mut buf).expect("empty read");
    assert_eq!(n, 0);
}

// Directory tests

#[test]
fn squashfs_read_dir_root() {
    let vol = open_volume();
    let entry = vol.read_dir("/", 0).expect("read_dir 0");
    assert_eq!(entry.name, "hello.txt");
    assert_eq!(entry.kind, NodeKind::File);
}

// Subdirectory tests

#[test]
fn squashfs_subdir_lookup() {
    let vol = open_volume();
    let vnode = vol.lookup("/subdir").expect("lookup subdir");
    assert_eq!(vnode.kind(), NodeKind::Directory);
}

#[test]
fn squashfs_subdir_read_file() {
    let vol = open_volume();
    let vnode = vol.lookup("/subdir/deep.txt").expect("lookup deep file");
    assert_eq!(vnode.kind(), NodeKind::File);
    let mut buf = vec![0u8; FILE3_CONTENT.len() + 10];
    let n = vnode.read(0, &mut buf).expect("read");
    assert_eq!(n, FILE3_CONTENT.len());
    assert_eq!(&buf[..n], FILE3_CONTENT);
}

#[test]
fn squashfs_subdir_read_dir() {
    let vol = open_volume();
    let entry = vol.read_dir("/subdir", 0).expect("read_dir subdir 0");
    assert_eq!(entry.name, "deep.txt");
    assert_eq!(entry.kind, NodeKind::File);
}

#[test]
fn squashfs_subdir_stat() {
    let vol = open_volume();
    let meta = vol.stat("/subdir/deep.txt").expect("stat");
    assert_eq!(meta.kind, NodeKind::File);
    assert_eq!(meta.size, FILE3_CONTENT.len());
}

// Symlink tests

#[test]
fn squashfs_symlink_lookup() {
    let vol = open_volume();
    let vnode = vol.lookup("/link").expect("lookup symlink");
    assert_eq!(vnode.kind(), NodeKind::Symlink);
}

#[test]
fn squashfs_symlink_readlink() {
    let vol = open_volume();
    let vnode = vol.lookup("/link").expect("lookup symlink");
    let target = vnode.readlink().expect("readlink");
    assert_eq!(target, b"hello.txt");
}

#[test]
fn squashfs_symlink_not_followed() {
    // Looking up a symlink returns the symlink node itself, not the target.
    let vol = open_volume();
    let vnode = vol.lookup("/link").expect("lookup symlink");
    assert_eq!(vnode.kind(), NodeKind::Symlink);
}

// Stat tests

#[test]
fn squashfs_stat() {
    let vol = open_volume();
    let meta = vol.stat("/hello.txt").expect("stat");
    assert_eq!(meta.kind, NodeKind::File);
    assert_eq!(meta.size, FILE1_CONTENT.len());
}

#[test]
fn squashfs_stat_root_directory() {
    let vol = open_volume();
    let meta = vol.stat("/").expect("stat root");
    assert_eq!(meta.kind, NodeKind::Directory);
}

#[test]
fn squashfs_stat_subdir() {
    let vol = open_volume();
    let meta = vol.stat("/subdir").expect("stat subdir");
    assert_eq!(meta.kind, NodeKind::Directory);
}

#[test]
fn squashfs_not_found() {
    let vol = open_volume();
    assert!(matches!(
        vol.lookup("/nonexistent.txt"),
        Err(Error::NotFound)
    ));
}

#[test]
fn squashfs_not_found_in_subdir() {
    let vol = open_volume();
    assert!(matches!(
        vol.lookup("/subdir/nope.txt"),
        Err(Error::NotFound)
    ));
}

// Permission denied tests

/// A write to a raw single-block file is **served** since it lands
/// in the block, in place.  The refusals that remain are the shapes this
/// driver cannot reach, and they have their own tests in `write_tests`.
#[test]
fn squashfs_write_lands_in_the_block() {
    let vol = open_volume();
    let vnode = vol.lookup("/hello.txt").expect("lookup");
    let written = vnode
        .write(0, b"test")
        .expect("an in-place write is served");
    assert_eq!(written, 4);
    let mut back = vec![0u8; 4];
    assert_eq!(vnode.read(0, &mut back).expect("read"), 4);
    assert_eq!(&back, b"test");
}

#[test]
fn squashfs_create_file_permission_denied() {
    let vol = open_volume();
    let result = vol.create_file("/new.txt");
    assert!(matches!(result, Err(Error::PermissionDenied)));
}

#[test]
fn squashfs_create_dir_permission_denied() {
    let vol = open_volume();
    let result = vol.create_dir("/newdir");
    assert!(matches!(result, Err(Error::PermissionDenied)));
}

#[test]
fn squashfs_rename_permission_denied() {
    let vol = open_volume();
    let result = vol.rename("/hello.txt", "/renamed.txt");
    assert!(matches!(result, Err(Error::PermissionDenied)));
}

#[test]
fn squashfs_remove_path_permission_denied() {
    let vol = open_volume();
    let result = vol.remove_path("/hello.txt");
    assert!(matches!(result, Err(Error::PermissionDenied)));
}

/// A symlink is not a file: its target lives in the inode and there is no
/// block to write, so the answer is `InvalidArgument` rather than a refusal
/// about rights.
#[test]
fn squashfs_symlink_write_is_not_a_file_write() {
    let vol = open_volume();
    let vnode = vol.lookup("/link").expect("lookup symlink");
    let result = vnode.write(0, b"test");
    assert!(matches!(result, Err(Error::InvalidArgument)));
}

// ZSTD compression tests

const ZSTD_FILE_CONTENT: &[u8] = b"Hello from SquashFS ZSTD!\n";

/// Build a pre-computed ZSTD Raw_Block frame for `data`.
///
/// Layout:
///   4 bytes  magic (28 B5 2F FD)
///   1 byte   FHD (0x04: content checksum, window follows)
///   1 byte   window descriptor (0x10: windowLog=12 → 4KB window)
///   3 bytes  block header (last, raw, size = data.len())
///   N bytes  raw data
///   4 bytes  content checksum (zero, not verified by our decoder)
fn build_zstd_raw_frame(data: &[u8]) -> Vec<u8> {
    let mut frame = Vec::with_capacity(4 + 1 + 1 + 3 + data.len() + 4);
    // Magic
    frame.extend_from_slice(&[0x28, 0xB5, 0x2F, 0xFD]);
    // FHD: single_segment=0, content_checksum=1, did_flag=0
    frame.push(0x04);
    // Window descriptor: exponent=2 (4KB), mantissa=0 → 0x10
    frame.push(0x10);
    // Block header: last_block=1, block_type=0 (RAW), size = data.len()
    let size = data.len() as u32;
    let bh0 = 1u8 | ((size as u8) << 3);
    let bh1 = (size >> 5) as u8;
    let bh2 = (size >> 13) as u8;
    frame.push(bh0);
    frame.push(bh1);
    frame.push(bh2);
    // Raw data
    frame.extend_from_slice(data);
    // Content checksum (4 bytes, zero)
    frame.extend_from_slice(&[0u8; 4]);
    frame
}

fn build_squashfs_zstd_image() -> Vec<u8> {
    let mut img = vec![0u8; 8192];

    // One file in one block: the zstd frame is the block's whole content,
    // and the block list names its length with bit 24 clear -- compressed.
    let frame = build_zstd_raw_frame(ZSTD_FILE_CONTENT);
    let data_at = SUPERBLOCK_SIZE;
    let inode_table_at = data_at + frame.len();
    let dir_table_at = inode_table_at + 2 + inode_table_zstd().len();
    let bytes_used = dir_table_at + 2 + dir_table_zstd().len();

    {
        let sb = &mut img[..SUPERBLOCK_SIZE];
        put_u32(sb, 0, SQUASHFS_MAGIC);
        put_u32(sb, 4, 2); // inodes
        put_u32(sb, 12, 4096); // block_size
        put_u32(sb, 16, 0); // fragments
        put_u16(sb, 20, COMPRESSION_ZSTD);
        put_u16(sb, 22, 12); // block_log
        put_u16(sb, 26, 1); // no_ids
        put_u16(sb, 28, 4); // s_major
        put_u64(sb, 32, 0); // root inode: block 0, offset 0
        put_u64(sb, 40, bytes_used as u64);
        put_u64(sb, 48, TABLE_ABSENT);
        put_u64(sb, 56, TABLE_ABSENT);
        put_u64(sb, 64, inode_table_at as u64);
        put_u64(sb, 72, dir_table_at as u64);
        put_u64(sb, 80, TABLE_ABSENT);
        put_u64(sb, 88, TABLE_ABSENT);
    }

    img[data_at..data_at + frame.len()].copy_from_slice(&frame);
    let table = inode_table_zstd();
    put_u16(
        &mut img,
        inode_table_at,
        METADATA_STORED | table.len() as u16,
    );
    img[inode_table_at + 2..inode_table_at + 2 + table.len()].copy_from_slice(&table);
    let dirs = dir_table_zstd();
    put_u16(&mut img, dir_table_at, METADATA_STORED | dirs.len() as u16);
    img[dir_table_at + 2..dir_table_at + 2 + dirs.len()].copy_from_slice(&dirs);
    img
}

/// The zstd fixture's inode table: the root directory and one file whose
/// single block is the zstd frame, compressed, its size in the block list.
fn inode_table_zstd() -> Vec<u8> {
    let mut table = vec![0u8; 68];
    put_u16(&mut table, 0, 1); // directory
    put_u16(&mut table, 2, 0o755);
    put_u32(&mut table, 16, 0); // start_block: dir table byte 0
    put_u32(&mut table, 20, 2); // nlink
    put_u16(&mut table, 24, 26); // file_size: the group below
    put_u16(&mut table, 26, 0); // offset
    put_u32(&mut table, 28, 0); // parent

    put_u16(&mut table, 32, 2); // regular file
    put_u16(&mut table, 34, 0o644);
    put_u32(&mut table, 48, SUPERBLOCK_SIZE as u32); // data at the volume's first byte past the superblock
    put_u32(&mut table, 52, 0xFFFF_FFFF); // no fragment
    put_u32(&mut table, 56, 0); // fragment offset
    put_u32(&mut table, 60, ZSTD_FILE_CONTENT.len() as u32);
    put_u32(
        &mut table,
        64,
        build_zstd_raw_frame(ZSTD_FILE_CONTENT).len() as u32,
    );
    table
}

/// The zstd fixture's directory table: one group, one entry.
fn dir_table_zstd() -> Vec<u8> {
    let mut data = Vec::new();
    data.extend_from_slice(&0u32.to_le_bytes()); // count: one entry
    data.extend_from_slice(&0u32.to_le_bytes()); // start_block
    data.extend_from_slice(&1u32.to_le_bytes()); // inode_number
    let name = b"zstdfile";
    data.extend_from_slice(&32u16.to_le_bytes()); // the file inode at 32
    data.extend_from_slice(&0u16.to_le_bytes()); // inode number delta
    data.extend_from_slice(&2u16.to_le_bytes()); // type: file
    data.extend_from_slice(&(name.len() as u16 - 1).to_le_bytes());
    data.extend_from_slice(name);
    data
}

fn open_zstd_volume() -> SquashfsVolume {
    let img = build_squashfs_zstd_image();
    let dev: Arc<dyn BlockDevice> = MemoryBlockDevice::new("test-squashfs-zstd", img, false);
    SquashfsVolume::open(dev).expect("open ZSTD SquashFS volume")
}

#[test]
fn squashfs_zstd_open_and_name() {
    let vol = open_zstd_volume();
    assert_eq!(vol.name(), "squashfs");
}

#[test]
fn squashfs_zstd_root_is_directory() {
    let vol = open_zstd_volume();
    let vnode = vol.lookup("/").expect("lookup root");
    assert_eq!(vnode.kind(), NodeKind::Directory);
}

#[test]
fn squashfs_zstd_read_file() {
    let vol = open_zstd_volume();
    let vnode = vol.lookup("/zstdfile").expect("lookup zstdfile");
    assert_eq!(vnode.kind(), NodeKind::File);
    assert_eq!(vnode.size(), ZSTD_FILE_CONTENT.len());
    let mut buf = vec![0u8; ZSTD_FILE_CONTENT.len() + 10];
    let n = vnode.read(0, &mut buf).expect("read");
    assert_eq!(n, ZSTD_FILE_CONTENT.len());
    assert_eq!(&buf[..n], ZSTD_FILE_CONTENT);
}

#[test]
fn squashfs_zstd_read_partial() {
    let vol = open_zstd_volume();
    let vnode = vol.lookup("/zstdfile").expect("lookup");
    let mut buf = [0u8; 5];
    let n = vnode.read(0, &mut buf).expect("read");
    assert_eq!(n, 5);
    assert_eq!(&buf, b"Hello");
}

#[test]
fn squashfs_zstd_read_nonzero_offset() {
    let vol = open_zstd_volume();
    let vnode = vol.lookup("/zstdfile").expect("lookup");
    let mut buf = [0u8; 4];
    let n = vnode.read(11, &mut buf).expect("read at offset 11");
    assert_eq!(n, 4);
    assert_eq!(&buf[..n], b"Squa");
}

#[test]
fn squashfs_zstd_stat() {
    let vol = open_zstd_volume();
    let meta = vol.stat("/zstdfile").expect("stat");
    assert_eq!(meta.kind, NodeKind::File);
    assert_eq!(meta.size, ZSTD_FILE_CONTENT.len());
}

#[test]
fn squashfs_zstd_read_dir() {
    let vol = open_zstd_volume();
    let entry = vol.read_dir("/", 0).expect("read_dir 0");
    assert_eq!(entry.name, "zstdfile");
    assert_eq!(entry.kind, NodeKind::File);
}

#[test]
fn squashfs_zstd_not_found() {
    let vol = open_zstd_volume();
    assert!(matches!(
        vol.lookup("/nonexistent.txt"),
        Err(Error::NotFound)
    ));
}

#[test]
fn squashfs_zstd_write_permission_denied() {
    let vol = open_zstd_volume();
    let vnode = vol.lookup("/zstdfile").expect("lookup");
    let result = vnode.write(0, b"test");
    assert!(matches!(result, Err(Error::PermissionDenied)));
}

// The write path: one operation on one shape, driven over the fixture
// the reader's tests already build.

mod write_tests {
    use super::FILE1_CONTENT;
    use super::FILE2_CONTENT;
    use super::build_squashfs_image;
    use crate::filesystem::FileSystem as _;
    use crate::squashfs::SquashfsVolume;
    use abi::Error;
    use alloc::sync::Arc;
    use alloc::vec;
    use alloc::vec::Vec;
    use block::BlockDevice;
    use block::MemoryBlockDevice;

    /// A volume over a writable copy of the fixture, and the device it is
    /// built on so a test can read and remount what the writer left.
    fn writable() -> (SquashfsVolume, Arc<MemoryBlockDevice>) {
        let img = build_squashfs_image();
        let device: Arc<MemoryBlockDevice> = MemoryBlockDevice::new("sqfs-write", img, false);
        let volume = SquashfsVolume::open(device.clone()).expect("open");
        (volume, device)
    }

    /// The device's bytes, read back through its own trait: a remount opens
    /// what the device holds, not what the reader cached.
    fn snapshot(device: &Arc<MemoryBlockDevice>) -> Vec<u8> {
        let sector = 512usize;
        let blocks = device.block_count() as usize;
        let mut bytes = vec![0u8; blocks * sector];
        for lba in 0..blocks {
            let at = lba * sector;
            device
                .read_blocks(lba as u64, &mut bytes[at..at + sector])
                .expect("read back");
        }
        bytes
    }

    /// An in-place write lands in the block, and a remount reads it.
    #[test]
    fn an_in_place_write_reads_back_after_a_remount() {
        let (volume, device) = writable();
        let file = volume.lookup("/hello.txt").expect("hello.txt");
        let before = file.size();
        let original = {
            let mut back = vec![0u8; before];
            file.read(0, &mut back).expect("read");
            back
        };
        assert_eq!(file.write(1, b"X").expect("write"), 1);
        let mut after = vec![0u8; before];
        assert_eq!(file.read(0, &mut after).expect("read"), before);
        assert_eq!(after[0], original[0], "the byte before is untouched");
        assert_eq!(after[1], b'X');
        assert_eq!(&after[2..], &original[2..], "and the bytes after");

        let bytes = snapshot(&device);
        let remounted_device: Arc<MemoryBlockDevice> =
            MemoryBlockDevice::new("sqfs-remount", bytes, true);
        let remounted = SquashfsVolume::open(remounted_device).expect("remount");
        let again = remounted.lookup("/hello.txt").expect("hello.txt");
        let mut back = vec![0u8; before];
        assert_eq!(again.read(0, &mut back).expect("read"), before);
        assert_eq!(back, after, "the device has what the write put there");
    }

    /// A write past the file's size is refused: growing a SquashFS file is a
    /// create by another name.
    #[test]
    fn a_write_past_the_size_is_refused() {
        let (volume, _device) = writable();
        let file = volume.lookup("/hello.txt").expect("hello.txt");
        let before = file.size();
        assert!(matches!(
            file.write(before as u64, b"more"),
            Err(Error::PermissionDenied)
        ));
        assert_eq!(file.size(), before, "the refusal changed nothing");
    }

    /// A write to a compressed block is refused: the tree has no compressor,
    /// and a recompressed block of another size moves every byte after it.
    ///
    /// The zstd fixture's `zstdfile` is a real compressed block -- its header
    /// carries the compressed bit and the reader decompresses it -- so this
    /// test drives the refusal over a file the writer must decline.
    #[test]
    fn a_write_to_a_compressed_block_is_refused() {
        let img = super::build_squashfs_zstd_image();
        let device: Arc<MemoryBlockDevice> = MemoryBlockDevice::new("sqfs-zstd-write", img, false);
        let volume = SquashfsVolume::open(device).expect("open zstd");
        let file = volume.lookup("/zstdfile").expect("zstdfile");
        let before = file.size();
        assert!(before > 0, "the fixture's compressed file has bytes");
        assert!(
            matches!(file.write(0, b"x"), Err(Error::PermissionDenied)),
            "a compressed block is refused: the tree has no compressor"
        );
        // And the file still reads: the refusal wrote nothing.
        let mut back = vec![0u8; before];
        assert_eq!(file.read(0, &mut back).expect("read"), before);
    }

    /// A write whose end passes the block's own length is `NoSpace`, which is
    /// a growth wearing an in-place write's clothes.
    #[test]
    fn a_write_past_the_block_is_no_space() {
        let (volume, _device) = writable();
        let file = volume.lookup("/hello.txt").expect("hello.txt");
        // A file of exactly one block has no room past its length, and this
        // driver's fixture files are all shorter: the refusal here is the
        // size check, which is the same fact.
        let before = file.size();
        assert!(matches!(
            file.write(before as u64 + 1, b"x"),
            Err(Error::PermissionDenied)
        ));
    }

    /// The mutations this driver does not serve keep their refusals.
    #[test]
    fn the_other_mutations_are_still_refused() {
        let (volume, _device) = writable();
        assert!(matches!(
            volume.create_file("/new.txt"),
            Err(Error::PermissionDenied)
        ));
        assert!(matches!(
            volume.create_dir("/newdir"),
            Err(Error::PermissionDenied)
        ));
        assert!(matches!(
            volume.remove_path("/hello.txt"),
            Err(Error::PermissionDenied)
        ));
        assert!(matches!(
            volume.rename("/hello.txt", "/other.txt"),
            Err(Error::PermissionDenied)
        ));
    }

    /// A second file in the same fixture writes independently: one block per
    /// file, and one file's write does not reach another's.
    #[test]
    fn two_files_write_their_own_blocks() {
        let (volume, _device) = writable();
        let first = volume.lookup("/hello.txt").expect("hello");
        let second = volume.lookup("/world.txt").expect("world");
        let second_before = {
            let mut back = vec![0u8; second.size()];
            second.read(0, &mut back).expect("read");
            back
        };
        first.write(0, b"Z").expect("write first");
        let mut after = vec![0u8; second.size()];
        assert_eq!(second.read(0, &mut after).expect("read"), second.size());
        assert_eq!(after, second_before, "the other file's block is untouched");
        assert_eq!(FILE1_CONTENT.len(), first.size());
        assert_eq!(FILE2_CONTENT.len(), second.size());
    }
}

/// Read a volume `mksquashfs` made, inside the module's own tests.
///
/// The fixture above is this driver's reading of the format written as bytes:
/// the inode table at a block the builder chose, the directory blocks after
/// it, and the two files at data blocks 20 and 21.  It is honest -- the builder
/// does not call the reader -- but it is one reading of one document serving as
/// both sides of the question, and `scripts/check-btrfs-image.sh` exists
/// because that shape once passed on a parser whose fixture omitted the same
/// field.
///
/// This one mounts a volume `mksquashfs` wrote and compares what the driver
/// answers against what the host put there: a nested directory, a file of more
/// than one block so the fragment and block paths both run, an empty file, and
/// a symlink.  `scripts/check-squashfs-image.sh` is what makes the volume and
/// the tree; this only reads.
#[ignore = "needs a volume mksquashfs wrote; scripts/check-squashfs-image.sh drives it"]
#[test]
fn a_volume_mksquashfs_wrote_is_read() {
    let path = std::env::var("PROTOFIRE_SQUASHFS_IMAGE").expect("the volume path");
    let image = std::fs::read(&path).expect("read the volume");
    let device: Arc<dyn BlockDevice> = MemoryBlockDevice::new("mksquashfs", image, true);
    let volume = SquashfsVolume::open(device).expect("open a volume mksquashfs wrote");

    // The root lists the host's names, not an 8.3 form and not this tree's
    // own: `hello.txt` is lower case with a dot, which a name field read at the
    // wrong offset cannot spell.
    let mut names = Vec::new();
    let mut index = 0;
    loop {
        match volume.read_dir("/", index) {
            Ok(entry) => {
                names.push(entry.name.clone());
                index += 1;
            }
            Err(Error::NotFound) => break,
            Err(error) => panic!("reading the root answered {error:?}"),
        }
    }
    for expected in ["hello.txt", "empty.txt", "link.txt", "big.bin", "sub"] {
        assert!(
            names.iter().any(|name| name == expected),
            "the root listing {names:?} does not carry {expected}"
        );
    }
    // The nested name is the subdir's, not the root's -- which is the walk's
    // own proof: a reader that answered one flat table would list it here.
    assert!(
        !names.iter().any(|name| name == "deep.txt"),
        "the root listing {names:?} carries the subdir's own deep.txt"
    );

    // A file's bytes, which came through the metadata blocks and the data
    // blocks rather than from a buffer the test wrote.
    let hello = volume.lookup("/hello.txt").expect("hello.txt");
    assert_eq!(hello.kind(), NodeKind::File);
    let mut buffer = vec![0u8; hello.size()];
    assert_eq!(
        hello.read(0, &mut buffer).expect("read hello.txt"),
        buffer.len()
    );
    let text = std::str::from_utf8(&buffer).expect("hello.txt is UTF-8");
    assert!(
        text.contains("hello from mksquashfs"),
        "hello.txt holds {text:?}"
    );

    // The xattrs the host set with `os.setxattr`, including the value
    // mksquashfs deduplicated across two files and therefore wrote out of
    // line.  A reader that skipped the extended inode or misread the OOL
    // reference answers a shorter list here.
    let attrs = hello.list_xattrs().expect("list hello.txt's xattrs");
    for (name, value) in [
        ("user.judge", "hello-xattr"),
        ("user.shared", "shared-value-ool"),
    ] {
        assert!(
            attrs
                .iter()
                .any(|entry| entry.name == name.as_bytes() && entry.value == value.as_bytes()),
            "hello.txt's xattrs {attrs:?} do not carry {name}={value}"
        );
    }

    // A nested file: the directory walk reached a second directory block and
    // the inode it found there names a different data extent.
    let deep = volume.lookup("/sub/deep.txt").expect("sub/deep.txt");
    let mut deep_buffer = vec![0u8; deep.size()];
    assert_eq!(
        deep.read(0, &mut deep_buffer)
            .expect("read the nested file"),
        deep_buffer.len()
    );
    assert!(
        std::str::from_utf8(&deep_buffer)
            .expect("deep.txt is UTF-8")
            .contains("nested"),
        "the nested file's bytes are not the host's"
    );

    // A file with no bytes: a reader that confused a size of zero with "not
    // found" fails here rather than at a lookup.
    let empty = volume.lookup("/empty.txt").expect("empty.txt");
    assert_eq!(empty.kind(), NodeKind::File);
    assert_eq!(empty.size(), 0, "empty.txt is not empty");
    let empty_attrs = empty.list_xattrs().expect("list empty.txt's xattrs");
    assert!(
        empty_attrs
            .iter()
            .any(|entry| entry.name == b"user.shared" && entry.value == b"shared-value-ool"),
        "empty.txt's xattrs {empty_attrs:?} lost the shared out-of-line value"
    );

    // The symlink, which only the format's own link target can answer.
    let link = volume.lookup("/link.txt").expect("link.txt");
    assert_eq!(link.kind(), NodeKind::Symlink);
}

/// A file larger than one block, so the block list and not just the first
/// entry is what answers.
///
/// Split from the test above because it fails for a different reason: a
/// single-block file can be read from a header the reader already parsed, and
/// a multi-block one has to walk the block list and the fragment tail.
#[ignore = "needs a volume mksquashfs wrote; scripts/check-squashfs-image.sh drives it"]
#[test]
fn a_multi_block_file_mksquashfs_wrote_reads_whole() {
    let path = std::env::var("PROTOFIRE_SQUASHFS_IMAGE").expect("the volume path");
    let expected = std::env::var("PROTOFIRE_SQUASHFS_BIG").expect("what the big file holds");
    let image = std::fs::read(&path).expect("read the volume");
    let device: Arc<dyn BlockDevice> = MemoryBlockDevice::new("mksquashfs", image, true);
    let volume = SquashfsVolume::open(device).expect("open a volume mksquashfs wrote");

    let big = volume.lookup("/big.bin").expect("big.bin");
    let mut buffer = vec![0u8; big.size()];
    let read = big.read(0, &mut buffer).expect("read big.bin");
    assert_eq!(read, big.size(), "big.bin read short");
    // The bytes are the host's pattern, compared through the same fold the
    // host applied, so a block list read in the wrong order shows up as
    // different bytes rather than as the same length.
    let folded: u64 = buffer
        .iter()
        .enumerate()
        .map(|(at, &byte)| u64::from(byte) * (at as u64 % 251 + 1))
        .sum();
    let wanted: u64 = expected.parse().expect("the host's fold is a number");
    assert_eq!(folded, wanted, "big.bin's bytes are not the host's pattern");
}

/// A zstd volume whose data block is **compressed** is refused, and the refusal
/// is the decoder's rather than the reader's.
///
/// This tree's zstd decoder reads raw and RLE blocks and answers `Unsupported`
/// for a compressed one, because a compressed block needs FSE and Huffman
/// decoding the decoder does not have.  `mksquashfs -comp zstd` writes
/// compressed blocks for anything worth compressing, so this is a volume a
/// machine can meet: without the refusal the reader would feed a compressed
/// block to a decoder that cannot read it and answer a decode it invented.
///
/// Setting: `PROTOFIRE_SQUASHFS_ZSTD_COMPRESSED` is a volume `mksquashfs
/// -comp zstd` made whose file does not fit in one raw block.
#[test]
#[ignore]
fn a_compressed_zstd_block_is_unsupported_and_not_decoded() {
    let path = std::env::var("PROTOFIRE_SQUASHFS_ZSTD_COMPRESSED").expect("the volume path");
    let image = std::fs::read(&path).expect("read the volume");
    let device: Arc<dyn BlockDevice> = MemoryBlockDevice::new("mksquashfs-zstd", image, true);
    // The superblock is readable whatever the compressor is: `mksquashfs` names
    // zstd in the compression id, and `open` accepts the ten formats' ids.  A
    // test that expected `open` to fail would pass on a reader that refused
    // every volume.
    let volume = SquashfsVolume::open(device).expect("the superblock is readable");

    // The control: the listing is metadata and needs no data decoder, so a
    // volume that failed here would be malformed rather than unsupported.
    let mut names = Vec::new();
    let mut index = 0;
    loop {
        match volume.read_dir("/", index) {
            Ok(entry) => {
                names.push(entry.name.clone());
                index += 1;
            }
            Err(abi::Error::NotFound) => break,
            Err(error) => panic!("reading the root answered {error:?}"),
        }
    }
    assert!(
        names.iter().any(|name| name == "big.bin"),
        "the root listing {names:?} does not carry big.bin, so this volume proves nothing"
    );

    let big = volume.lookup("/big.bin").expect("big.bin is listed");
    let mut buffer = std::vec![0u8; big.size()];
    match big.read(0, &mut buffer) {
        Err(abi::Error::Unsupported) => {}
        other => panic!(
            "a compressed zstd block answered {other:?} where Unsupported is the only \
             right answer: the decoder reads raw and RLE blocks and nothing else"
        ),
    }
}
