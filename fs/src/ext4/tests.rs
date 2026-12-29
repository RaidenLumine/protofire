//! fs/src/ext4/tests.rs
//!
//! The ext4 tests, all on a host: a volume this module's own formatter
//! makes on an in-memory device, mounted, written, flushed, and **reopened
//! from the raw bytes**, which is the round trip a boot actually runs, and
//! the one a parser that agreed with its own writer could never catch.
//!
//! The device is `block`'s [`MemoryBlockDevice`], and every volume here is
//! formatted fresh, so a test's volume is the write path's own product: a
//! failure in the formatter, the reader, the allocator, or the journal
//! shows up as a test that cannot read what it just wrote.

use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;

use block::BlockDevice;
use block::MemoryBlockDevice;

use crate::filesystem::FileSystem as _;
use crate::types::NodeKind;

use super::Ext4Volume;

/// How many one-kilobyte blocks a test volume has: four megabytes, one
/// group, room for the journal, the inode table and the files below.
const TEST_BLOCKS: u32 = 4096;

/// A freshly formatted volume, as its raw bytes on an in-memory device.
fn formatted() -> Arc<MemoryBlockDevice> {
    let device = MemoryBlockDevice::new(
        "ext4-test",
        alloc::vec![0_u8; TEST_BLOCKS as usize * 1024],
        false,
    );
    Ext4Volume::make(device.clone(), TEST_BLOCKS).expect("a formatted volume");
    device
}

/// A volume, opened on the device itself: the first mount after a format.
fn mounted(device: &Arc<MemoryBlockDevice>) -> Arc<Ext4Volume> {
    Ext4Volume::open(device.clone()).expect("a mounted volume")
}

/// A volume, mounted from the bytes the device now holds: the image is read
/// back **off the device** through its own interface and opened as a new
/// volume, which is what a boot does when it finds a disk, nothing
/// survives by staying in memory the first volume holds.
fn remounted(device: &Arc<MemoryBlockDevice>) -> Arc<Ext4Volume> {
    const SECTORS: usize = TEST_BLOCKS as usize * 1024 / 512;
    let mut image = Vec::with_capacity(SECTORS * 512);
    for sector in 0..SECTORS as u64 {
        let mut chunk = [0_u8; 512];
        block::BlockDevice::read_blocks(device.as_ref(), sector, &mut chunk)
            .expect("read the formatted image back");
        image.extend_from_slice(&chunk);
    }
    let device = MemoryBlockDevice::new("ext4-remount", image, false);
    Ext4Volume::open(device).expect("a mounted volume")
}

/// A fresh volume opens, and is a directory at its root.
#[test]
fn a_formatted_volume_opens_and_its_root_is_a_directory() {
    let device = formatted();
    let volume = mounted(&device);
    assert!(
        volume.name().starts_with("ext4:"),
        "the volume names itself"
    );
    let root = volume.lookup("/").expect("the root");
    assert_eq!(root.kind(), NodeKind::Directory);
}

/// A file created, written, flushed, and read back **after a remount**.
///
/// This is the test the write path exists for: the bytes are the file's on
/// the disk the device holds, not the cache's, because the volume that
/// reads them was built from the raw bytes the first one flushed.  A write
/// that only reached the cache, a size that lied, or an extent that named
/// the wrong block would each fail the comparison.
#[test]
fn a_written_file_is_the_disks_own_bytes_after_a_remount() {
    let device = formatted();
    {
        let volume = mounted(&device);
        let node = volume.create_file("/hello.txt").expect("a create");
        let written = node
            .write(0, b"hello from the ext4 write path")
            .expect("a write");
        assert_eq!(written, 30);
        volume.sync().expect("a flush");
    }

    let volume = remounted(&device);
    let node = volume
        .lookup("/hello.txt")
        .expect("the file, after remount");
    assert_eq!(node.size(), 30, "the size is the disk's, not the cache's");
    let mut buffer = [0_u8; 64];
    let read = node.read(0, &mut buffer).expect("a read");
    assert_eq!(
        &buffer[..read],
        b"hello from the ext4 write path",
        "the bytes are the ones written, read back through a fresh open"
    );
}

