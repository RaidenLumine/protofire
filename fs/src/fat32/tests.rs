//! fs/src/fat32/tests.rs
//!
//! The FAT32 tests, on a host: a writable volume the test's own builder
//! makes on an in-memory device, the boot sector, two FAT tables, and a
//! root directory with its dot entries, and the read and write paths
//! exercised against it through mount, write, flush, and re-open on the
//! same device, which is what a boot does when it finds one.
//!
//! ## The one test that does not use the builder
//!
//! [`a_volume_mkfs_vfat_wrote_is_read_and_written_back`] takes a volume
//! `mkfs.vfat` made, reads a file the host put there and leaves one of its
//! own.  Everything above it mounts [`build_writable_image`], which this
//! driver's own constants describe -- so a reader that agrees with its own
//! fixture would pass all of them on a volume no real tool has ever made.
//! That is the defect the Btrfs judge found the same way, and it is forbidden
//! here by the same argument.  `scripts/check-fat32-image.sh`
//! drives it and hands the result to `mtools`, a reader that shares no code
//! with this driver.

use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;

use block::BlockDevice as _;
use block::MemoryBlockDevice;

use super::types::write_short_entry;
use crate::filesystem::FileSystem as _;
use crate::types::NodeKind;

use super::FatVolume;

const BYTES_PER_SECTOR: usize = 512;
const SECTORS_PER_CLUSTER: u8 = 1;
const RESERVED_SECTORS: u16 = 32;
const NUM_FATS: u8 = 2;
const SECTORS_PER_FAT: u32 = 4;
const TOTAL_SECTORS: u32 = 240;
const ROOT_CLUSTER: u32 = 2;
const ATTR_DIRECTORY: u8 = 0x10;

fn put_u16(img: &mut [u8], off: usize, val: u16) {
    img[off..off + 2].copy_from_slice(&val.to_le_bytes());
}
fn put_u32(img: &mut [u8], off: usize, val: u32) {
    img[off..off + 4].copy_from_slice(&val.to_le_bytes());
}

fn data_start_lba() -> u32 {
    RESERVED_SECTORS as u32 + NUM_FATS as u32 * SECTORS_PER_FAT
}

/// The writable test image: boot sector, two FATs, root directory cluster
/// with its dot entries.
fn build_writable_image() -> Vec<u8> {
    let total = TOTAL_SECTORS as usize * BYTES_PER_SECTOR;
    let mut img = vec![0u8; total];

    let boot = &mut img[..BYTES_PER_SECTOR];
    boot[0..3].copy_from_slice(b"\xEB\x3C\x90");
    boot[3..11].copy_from_slice(b"MSDOS5.0");
    put_u16(boot, 11, BYTES_PER_SECTOR as u16);
    boot[13] = SECTORS_PER_CLUSTER;
    put_u16(boot, 14, RESERVED_SECTORS);
    boot[16] = NUM_FATS;
    put_u16(boot, 17, 0);
    put_u16(boot, 19, 0);
    boot[21] = 0xF8;
    put_u16(boot, 22, 0);
    put_u32(boot, 32, TOTAL_SECTORS);
    put_u32(boot, 36, SECTORS_PER_FAT);
    put_u32(boot, 44, ROOT_CLUSTER);
    put_u16(boot, 48, 1);
    put_u16(boot, 50, 6);
    boot[66] = 0x29;
    put_u32(boot, 67, 0x1234_5678);
    boot[71..82].copy_from_slice(b"TESTVOL    ");
    boot[82..90].copy_from_slice(b"FAT32   ");
    boot[510] = 0x55;
    boot[511] = 0xAA;

    let fat_base = RESERVED_SECTORS as usize * BYTES_PER_SECTOR;
    for fat in 0..NUM_FATS as usize {
        let base = fat_base + fat * SECTORS_PER_FAT as usize * BYTES_PER_SECTOR;
        put_u32(&mut img, base, 0x0FFF_FFF8);
        put_u32(&mut img, base + 4, 0xFFFF_FFFF);
        put_u32(&mut img, base + 8, 0x0FFF_FFFF);
    }

    let root_off = data_start_lba() as usize * BYTES_PER_SECTOR;
    write_short_entry(
        &mut img,
        root_off,
        b".          ",
        ATTR_DIRECTORY,
        ROOT_CLUSTER,
        0,
    );
    write_short_entry(
        &mut img,
        root_off + 32,
        b"..         ",
        ATTR_DIRECTORY,
        ROOT_CLUSTER,
        0,
    );

    img
}

