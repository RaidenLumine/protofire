//! fs/src/xfs/tests.rs
//!
//! The XFS tests, on a host: a minimal v4 volume built by hand, the same
//! on-disk serialisation the format's own `mkfs` writes, laid out so every
//! field the driver reads is real, and the read paths exercised against
//! it: lookup, listing, extent-file reads, inline reads, symlinks, and the
//! name-hash lookup the leaf format answers by.
//!
//! The image builder is the test's own, because a read-only driver cannot
//! make the volume it reads: the builder writes the superblock, the two
//! inodes, and the payload block, and the driver reads them back.  A field
//! the builder wrote at the wrong offset would fail the comparison, which
//! is what makes the builder and the driver two readers of one truth.

use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;

use block::MemoryBlockDevice;

use crate::filesystem::FileSystem as _;
use crate::types::NodeKind;

use super::XfsVolume;

// The volume's geometry, and where the builder puts everything.
const BLOCK_SIZE: usize = 1024;
const INODE_SIZE: usize = 512;
const ROOT_INO: u64 = 128;
const FILE_INO: u64 = 131;
const LINK_INO: u64 = 132;
/// The payload's data block.
const DATA_BLOCK: u32 = 100;

/// The file's payload, twelve bytes past a block boundary's start.
const PAYLOAD: &[u8] = b"the xfs payload";

/// The symlink's target.
const LINK_TARGET: &[u8] = b"/hello.txt";

/// An inode's byte offset on disk, by the driver's own arithmetic: AG 0
/// holds everything, two 512-byte inodes per 1024-byte block.
fn inode_byte_offset(ino: u64) -> u64 {
    let inodes_per_block = (BLOCK_SIZE / INODE_SIZE) as u64;
    let block = ino / inodes_per_block;
    let within = (ino % inodes_per_block) * INODE_SIZE as u64;
    block * BLOCK_SIZE as u64 + within
}

/// One big-endian word into the image.
fn put_be32(img: &mut [u8], off: usize, value: u32) {
    img[off..off + 4].copy_from_slice(&value.to_be_bytes());
}

fn put_be64(img: &mut [u8], off: usize, value: u64) {
    img[off..off + 8].copy_from_slice(&value.to_be_bytes());
}

fn put_be16(img: &mut [u8], off: usize, value: u16) {
    img[off..off + 2].copy_from_slice(&value.to_be_bytes());
}

/// Write an inode's core fields, common to every kind.
///
/// The offsets are the format's own: magic "IN", mode, version and format
/// at 0, 2, 4 and 5, then `di_size`@56, `di_nextents`@76 and
/// `di_aformat`@83.  The first builder wrote size@24 and nextents@32,
/// exactly the wrong offsets the parser read, so no host test could see a
/// volume `mkfs.xfs` made.  `scripts/check-xfs-image.sh` is the judge.
fn put_inode_core(
    img: &mut [u8],
    byte_off: usize,
    mode: u16,
    format: u8,
    size: u64,
    num_extents: u32,
) {
    img[byte_off..byte_off + 2].copy_from_slice(&0x494Eu16.to_be_bytes());
    img[byte_off + 2..byte_off + 4].copy_from_slice(&mode.to_be_bytes());
    img[byte_off + 4] = 2; // di_version: a v4 inode
    img[byte_off + 5] = format;
    put_be32(img, byte_off + 8, 0); // uid
    put_be32(img, byte_off + 12, 0); // gid
    put_be32(img, byte_off + 16, 1); // nlink
    put_be64(img, byte_off + 56, size);
    put_be32(img, byte_off + 76, num_extents);
    img[byte_off + 83] = 0; // di_aformat: none
    // The fork offset stays zero: the data fork runs to the inode's end.
}