/// A write that runs past one block: two blocks, allocated and chained, and
/// every byte lands where the extent tree says it does.
#[test]
fn a_write_across_blocks_reads_back_whole() {
    let device = formatted();
    {
        let volume = mounted(&device);
        let node = volume.create_file("/two-blocks.txt").expect("a create");
        let payload: alloc::vec::Vec<u8> = (0..2500u32).map(|i| (i % 251) as u8).collect();
        let written = node.write(0, &payload).expect("a write");
        assert_eq!(written, 2500, "two blocks and a bit");
        volume.sync().expect("a flush");
    }

    let volume = remounted(&device);
    let node = volume.lookup("/two-blocks.txt").expect("the file");
    let mut buffer = [0_u8; 2500];
    let read = node.read(0, &mut buffer).expect("a read");
    assert_eq!(read, 2500);
    for (index, byte) in buffer[..read].iter().enumerate() {
        assert_eq!(*byte, (index as u32 % 251) as u8, "byte {index} moved");
    }
}

/// A write into a file's middle does not take the bytes around it: the
/// read-modify-write the partial block needs.
#[test]
fn a_write_in_the_middle_keeps_the_bytes_around_it() {
    let device = formatted();
    {
        let volume = mounted(&device);
        let node = volume.create_file("/middle.txt").expect("a create");
        node.write(0, b"AAABBBCCC").expect("the first write");
        node.write(3, b"xy").expect("the overwrite");
        volume.sync().expect("a flush");
    }

    // What the device itself holds at the file's block, straight off the
    // interface.
    let mut raw = [0_u8; 1024];
    for i in 0..2usize {
        block::BlockDevice::read_blocks(
            device.as_ref(),
            (86 * 2 + i) as u64,
            &mut raw[i * 512..(i + 1) * 512],
        )
        .expect("a raw read");
    }
    // The journal superblock's errno, on the device.
    let mut jsb = [0_u8; 512];
    block::BlockDevice::read_blocks(device.as_ref(), 42, &mut jsb).expect("a raw read");
    // The data block holds the overwritten bytes, and the journal
    // superblock's errno is zero, the commit's own word for "clean"
    // with its start wherever the cursor landed, which is the journal's
    // business and not the test's.
    assert_eq!(&raw[..9], &b"AAAxyBCCC"[..], "the overwrite is on the disk");
    assert_eq!(&jsb[0x30..0x34], &[0, 0, 0, 0], "the journal is clean");

    let volume = remounted(&device);
    let node = volume.lookup("/middle.txt").expect("the file");
    let mut buffer = [0_u8; 9];
    let read = node.read(0, &mut buffer).expect("a read");
    assert_eq!(
        &buffer[..read],
        b"AAAxyBCCC",
        "only the written bytes moved"
    );
}

/// Directories: created, listed, a file made inside one, and the listing
/// answers with the names the volume holds, after a remount.
#[test]
fn a_directory_holds_what_was_made_in_it() {
    let device = formatted();
    {
        let volume = mounted(&device);
        volume.create_dir("/notes").expect("a directory");
        let file = volume.create_file("/notes/todo.txt").expect("a create");
        file.write(0, b"buy milk").expect("a write");
        volume.sync().expect("a flush");
    }

    let volume = remounted(&device);
    let entry = volume.read_dir("/notes", 0).expect("the first entry");
    assert_eq!(entry.name, "todo.txt");
    assert_eq!(entry.kind, NodeKind::File);
    assert_eq!(entry.size, 8);
    // The listing past the end answers `NotFound`, which is how a caller
    // knows it is done.
    assert!(volume.read_dir("/notes", 1).is_err());

    let node = volume.lookup("/notes/todo.txt").expect("the file inside");
    let mut buffer = [0_u8; 8];
    let read = node.read(0, &mut buffer).expect("a read");
    assert_eq!(&buffer[..read], b"buy milk");
}

/// A rename moves the file, its bytes and nothing else.
#[test]
fn a_rename_moves_the_file_and_its_bytes() {
    let device = formatted();
    {
        let volume = mounted(&device);
        let node = volume.create_file("/draft.txt").expect("a create");
        node.write(0, b"final v2").expect("a write");
        volume.rename("/draft.txt", "/sent.txt").expect("a rename");
        volume.sync().expect("a flush");
    }

    let volume = mounted(&device);
    assert!(volume.lookup("/draft.txt").is_err(), "the old name is gone");
    let node = volume.lookup("/sent.txt").expect("the new name");
    let mut buffer = [0_u8; 8];
    let read = node.read(0, &mut buffer).expect("a read");
    assert_eq!(&buffer[..read], b"final v2", "the bytes moved with it");
}