/// A volume, opened on a fresh image.
fn mounted() -> Arc<FatVolume> {
    let device = MemoryBlockDevice::new("fat32-test", build_writable_image(), false);
    FatVolume::open(device).expect("a mounted volume")
}

/// A volume, opened on the device itself: the first mount after a format.
fn mounted_on(device: &Arc<MemoryBlockDevice>) -> Arc<FatVolume> {
    FatVolume::open(device.clone()).expect("a mounted volume")
}

/// A fresh volume opens, and is a directory at its root.
#[test]
fn a_volume_opens_and_its_root_is_a_directory() {
    let volume = mounted();
    assert!(
        volume.name().starts_with("fat32:"),
        "the volume names itself"
    );
    let root = volume.lookup("/").expect("the root");
    assert_eq!(root.kind(), NodeKind::Directory);
}

/// A file created, written, flushed, and read back **after a fresh open on
/// the same device**, the device is the disk, and re-opening it is what a
/// boot does when it finds one.
#[test]
fn a_written_file_is_the_disks_own_bytes_after_a_remount() {
    let device = MemoryBlockDevice::new("fat32-test", build_writable_image(), false);
    {
        let volume = mounted_on(&device);
        let node = volume.create_file("/hello.txt").expect("a create");
        let written = node
            .write(0, b"hello from the fat write path")
            .expect("a write");
        assert_eq!(written, 29);
        volume.sync().expect("a flush");
    }
    let volume = mounted_on(&device);
    let node = volume
        .lookup("/hello.txt")
        .expect("the file, after remount");
    assert_eq!(node.size(), 29);
    let mut buffer = [0_u8; 64];
    let read = node.read(0, &mut buffer).expect("a read");
    assert_eq!(
        &buffer[..read],
        b"hello from the fat write path",
        "the bytes are the disk's"
    );
}

/// A write into a file's middle keeps the bytes around it.
#[test]
fn a_write_in_the_middle_keeps_the_bytes_around_it() {
    let volume = mounted();
    let node = volume.create_file("/middle.txt").expect("a create");
    node.write(0, b"AAABBBCCC").expect("the first write");
    node.write(3, b"xy").expect("the overwrite");
    volume.sync().expect("a flush");

    let mut buffer = [0_u8; 9];
    let read = node.read(0, &mut buffer).expect("a read");
    assert_eq!(
        &buffer[..read],
        b"AAAxyBCCC",
        "only the written bytes moved"
    );
}

/// An offset a caller cannot represent is refused before the write touches
/// the file: no resize, no disk write, no directory entry change.
#[test]
fn a_write_at_u64_max_does_not_change_the_file() {
    use abi::Error;

    let volume = mounted();
    let node = volume.create_file("/overflow.txt").expect("a create");
    node.write(0, b"seed").expect("the first write");

    let result = node.write(u64::MAX, &[7]);
    assert!(matches!(result, Err(Error::InvalidArgument)));
    assert_eq!(node.size(), 4);

    let mut buffer = [0_u8; 8];
    let read = node.read(0, &mut buffer).expect("a read");
    assert_eq!(&buffer[..read], b"seed", "the refused write left no bytes");
}

/// Directories: created, listed, a file made inside one, and the listing
/// answers with the names the volume holds.
#[test]
fn a_directory_holds_what_was_made_in_it() {
    let volume = mounted();
    volume.create_dir("/notes").expect("a directory");
    let file = volume.create_file("/notes/todo.txt").expect("a create");
    file.write(0, b"buy milk").expect("a write");
    volume.sync().expect("a flush");

    let entry = volume.read_dir("/notes", 0).expect("the first entry");
    assert_eq!(entry.name, "todo.txt");
    assert_eq!(entry.kind, NodeKind::File);
    assert_eq!(entry.size, 8);
    assert!(volume.read_dir("/notes", 1).is_err(), "one entry, no more");

    let node = volume.lookup("/notes/todo.txt").expect("the file inside");
    let mut buffer = [0_u8; 8];
    let read = node.read(0, &mut buffer).expect("a read");
    assert_eq!(&buffer[..read], b"buy milk");
}