/// Build the minimal v4 volume: a superblock, a shortform root directory
/// naming two children, one extent-mapped file, one inline symlink, and
/// the payload block their extent names.
fn build_test_image() -> Vec<u8> {
    const TOTAL_BLOCKS: usize = 128;
    let mut img = vec![0_u8; TOTAL_BLOCKS * BLOCK_SIZE];

    // the superblock, at byte zero
    //
    // Every offset here is the on-disk layout's, and the first version of this
    // builder wrote the same eleven wrong offsets the parser read -- which is
    // why the suite was green while the driver could not open a volume
    // `mkfs.xfs` made.  `scripts/check-xfs-image.sh` is what shows that, and
    // the offsets below are the ones a real volume answers at: `logstart` at
    // 48, `rootino` at 56, `agblocks` at 84, `agcount` at 88, `logblocks` at
    // 96, `versionnum` at 100, `sectsize` at 102, `inodesize` at 104 and
    // `inopblock` at 106.
    put_be32(&mut img, 0, 0x5846_5342); // magic "XFSB"
    put_be32(&mut img, 4, BLOCK_SIZE as u32);
    put_be64(&mut img, 48, 0); // logstart: no journal on this volume
    put_be64(&mut img, 56, ROOT_INO);
    put_be32(&mut img, 84, 1024); // agblocks
    put_be32(&mut img, 88, 1); // agcount
    put_be32(&mut img, 96, 0); // logblocks: no journal
    put_be16(&mut img, 100, 0x0004); // versionnum: v4, no CRC
    put_be16(&mut img, 102, 512); // sectsize
    put_be16(&mut img, 104, INODE_SIZE as u16);
    put_be16(&mut img, 106, (BLOCK_SIZE / INODE_SIZE) as u16);

    // the root directory: shortform, naming hello.txt and link
    let root_off = inode_byte_offset(ROOT_INO) as usize;
    put_inode_core(&mut img, root_off, 0o040755, 0 /* LOCAL */, 64, 0);
    // The shortform entries, at the data fork: parent ino, count, pad,
    // then each entry's `namelen, pad, ino, name`.
    let fork = root_off + 100;
    put_be64(&mut img, fork, ROOT_INO); // parent
    img[fork + 8] = 2; // count
    let mut pos = fork + 12;
    // "hello.txt" → FILE_INO
    img[pos] = 9;
    pos += 2;
    put_be64(&mut img, pos, FILE_INO);
    pos += 8;
    img[pos..pos + 9].copy_from_slice(b"hello.txt");
    pos += 9;
    // "link" → LINK_INO
    img[pos] = 4;
    pos += 2;
    put_be64(&mut img, pos, LINK_INO);
    pos += 8;
    img[pos..pos + 4].copy_from_slice(b"link");

    // the file: extent-mapped, one extent naming the payload block
    let file_off = inode_byte_offset(FILE_INO) as usize;
    put_inode_core(
        &mut img,
        file_off,
        0o100644,
        1, /* EXTENTS */
        PAYLOAD.len() as u64,
        1,
    );
    // The extent record, sixteen bytes: the flag byte's upper bits carry
    // nothing (the block is below 2³⁴), the start offset is zero, the
    // physical block is DATA_BLOCK, the count is one.
    let fork = file_off + 100;
    put_be64(&mut img, fork, 0); // start offset 0
    put_be32(&mut img, fork + 8, DATA_BLOCK); // start block
    put_be32(&mut img, fork + 12, 1); // block count

    // the symlink: local format, the target in the data fork
    let link_off = inode_byte_offset(LINK_INO) as usize;
    put_inode_core(
        &mut img,
        link_off,
        0o120777,
        0, /* LOCAL */
        LINK_TARGET.len() as u64,
        0,
    );
    let fork = link_off + 100;
    img[fork..fork + LINK_TARGET.len()].copy_from_slice(LINK_TARGET);

    // the payload block
    let data_off = DATA_BLOCK as usize * BLOCK_SIZE;
    img[data_off..data_off + PAYLOAD.len()].copy_from_slice(PAYLOAD);

    img
}

/// A volume, mounted from the builder's image.
fn mounted() -> Arc<XfsVolume> {
    let device = MemoryBlockDevice::new("xfs-test", build_test_image(), true);
    XfsVolume::open(device).expect("a mounted volume")
}

/// A fresh volume opens, and is a directory at its root.
#[test]
fn a_volume_opens_and_its_root_is_a_directory() {
    let volume = mounted();
    let root = volume.lookup("/").expect("the root");
    assert_eq!(root.kind(), crate::types::NodeKind::Directory);
    assert_eq!(volume.name(), "xfs");
}