/// A removal takes the file and its blocks, and the directory listing
/// answers nothing for it afterwards.
#[test]
fn a_removal_takes_the_file_and_its_blocks() {
    let device = formatted();
    {
        let volume = mounted(&device);
        let node = volume.create_file("/gone.txt").expect("a create");
        node.write(0, b"soon forgotten").expect("a write");
        volume.remove_path("/gone.txt").expect("a remove");
        volume.sync().expect("a flush");
    }

    let volume = remounted(&device);
    assert!(volume.lookup("/gone.txt").is_err());
}

/// A removal of a directory that still has children is refused, and the
/// children are the reason.
#[test]
fn a_directory_with_children_is_not_removed() {
    let device = formatted();
    let volume = mounted(&device);
    volume.create_dir("/full").expect("a directory");
    volume.create_file("/full/keeper.txt").expect("a create");

    assert_eq!(
        volume.remove_path("/full").unwrap_err(),
        abi::Error::Busy,
        "the directory is not empty"
    );
    assert!(volume.lookup("/full/keeper.txt").is_ok(), "the child stays");
}

/// The same name twice is the create's own refusal.
#[test]
fn a_second_create_of_one_name_is_refused() {
    let device = formatted();
    let volume = mounted(&device);
    volume.create_file("/once.txt").expect("the first create");
    assert!(
        matches!(
            volume.create_file("/once.txt"),
            Err(abi::Error::AlreadyExists)
        ),
        "the second create of one name is the create's own refusal"
    );
}

/// Symlinks resolve: a fast symlink to a file, walked through the link.
#[test]
fn a_symlink_resolves_to_its_target() {
    let device = formatted();
    {
        let volume = mounted(&device);
        let node = volume.create_file("/target.txt").expect("a create");
        node.write(0, b"behind the link").expect("a write");
        volume
            .create_symlink("/target.txt", "/link")
            .expect("a link");
        volume.sync().expect("a flush");
    }

    let volume = remounted(&device);
    let node = volume.lookup("/link").expect("the link resolves");
    let mut buffer = [0_u8; 16];
    let read = node.read(0, &mut buffer).expect("a read through the link");
    assert_eq!(&buffer[..read], b"behind the link");
}

/// A device node answers the number it was made with.
#[test]
fn a_device_node_answers_its_number() {
    let device = formatted();
    let volume = mounted(&device);
    volume
        .create_device("/console", 4, 7)
        .expect("a device node");
    let node = volume.lookup("/console").expect("the node");
    assert_eq!(node.device_id().expect("a device number"), (4, 7));
}

/// The journal is real: a formatted volume carries one, and the volume's
/// own check reports it whole.
#[test]
fn a_formatted_volume_carries_a_journal_and_checks_clean() {
    let device = formatted();
    let volume = mounted(&device);
    let report = volume.check_and_repair().expect("a check");
    assert_eq!(report.issues_detected, 0, "a fresh volume has no issues");
}

/// A file grown to a named length reads its extension as zeros, the one
/// direction of `set_len` this driver takes.
#[test]
fn an_extended_file_reads_its_extension_as_zeros() {
    let device = formatted();
    {
        let volume = mounted(&device);
        let node = volume.create_file("/padded.txt").expect("a create");
        node.write(0, b"head").expect("a write");
        node.set_len(100).expect("an extension");
        volume.sync().expect("a flush");
    }

    let volume = remounted(&device);
    let node = volume.lookup("/padded.txt").expect("the file");
    assert_eq!(node.size(), 100);
    let mut buffer = [0_u8; 100];
    let read = node.read(0, &mut buffer).expect("a read");
    assert_eq!(read, 100);
    assert_eq!(&buffer[..4], b"head");
    assert!(
        buffer[4..].iter().all(|b| *b == 0),
        "the extension is zeros"
    );
}