/// A rename moves the file and its bytes, under the new name.
#[test]
fn a_rename_moves_the_file_and_its_bytes() {
    let volume = mounted();
    let node = volume.create_file("/draft.txt").expect("a create");
    node.write(0, b"final v2").expect("a write");
    volume.rename("/draft.txt", "/sent.txt").expect("a rename");
    volume.sync().expect("a flush");

    assert!(volume.lookup("/draft.txt").is_err(), "the old name is gone");
    let node = volume.lookup("/sent.txt").expect("the new name");
    let mut buffer = [0_u8; 8];
    let read = node.read(0, &mut buffer).expect("a read");
    assert_eq!(&buffer[..read], b"final v2", "the bytes moved with it");
}

/// A removal takes the file and frees its cluster chain: the name answers
/// nothing afterwards, and the freed space is what the next create reuses.
#[test]
fn a_removal_takes_the_file_and_frees_the_chain() {
    let volume = mounted();
    let node = volume.create_file("/gone.txt").expect("a create");
    node.write(0, b"soon forgotten").expect("a write");
    volume.remove_path("/gone.txt").expect("a remove");
    volume.sync().expect("a flush");

    assert!(volume.lookup("/gone.txt").is_err());
    let node = volume.create_file("/reused.txt").expect("the next create");
    node.write(0, b"reused").expect("a write");
}

/// The same name twice is the create's own refusal.
#[test]
fn a_second_create_of_one_name_is_refused() {
    let volume = mounted();
    volume.create_file("/once.txt").expect("the first create");
    assert!(
        matches!(
            volume.create_file("/once.txt"),
            Err(abi::Error::AlreadyExists)
        ),
        "the second create of one name is the create's own refusal"
    );
}

/// A directory that still holds children is not removed.
#[test]
fn a_directory_with_children_is_not_removed() {
    let volume = mounted();
    volume.create_dir("/full").expect("a directory");
    volume.create_file("/full/keeper.txt").expect("a create");

    assert!(
        matches!(volume.remove_path("/full"), Err(abi::Error::Busy)),
        "the directory is not empty"
    );
    assert!(volume.lookup("/full/keeper.txt").is_ok(), "the child stays");
}

/// A truncated file reads nothing past its new end.
#[test]
fn a_truncated_file_reads_nothing_past_its_new_end() {
    let volume = mounted();
    let node = volume.create_file("/cut.txt").expect("a create");
    node.write(0, b"all of this goes").expect("a write");
    node.set_len(4).expect("a truncation");
    volume.sync().expect("a flush");

    assert_eq!(node.size(), 4);
    let mut buffer = [0_u8; 16];
    let read = node.read(0, &mut buffer).expect("a read");
    assert_eq!(&buffer[..read], b"all ", "and nothing past the new end");
}

/// A length a FAT32 entry cannot hold is refused before any allocation.
///
/// Casting `u64::MAX` to `u32` would make it a legal-looking 4 GiB length,
/// and the extend path would try to allocate that many zero bytes first.
/// The file and its on-disk entry must stay as they were.
#[test]
fn a_set_len_past_u32_max_does_not_change_the_file() {
    use abi::Error;

    let volume = mounted();
    let node = volume.create_file("/cut.txt").expect("a create");
    node.write(0, b"seed").expect("a write");

    for huge in [u64::MAX, u32::MAX as u64 + 1] {
        let result = node.set_len(huge);
        assert!(matches!(result, Err(Error::InvalidArgument)));
    }
    assert_eq!(node.size(), 4);

    let mut buffer = [0_u8; 8];
    let read = node.read(0, &mut buffer).expect("a read");
    assert_eq!(
        &buffer[..read],
        b"seed",
        "the refused lengths left no bytes"
    );
}