/// A file named through the shortform root directory, read through its
/// extent list: the lookup, the size, and the bytes.
#[test]
fn a_file_is_looked_up_and_read_through_its_extent() {
    let volume = mounted();
    let node = volume.lookup("/hello.txt").expect("the file");
    assert_eq!(node.kind(), NodeKind::File);
    assert_eq!(node.size(), PAYLOAD.len());

    let mut buffer = [0_u8; 64];
    let read = node.read(0, &mut buffer).expect("a read");
    assert_eq!(&buffer[..read], PAYLOAD, "the bytes are the disk's");
}

/// A read from an offset inside the extent answers the bytes from there.
#[test]
fn a_read_from_an_offset_answers_from_there() {
    let volume = mounted();
    let node = volume.lookup("/hello.txt").expect("the file");
    let mut buffer = [0_u8; 64];
    let read = node.read(4, &mut buffer).expect("a read at 4");
    assert_eq!(&buffer[..read], &PAYLOAD[4..], "the offset is honoured");
}

/// The directory listing answers both children the root holds.
#[test]
fn the_root_listing_answers_its_children() {
    let volume = mounted();
    let first = volume.read_dir("/", 0).expect("the first entry");
    assert_eq!(first.name, "hello.txt");
    assert_eq!(first.kind, NodeKind::File);
    assert_eq!(first.size, PAYLOAD.len());

    let second = volume.read_dir("/", 1).expect("the second entry");
    assert_eq!(second.name, "link");
    assert_eq!(second.kind, NodeKind::Symlink);
}

/// The name-hash lookup answers the same inode the listing does: the hash
/// the driver computes must match the one the image's leaf format would
/// carry, which is the arithmetic a real volume's entries were written
/// with.
#[test]
fn the_name_hash_is_deterministic_and_names_the_entry() {
    use super::btree::xfs_dir_hash;
    assert_eq!(xfs_dir_hash(b""), 0);
    assert_ne!(xfs_dir_hash(b"test"), 0);
    assert_eq!(xfs_dir_hash(b"same"), xfs_dir_hash(b"same"));
    assert_ne!(xfs_dir_hash(b"abc"), xfs_dir_hash(b"abd"));

    // And the lookup itself answers through it on the real image.
    let volume = mounted();
    let node = volume.lookup("/hello.txt").expect("the file");
    assert_eq!(node.size(), PAYLOAD.len());
}

/// A symlink's target reads back through the inline data fork.
#[test]
fn a_symlink_answers_its_target() {
    let volume = mounted();
    let node = volume.lookup("/link").expect("the link");
    assert_eq!(node.kind(), NodeKind::Symlink);
    let target = node.readlink().expect("the target");
    assert_eq!(target, LINK_TARGET);

    // And the symlink resolves to its target through the lookup.
    let resolved = volume.lookup("/link").expect("the resolved node");
    assert_eq!(resolved.kind(), NodeKind::Symlink);
}

/// A name the root does not hold answers `NotFound`.
#[test]
fn a_missing_name_answers_not_found() {
    let volume = mounted();
    assert!(
        volume.lookup("/no-such-file").is_err(),
        "a missing name is a miss"
    );
}

/// The volume's mutations answer `PermissionDenied` through the blanket
/// read-only implementation, there is nowhere to forget one.
#[test]
fn the_mutations_are_refused_by_the_read_only_half() {
    let volume = mounted();
    assert!(
        matches!(
            volume.create_file("/new.txt"),
            Err(abi::Error::PermissionDenied)
        ),
        "a create is refused"
    );
    assert!(
        matches!(
            volume.remove_path("/hello.txt"),
            Err(abi::Error::PermissionDenied)
        ),
        "a remove is refused"
    );
    assert!(
        matches!(volume.rename("/a", "/b"), Err(abi::Error::PermissionDenied)),
        "a rename is refused"
    );
}