/// A dirty journal replays at open, and the volume it leaves is readable.
///
/// The crash this test simulates is the one the journal exists for: the
/// superblock's dirty flag set, as a crash between a transaction's first
/// write and its commit leaves it, and the mount that follows walks the
/// journal, marks it clean, and answers from the volume.  A replay that
/// refused the volume, or one that left the flag set for the next mount to
/// trip over again, fails here.
#[test]
fn a_dirty_journal_replays_and_the_volume_reads() {
    let device = formatted();
    {
        let volume = mounted(&device);
        let node = volume.create_file("/kept.txt").expect("a create");
        node.write(0, b"kept through the crash").expect("a write");
        volume.sync().expect("a flush");
    }

    // The crash: the journal's superblock goes back to dirty, straight on
    // the device, the way an interrupted transaction leaves it.
    let mut jsb = [0_u8; 512];
    block::BlockDevice::read_blocks(device.as_ref(), 42, &mut jsb).expect("a raw read");
    jsb[0x30..0x34].copy_from_slice(&1u32.to_be_bytes());
    block::BlockDevice::write_blocks(device.as_ref(), 42, &jsb).expect("the dirty flag");

    // The mount replays, and the file the volume held is still there.
    let volume = remounted(&device);
    let node = volume.lookup("/kept.txt").expect("the file, after replay");
    let mut buffer = [0_u8; 32];
    let read = node.read(0, &mut buffer).expect("a read");
    assert_eq!(&buffer[..read], b"kept through the crash");

    // The replay marked the journal clean, so a second mount does not
    // replay again: the flag is the volume's own record, and the third
    // mount reads the same bytes the second one left.
    let again = remounted(&device);
    assert!(
        !again.journal_replayed(),
        "a clean journal is not replayed twice"
    );
}

/// Many small files: the allocator hands out distinct blocks and inodes,
/// and every file reads back its own bytes, the collision the bitmap
/// arithmetic exists to prevent.
#[test]
fn many_files_read_back_their_own_bytes() {
    let device = formatted();
    {
        let volume = mounted(&device);
        for index in 0..12u32 {
            let path = alloc::format!("/file{index}.txt");
            let node = volume.create_file(&path).expect("a create");
            let payload = alloc::format!("contents of file {index}");
            node.write(0, payload.as_bytes()).expect("a write");
        }
        volume.sync().expect("a flush");
    }

    let volume = remounted(&device);
    for index in 0..12u32 {
        let path = alloc::format!("/file{index}.txt");
        let node = volume.lookup(&path).expect("the file");
        let mut buffer = [0_u8; 32];
        let read = node.read(0, &mut buffer).expect("a read");
        let expected = alloc::format!("contents of file {index}");
        assert_eq!(&buffer[..read], expected.as_bytes(), "file {index} moved");
    }
}

/// Two files written a block at a time, turn about, so neither has two blocks
/// that touch: every block is an extent of its own, and the fifth does not fit
/// in the inode.  The tree has to grow, and keep what it already named.
#[test]
fn a_file_of_many_extents_keeps_every_block() {
    const BLOCKS: usize = 100;
    let device = formatted();
    {
        let volume = mounted(&device);
        let one = volume.create_file("/one").expect("a create");
        let two = volume.create_file("/two").expect("a create");
        for index in 0..BLOCKS {
            let at = index as u64 * 1024;
            one.write(at, &[index as u8; 1024]).expect("a write");
            two.write(at, &[!(index as u8); 1024]).expect("a write");
        }
        volume.sync().expect("a flush");
    }
    let volume = remounted(&device);
    for index in 0..BLOCKS {
        for (path, byte) in [("/one", index as u8), ("/two", !(index as u8))] {
            let mut block = [0_u8; 1024];
            let node = volume.lookup(path).expect("the file");
            assert_eq!(node.read(index as u64 * 1024, &mut block), Ok(1024));
            assert!(
                block.iter().all(|b| *b == byte),
                "{path} block {index} moved"
            );
        }
    }
}

/// A block taken back from a removed file holds that file's bytes, and a write
/// into its middle must not show them to the new owner.
#[test]
fn a_reused_block_does_not_show_its_last_owners_bytes() {
    let device = formatted();
    let volume = mounted(&device);
    let old = volume.create_file("/old").expect("a create");
    old.write(0, &[0xAA; 4096]).expect("a write");
    volume.remove_path("/old").expect("a removal");
    let new = volume.create_file("/new").expect("a create");
    new.write(1000, b"tail").expect("a write");
    let mut bytes = [0xFF_u8; 1004];
    assert_eq!(new.read(0, &mut bytes), Ok(1004));
    assert!(bytes[..1000].iter().all(|b| *b == 0), "stale bytes");
}

/// A rename onto the same name is a success that changes nothing.
#[test]
fn a_rename_onto_itself_keeps_the_file() {
    let device = formatted();
    let volume = mounted(&device);
    let node = volume.create_file("/same").expect("a create");
    node.write(0, b"still here").expect("a write");
    volume.rename("/same", "/same").expect("a rename");
    assert_eq!(volume.lookup("/same").expect("the file").size(), 10);
}