/// The driver reads a volume `mkfs.vfat` made, and writes it back.
///
/// Every other test here mounts [`build_writable_image`], so the reader and
/// the fixture agree with each other by construction -- the weakness
/// `scripts/check-ntfs-image.sh` names in its own header, and the one the
/// Btrfs judge found, where the parser and the fixture omitted the same field
/// and the suite passed on a driver that could not
/// open a volume `mkfs.btrfs` had ever made.
///
/// So this one takes a volume from `mkfs.vfat`: a boot sector with fields
/// this driver never chose, an FSInfo sector it did not write, and a file
/// whose name and bytes came from the host.  It reads them, creates a file of
/// its own through the same interface a program uses, flushes, and leaves the
/// whole device for `scripts/check-fat32-image.sh` to hand to `mtools`.
///
/// It is driven by that script, which sets the paths and runs no test of its
/// own, so the image this leaves is the one a foreign reader judges.
#[ignore = "needs a volume mkfs.vfat wrote; scripts/check-fat32-image.sh drives it"]
#[test]
fn a_volume_mkfs_vfat_wrote_is_read_and_written_back() {
    let path = std::env::var("PROTOFIRE_FAT32_IMAGE").expect("the volume path");
    let expected = std::env::var("PROTOFIRE_FAT32_CONTENT").expect("what the host wrote");
    let name = std::env::var("PROTOFIRE_FAT32_NAME").expect("the host's file name");
    let writing = std::env::var("PROTOFIRE_FAT32_WRITE").expect("what the driver writes");
    let out = std::env::var("PROTOFIRE_FAT32_OUT").expect("where to leave the volume");

    let image = std::fs::read(&path).expect("read the volume");
    let device = MemoryBlockDevice::new("mkfs-vfat", image, false);
    let volume = FatVolume::open(device.clone()).expect("open a volume mkfs.vfat wrote");

    // The host's file, byte for byte.  Its name and its bytes are both ones
    // this driver never chose, and `name` is 8.3 because that is what
    // `mcopy` writes without a long-name entry of its own.
    let node = volume
        .lookup(&alloc::format!("/{name}"))
        .expect("the host's file");
    let mut bytes = vec![0u8; node.size()];
    assert_eq!(
        node.read(0, &mut bytes).expect("read the host's file"),
        expected.len(),
        "the file is the size the host wrote"
    );
    assert_eq!(bytes, expected.as_bytes(), "the bytes are the host's");

    // Everything the driver writes goes through the same interface a program
    // uses, and a file is created before it is written.
    let created = volume
        .create_file("/created.txt")
        .expect("create the file to write");
    assert_eq!(
        created.write(0, writing.as_bytes()).expect("write"),
        writing.len()
    );
    volume.sync().expect("flush what was written to the device");

    // Leave the whole device for the foreign tools.  Read through the
    // interface rather than the file this test opened: what `mtools` judges is
    // what reached the device.
    let mut whole = vec![0u8; device.block_count() as usize * device.block_size() as usize];
    for lba in 0..device.block_count() {
        let at = lba as usize * device.block_size() as usize;
        device
            .read_blocks(lba, &mut whole[at..at + device.block_size() as usize])
            .expect("read back");
    }
    std::fs::write(&out, &whole).expect("leave the volume for mtools");
}

/// Two long names that share a prefix get two **different** short names.
///
/// FAT's uniqueness rule is over the eleven short bytes, and a generator that
/// appends `~1` to every name that needs one answers the same eleven for
/// every name sharing a prefix.  Measured with
/// `scripts/check-fat32-image.sh` before the fix: `alpha-long-name.txt` and
/// `alpha-long-other.txt` both became `ALPHA-~1TXT`, and `mdir` listed two
/// rows with the same short name.
///
/// **What this test must assert, and what it must not.**  A `lookup` by long
/// name passes either way, because the long-name chain beside each short
/// entry carries the name and a walk reads it: the first version of this test
/// looked the names up and passed against the unfixed generator, which is a
/// test that could not fail.  The property the format requires is that the
/// eleven bytes are distinct, so that is what this reads off the disk.
#[test]
fn two_names_sharing_a_prefix_get_distinct_short_names() {
    let device = MemoryBlockDevice::new("fat32-collide", build_writable_image(), false);
    {
        let volume = mounted_on(&device);
        volume.create_file("/alpha-long-name.txt").expect("first");
        volume.create_file("/alpha-long-other.txt").expect("second");
        volume.sync().expect("a flush");
    }

    let mut root = [0u8; BYTES_PER_SECTOR];
    device
        .read_blocks(data_start_lba() as u64, &mut root)
        .expect("the root");
    let mut short_names = Vec::new();
    for entry in root.as_chunks::<32>().0 {
        if entry[0] == 0x00 || entry[0] == 0xE5 || entry[11] == 0x0F {
            continue;
        }
        short_names.push(entry[0..11].to_vec());
    }
    assert_eq!(
        short_names.len(),
        4,
        "the root's two dot entries and its two files"
    );
    for (index, name) in short_names.iter().enumerate() {
        for other in short_names.iter().skip(index + 1) {
            assert_ne!(
                name,
                other,
                "two entries share the short name {:?}",
                alloc::string::String::from_utf8_lossy(name)
            );
        }
    }

    // And both names are still reachable, which is what the entry set is for.
    let volume = mounted_on(&device);
    for name in ["/alpha-long-name.txt", "/alpha-long-other.txt"] {
        assert!(
            volume.lookup(name).is_ok(),
            "{name} is reachable after a remount"
        );
    }
}