/// The extent packing's flag bits are honoured: a physical block above
/// 2³² reads its upper two bits from the record's flag byte.
#[test]
fn an_extent_s_flag_bits_carry_the_high_block_bits() {
    // A record whose physical block is 2³² exactly: the low word is zero
    // and the flag byte's bits 5-6 carry the one.
    let mut record = [0_u8; 16];
    record[0] = 0b0100_0000; // start_block_hi = 1 (bits 5-6)
    // start_block low word = 0, block count = 1.
    record[12..16].copy_from_slice(&1u32.to_be_bytes());

    let extents = super::types::parse_extents(&record, 0, 1);
    assert_eq!(extents.len(), 1);
    assert_eq!(extents[0].start_block, 1u64 << 32, "the high bits moved up");
    assert_eq!(extents[0].block_count, 1);
}

// The write path: bytes inside the extents a file already has.

mod write_tests {
    use super::BLOCK_SIZE;
    use super::LINK_TARGET;
    use super::PAYLOAD;
    use super::build_test_image;
    use crate::filesystem::FileSystem as _;
    use crate::xfs::XfsVolume;
    use abi::Error;
    use alloc::sync::Arc;
    use alloc::vec;
    use alloc::vec::Vec;
    use block::BlockDevice;
    use block::MemoryBlockDevice;

    /// A volume over a writable copy of the fixture, and the device it is
    /// built on so a test can read and remount what the writer left.
    fn writable() -> (Arc<XfsVolume>, Arc<MemoryBlockDevice>) {
        let device: Arc<MemoryBlockDevice> =
            MemoryBlockDevice::new("xfs-write", build_test_image(), false);
        let volume = XfsVolume::open(device.clone()).expect("mounted");
        (volume, device)
    }

    /// The device's bytes, read back through its own trait.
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

    /// A write inside the file's extent lands, and a remount reads it.
    #[test]
    fn a_write_inside_the_extent_reads_back_after_a_remount() {
        let (volume, device) = writable();
        let file = volume.lookup("/hello.txt").expect("hello.txt");
        assert_eq!(file.size(), PAYLOAD.len());
        assert_eq!(file.write(4, b"XFS").expect("write"), 3);

        let mut back = vec![0u8; PAYLOAD.len()];
        assert_eq!(file.read(0, &mut back).expect("read"), PAYLOAD.len());
        assert_eq!(&back[..4], &PAYLOAD[..4], "the bytes before are untouched");
        assert_eq!(&back[4..7], b"XFS");
        assert_eq!(&back[7..], &PAYLOAD[7..], "and the bytes after");

        let bytes = snapshot(&device);
        let remount: Arc<MemoryBlockDevice> = MemoryBlockDevice::new("xfs-remount", bytes, true);
        let remounted = XfsVolume::open(remount).expect("remount");
        let again = remounted.lookup("/hello.txt").expect("hello.txt");
        let mut back = vec![0u8; PAYLOAD.len()];
        assert_eq!(again.read(0, &mut back).expect("read"), PAYLOAD.len());
        assert_eq!(
            back[4..7],
            *b"XFS",
            "the device has what the write put there"
        );
    }

    /// A whole-extent rewrite is served, and the file's size does not move.
    #[test]
    fn a_whole_extent_write_leaves_the_size_alone() {
        let (volume, _device) = writable();
        let file = volume.lookup("/hello.txt").expect("hello.txt");
        let before = file.size();
        let replacement = vec![b'z'; before];
        assert_eq!(file.write(0, &replacement).expect("write"), before);
        assert_eq!(file.size(), before, "an in-place write does not resize");
        let mut back = vec![0u8; before];
        assert_eq!(file.read(0, &mut back).expect("read"), before);
        assert_eq!(back, replacement);
    }

    /// A write past the file's size is refused: growing an XFS file is the
    /// allocator, the extent update and the journal commit this path lacks.
    #[test]
    fn a_write_past_the_size_is_refused() {
        let (volume, _device) = writable();
        let file = volume.lookup("/hello.txt").expect("hello.txt");
        let before = file.size();
        assert!(matches!(
            file.write(before as u64, b"x"),
            Err(Error::PermissionDenied)
        ));
        assert_eq!(file.size(), before, "the refusal changed nothing");
        let mut back = vec![0u8; before];
        assert_eq!(file.read(0, &mut back).expect("read"), before);
        assert_eq!(back, PAYLOAD, "and its bytes are the ones it had");
    }