/// The driver reads a volume `mke2fs` made, and writes it back.
///
/// Every other test here mounts a fixture `Ext4Volume::make` wrote, so the
/// reader and the writer agree with each other by construction -- the weakness
/// `scripts/check-ntfs-image.sh` names in its own header.  This one takes a
/// volume from `mke2fs`, a name and bytes this driver never wrote, reads them,
/// creates a file of its own, and leaves the image where
/// `scripts/check-ext4-image.sh` hands it to `e2fsck` and to `debugfs`.
///
/// It is driven by that script, which sets the paths and runs no test of its
/// own, so the file it writes is the one the foreign tools read.
#[ignore = "needs a volume mke2fs wrote; scripts/check-ext4-image.sh drives it"]
#[test]
fn a_volume_mke2fs_wrote_is_read_and_written_back() {
    let path = std::env::var("PROTOFIRE_EXT4_IMAGE").expect("the volume path");
    let expected = std::env::var("PROTOFIRE_EXT4_CONTENT").expect("what the host wrote");
    let writing = std::env::var("PROTOFIRE_EXT4_WRITE").expect("what the driver writes");
    let out = std::env::var("PROTOFIRE_EXT4_OUT").expect("where to leave the volume");

    let image = std::fs::read(&path).expect("read the volume");
    let device = MemoryBlockDevice::new("mke2fs", image, false);
    let volume = Ext4Volume::open(device.clone()).expect("open a volume mke2fs wrote");

    // The host's file, byte for byte.  Its name and its bytes are both ones
    // this driver never chose.
    let node = volume.lookup("hello.txt").expect("the host's file");
    let mut bytes = vec![0u8; node.size()];
    assert_eq!(
        node.read(0, &mut bytes).expect("read the host's file"),
        expected.len(),
        "the file is the size the host wrote"
    );
    assert_eq!(bytes, expected.as_bytes(), "the bytes are the host's");

    // Everything the driver writes goes through the same interface a program
    // uses, and a file is created before it is written: ext4's `lookup`
    // answers what is there, and `create_file` is what puts a name there.
    let created = volume
        .create_file("/created.txt")
        .expect("create the file to write");
    assert_eq!(
        created.write(0, writing.as_bytes()).expect("write"),
        writing.len()
    );
    volume.sync().expect("flush what was written to the device");

    // Leave the whole device for the foreign tools.  Read through the
    // interface rather than the file the test opened: what `e2fsck` judges is
    // what reached the device.
    let mut whole = vec![0u8; device.block_count() as usize * device.block_size() as usize];
    for lba in 0..device.block_count() {
        let at = lba as usize * device.block_size() as usize;
        device
            .read_blocks(lba, &mut whole[at..at + device.block_size() as usize])
            .expect("read back");
    }
    std::fs::write(&out, &whole).expect("leave the volume for e2fsck");
}