/// A name that already fits 8.3 takes no long-name entry.
///
/// `created.txt` is eight characters and three, which is exactly what an 8.3
/// slot holds.  A generator that appends `~1` to every name with an extension
/// wrote `CREATE~1 TXT` plus a long-name entry beside it, which a foreign
/// reader shows first.  Measured with `scripts/check-fat32-image.sh`: the row
/// read `CREATE~1 TXT ... created.txt`, and after the fix it reads
/// `CREATED  TXT`.
///
/// The assertion is on the directory's raw bytes, because that is what a
/// reader that is not this driver sees: a set of two entries where one would
/// do is invisible through `lookup`, which follows the long name happily.
#[test]
fn a_name_that_fits_83_takes_no_long_name_entry() {
    let device = MemoryBlockDevice::new("fat32-fitting-name", build_writable_image(), false);
    let volume = mounted_on(&device);
    volume.create_file("/created.txt").expect("the file");
    volume.sync().expect("a flush");

    // The root directory's raw bytes, read back through the device: what a
    // reader that is not this driver sees.
    let mut root = [0u8; BYTES_PER_SECTOR];
    let root_lba = data_start_lba() as u64;
    device.read_blocks(root_lba, &mut root).expect("the root");
    let mut long_name_entries = 0;
    let mut found = false;
    for entry in root.as_chunks::<32>().0 {
        if entry[0] == 0x00 {
            break;
        }
        if entry[11] == 0x0F {
            long_name_entries += 1;
        }
        if &entry[0..11] == b"CREATED TXT" {
            found = true;
        }
    }
    assert!(
        found,
        "the short entry spells the name the caller asked for"
    );
    assert_eq!(
        long_name_entries, 0,
        "a name that fits 8.3 needs no long-name entry"
    );
}

#[test]
fn fat12_entry_spanning_a_sector_boundary_reads_both_bytes() {
    let mut image = vec![0u8; 400 * BYTES_PER_SECTOR];
    put_u16(&mut image, 11, BYTES_PER_SECTOR as u16); // bytes_per_sector
    image[13] = 1; // sectors_per_cluster
    put_u16(&mut image, 14, 1); // reserved_sectors
    image[16] = 2; // num_fats
    put_u16(&mut image, 17, 16); // root_dir_entries (1 sector)
    put_u16(&mut image, 19, 400); // total_sectors_16
    put_u16(&mut image, 22, 2); // sectors_per_fat_16
    image[super::types::BPB_FS_TYPE..super::types::BPB_FS_TYPE + 8].copy_from_slice(b"FAT12   ");
    image[510] = 0x55;
    image[511] = 0xAA;

    // Cluster 341 => fat_offset = 341 + 170 = 511 (last byte of FAT sector 0).
    let first_fat_byte = BYTES_PER_SECTOR;
    image[first_fat_byte + BYTES_PER_SECTOR - 1] = 0xAB;
    image[first_fat_byte + BYTES_PER_SECTOR] = 0xCD;
    let device = MemoryBlockDevice::new("fat12-span", image, false);
    let mut fs = super::fs::FatFs::open(device).expect("open fat12");
    // Odd cluster 341 reads `(word >> 4)` where word = 0xCDAB => 0xCDA.
    assert_eq!(fs.read_fat_entry(341).expect("spanning entry"), 0xCDA);
    fs.write_fat_entry(341, 0x567).expect("write spanning");
    assert_eq!(fs.read_fat_entry(341).expect("read back"), 0x567);
}