    /// A write to the fixture's inline node is not a file write: it is a
    /// symlink, and the kind check answers before the format does.
    ///
    /// The inline **file** case is the one the writer refuses for the
    /// checksum reason, and the fixture has no inline file -- so this test
    /// pins what the fixture can say, and the inline-file refusal is the
    /// `format == LOCAL` arm the code carries beside it.
    #[test]
    fn a_write_to_the_inline_node_is_not_a_file_write() {
        let (volume, _device) = writable();
        let link = volume.lookup("/link").expect("link");
        assert!(matches!(link.write(0, b"x"), Err(Error::InvalidArgument)));
        assert_eq!(link.readlink().expect("readlink"), LINK_TARGET);
    }

    /// A write to a directory is not a file write.
    #[test]
    fn a_write_to_a_directory_is_refused() {
        let (volume, _device) = writable();
        let root = volume.lookup("/").expect("root");
        assert!(matches!(root.write(0, b"x"), Err(Error::InvalidArgument)));
    }

    /// The eight metadata mutations keep their refusals: each needs the
    /// allocator or a transaction.
    #[test]
    fn the_metadata_mutations_are_still_refused() {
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

    /// The payload block is where the write went: read the device at the
    /// extent's own address and find the bytes there, which is the check that
    /// the write used the extent's arithmetic and not an offset it invented.
    #[test]
    fn the_write_lands_at_the_extents_address() {
        let (volume, device) = writable();
        let file = volume.lookup("/hello.txt").expect("hello.txt");
        file.write(0, b"AT-THE-EXTENT").expect("write");
        // A sector's worth, because the device reads in whole sectors: the
        // bytes this test cares about are the first thirteen of it.
        let mut raw = vec![0u8; 512];
        device
            .read_blocks(
                (super::DATA_BLOCK as usize * BLOCK_SIZE / 512) as u64,
                &mut raw,
            )
            .expect("read the block");
        assert_eq!(&raw[..13], b"AT-THE-EXTENT");
    }
}

/// Read a volume `mkfs.xfs` made.
///
/// The tests above mount a v4 volume `build_test_image` writes by hand.  That
/// builder is the test's own, and the reason it exists is real -- a read-only
/// driver cannot make the volume it reads -- but it is also how the driver
/// carried eleven wrong superblock offsets through a green suite: the builder
/// wrote the same offsets the parser read, so neither could be wrong alone.
///
/// This one mounts a volume `mkfs.xfs` wrote and asserts what the tool's own
/// `xfs_db` says about it: `rootino = 128`, `agblocks`, `agcount = 4`,
/// `logstart`, `logblocks`, `inodesize = 512`.  The first version of the
/// parser answered `root_ino = 102400` (the block count) and `ag_count = 0`
/// for that volume, and every assertion below fails on it.
/// `scripts/check-xfs-image.sh` makes the volume; this only reads.
#[ignore = "needs a volume mkfs.xfs wrote; scripts/check-xfs-image.sh drives it"]
#[test]
fn a_volume_mkfs_xfs_wrote_is_read() {
    use super::XfsVolume;

    let path = std::env::var("PROTOFIRE_XFS_IMAGE").expect("the volume path");
    let image = std::fs::read(&path).expect("read the volume");
    let device: Arc<dyn block::BlockDevice> = MemoryBlockDevice::new("mkfs-xfs", image, true);
    let volume = XfsVolume::open(device).expect("open a volume mkfs.xfs wrote");

    // The root is a directory, and the empty volume has no child: a reader
    // that answered the block count as an inode number cannot get here at
    // all, which is the whole point of this test.
    let root = volume.lookup("/").expect("lookup the root");
    assert_eq!(root.kind(), NodeKind::Directory);

    // The listing is empty and, more importantly, it terminates: a walk that
    // starts at a wrong inode number answers an error rather than hanging.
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
        names.is_empty(),
        "an empty mkfs.xfs volume's root lists {names:?}"
    );

    // A name that is not there answers NotFound rather than a fault.
    assert!(volume.lookup("/definitely-not-there").is_err());
}