/// The driver works on a volume carrying modern ext4 features, and leaves
/// one `e2fsck` accepts.
///
/// The volume carries `metadata_csum`, 64-byte group descriptors and
/// directories mapped by extents, none of which this module's own formatter
/// makes, so every fixture above passed while a `mkdir` on such a volume
/// destroyed its parent.  The work is what an ordinary workload does to a
/// volume, sized so that a file outgrows its inode's extents twice, a
/// directory outgrows its block, and the allocator reaches groups `mke2fs`
/// left uninitialised.
///
/// `scripts/check-ext4-image.sh` drives it, and compares what `debugfs` reads
/// with the bytes this leaves beside the volume.
#[ignore = "needs a volume mke2fs wrote; scripts/check-ext4-image.sh drives it"]
#[test]
fn a_volume_with_checksums_and_extents_takes_the_work() {
    let path = std::env::var("PROTOFIRE_EXT4_IMAGE").expect("the volume path");
    let out = std::env::var("PROTOFIRE_EXT4_OUT").expect("where to leave the volume");
    let image = std::fs::read(&path).expect("read the volume");
    let device = MemoryBlockDevice::new("mke2fs", image, false);
    let volume = Ext4Volume::open(device.clone()).expect("open a volume mke2fs wrote");

    // A directory in a directory the host made, removed, made again, moved.
    volume.create_dir("/host/made").expect("mkdir");
    volume.create_dir("/host/made/inner").expect("mkdir");
    volume.create_dir("/host/gone").expect("mkdir");
    volume.remove_path("/host/gone").expect("rmdir");
    volume.create_dir("/elsewhere").expect("mkdir");
    volume
        .rename("/host/made/inner", "/elsewhere/inner")
        .expect("a directory moves");

    // An indexed directory of the host's, and one of this driver's, each grown
    // past a block and thinned again.
    for index in 0..400 {
        for parent in ["/many", "/elsewhere"] {
            let path = alloc::format!("{parent}/a-name-of-some-length-{index}");
            let node = volume.create_file(&path).expect("a create");
            node.write(0, path.as_bytes()).expect("a write");
            if index % 3 == 0 {
                volume.remove_path(&path).expect("a removal");
            }
        }
    }
    let mut found = 0;
    while volume.read_dir("/many", found).is_ok() {
        found += 1;
    }
    assert_eq!(found, 300 + 266, "the host's names and this driver's");

    // Interleaved, so each block is an extent: enough for a second tree level.
    let block = 4096;
    let interleaved = 1500;
    let one = volume.create_file("/one").expect("a create");
    let two = volume.create_file("/two").expect("a create");
    let mut expected = vec![0_u8; interleaved * block];
    for index in 0..interleaved {
        let bytes = &mut expected[index * block..(index + 1) * block];
        bytes.fill((index % 251) as u8 + 1);
        let at = (index * block) as u64;
        assert_eq!(one.write(at, bytes), Ok(block));
        assert_eq!(two.write(at, bytes), Ok(block));
    }
    // Rewritten in place: the same blocks, counted once.
    one.write(10, b"rewritten").expect("a write");
    expected[10..19].copy_from_slice(b"rewritten");
    // Every extent given back.
    volume.remove_path("/two").expect("a removal");

    // Long enough to leave the first groups, with a hole before it.
    let large = volume.create_file("/large").expect("a create");
    let mut large_expected = vec![0_u8; 24 << 20];
    for (index, byte) in large_expected.iter_mut().enumerate().skip(1 << 20) {
        *byte = (index / 4096 % 249) as u8 + 1;
    }
    for at in (1 << 20..large_expected.len()).step_by(1 << 16) {
        let bytes = &large_expected[at..at + (1 << 16)];
        assert_eq!(large.write(at as u64, bytes), Ok(bytes.len()));
    }
    volume
        .create_symlink("/one", "/host/link")
        .expect("a symlink");
    volume.create_device("/host/console", 5, 1).expect("a node");
    volume.sync().expect("flush what was written to the device");

    let mut whole = vec![0u8; device.block_count() as usize * device.block_size() as usize];
    for (lba, bytes) in whole.chunks_mut(device.block_size() as usize).enumerate() {
        device.read_blocks(lba as u64, bytes).expect("read back");
    }
    std::fs::write(&out, &whole).expect("leave the volume for e2fsck");
    std::fs::write(alloc::format!("{out}.one"), &expected).expect("the expected bytes");
    std::fs::write(alloc::format!("{out}.large"), &large_expected).expect("the expected bytes");
}

/// A cached inode never hides a metadata write: a create, a size change and
/// a rename are visible through repeated lookups on one mounted volume.
#[test]
fn a_lookup_sees_metadata_after_a_cached_inode_read() {
    let device = formatted();
    let volume = mounted(&device);
    // Warm the inode cache for the root and the file.
    assert!(volume.lookup("/").is_ok());
    let node = volume.create_file("/cached.txt").expect("a create");
    assert_eq!(node.size(), 0);
    node.write(0, b"12345").expect("a write");
    let again = volume.lookup("/cached.txt").expect("the file again");
    assert_eq!(
        again.size(),
        5,
        "the size update is visible through the cache"
    );

    volume
        .rename("/cached.txt", "/moved.txt")
        .expect("a rename");
    assert!(
        volume.lookup("/cached.txt").is_err(),
        "the old name is gone"
    );
    let moved = volume.lookup("/moved.txt").expect("the moved file");
    assert_eq!(moved.size(), 5);
    volume.sync().expect("a flush");
}

#[test]
fn an_out_of_range_group_index_returns_invalid_argument() {
    let device = formatted();
    let volume = mounted(&device);
    let fs = volume.test_fs();
    let past = fs.sb.block_group_count() as usize;
    assert_eq!(
        fs.block_bitmap(past),
        Err(abi::Error::InvalidArgument),
        "block_bitmap rejects a group index past the descriptor table"
    );
    assert_eq!(
        fs.inode_bitmap(past),
        Err(abi::Error::InvalidArgument),
        "inode_bitmap rejects a group index past the descriptor table"
    );
}
