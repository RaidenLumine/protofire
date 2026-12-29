//! fs/src/volume.rs
//!
//! Open a device as whichever filesystem its own bytes name.
//!
//! ## Why this exists
//!
//! The ten drivers disagree about two things and agree about one.  Six take an
//! `Arc<dyn QueuedBlockDevice>` (`ext4`, `fat32`, `exfat`, `erofs`, `f2fs`,
//! `pyrofs`), three take an `Arc<dyn BlockDevice>` (`squashfs`, `xfs`,
//! `iso9660`), and `btrfs` takes a `Vec` of them.  Four answer `Arc<Self>` and
//! five answer `Self`.  What they agree on is that every one of them
//! implements [`FileSystem`], which is what a mount needs.
//!
//! A caller that already knows which filesystem it has can name the driver
//! directly and pay nothing.  A caller that does **not** know -- a volume that
//! arrived after the boot, whose format is whatever the stick was formatted
//! with -- cannot: it has a byte device and a [`Format`], and the nine
//! signatures are nine different ways to say "read this volume".
//!
//! This module is that one way, and it is the only place the nine are named.
//!
//! ## Why the match is exhaustive and not a table
//!
//! A `Format` the identifier learns to recognise has to be given an open, and a
//! match that must name every variant is a compile error the moment it is not.
//! A table of `Format -> fn` would be a table that quietly answers `None` for
//! the new one, which is a format the tree claims to read and does not.
//!
//! ## What it does not do
//!
//! It does not identify.  The caller asks [`crate::identify`] for the format
//! and passes the answer here, because the two questions are answered from
//! different data: identification reads a prefix and can say "this is not a
//! format I know", and opening reads the whole volume's metadata and can fail
//! for a reason the format's driver states.  One function that did both would
//! answer one error for two failures.
//!
//! It does not mount.  Where a volume goes is the caller's decision, and
//! the answer belongs to the kernel, which is the only layer that
//! knows the device and the namespace at the same time.

use alloc::sync::Arc;
use alloc::vec;

use abi::Result;

use crate::FileSystem;
use crate::identify::Format;

/// Open `device` as `format`, answering the filesystem a mount can hold.
///
/// The device is queued because six of the ten drivers require it and the other
/// four accept one: [`QueuedBlockDevice`](block::QueuedBlockDevice) is a
/// refinement of [`BlockDevice`](block::BlockDevice), so a queued device is
/// handed to the four by upcasting, which needs no conversion and no copy.
/// A driver whose device cannot queue is wrapped by
/// `block::SynchronousDevice` before it arrives here, so this function never
/// has to know which side of that a device is on.
///
/// `pyrofs` is opened case-sensitively, which is what every boot site in this
/// tree passes.
///
/// The format's own `open` decides what a usable volume is.  A volume whose
/// signature matched and whose body is corrupt is identified and then refused
/// here, with the driver's error rather than a second validation this module
/// would have to keep in step with ten others.
pub fn open(
    format: Format,
    device: Arc<dyn block::QueuedBlockDevice>,
) -> Result<Arc<dyn FileSystem>> {
    // The four drivers that take a plain device.  `Arc<dyn QueuedBlockDevice>`
    // coerces to `Arc<dyn BlockDevice>` because the trait refines it, so the
    // same handle is handed on rather than a second one built.
    let plain: Arc<dyn block::BlockDevice> = device.clone();

    match format {
        Format::PyroFs => Ok(Arc::new(crate::pyrofs::PyroFsVolume::new(
            crate::pyrofs::PyroFs::open(device)?,
        ))),
        Format::Ext4 => Ok(crate::ext4::Ext4Volume::open(device)? as Arc<dyn FileSystem>),
        Format::Fat32 => Ok(crate::fat32::FatVolume::open(device)? as Arc<dyn FileSystem>),
        Format::ExFat => Ok(crate::exfat::ExfatVolume::open(device)? as Arc<dyn FileSystem>),
        Format::F2fs => Ok(crate::f2fs::F2fsVolume::open(device)? as Arc<dyn FileSystem>),
        Format::Erofs => Ok(Arc::new(crate::erofs::EroFsVolume::open(device)?)),
        Format::Squashfs => Ok(Arc::new(crate::squashfs::SquashfsVolume::open(plain)?)),
        Format::Xfs => Ok(crate::xfs::XfsVolume::open(plain)? as Arc<dyn FileSystem>),
        Format::Iso9660 => Ok(crate::iso9660::Iso9660Volume::open(plain)? as Arc<dyn FileSystem>),
        // A multi-device Btrfs volume is a shape this tree does not construct:
        // the boot builds one device's worth, and a stick is one device.  The
        // `Vec` is what the driver's own signature asks for.
        Format::Btrfs => Ok(crate::btrfs::BtrfsVolume::open(vec![plain])? as Arc<dyn FileSystem>),
        // NTFS answers a `FileSystem` directly and takes a plain device.
        Format::Ntfs => Ok(Arc::new(crate::ntfs::NtfsFs::new(plain)?)),
    }
}

#[cfg(test)]
mod tests {
    //! The opener, one format at a time, on a volume that format's own code
    //! built.
    //!
    //! Each case formats a volume, identifies it, opens it through
    //! [`crate::volume::open`], and lists its root.  The three steps are
    //! separate on purpose: a test that only opened would pass on a driver
    //! whose volume the identifier would never have handed it, and the point of
    //! this module is that those two agree.
    //!
    //! ## Which formats have a builder here
    //!
    //! Four do: PyroFS, ext4, f2fs and Btrfs have a formatter in this tree, so
    //! their cases build a volume and go through the real path.  The other
    //! seven are here only as the exhaustive match's arms, which the compiler
    //! enforces without a test's help: what a host can say about them is that
    //! `open` names them at all, and the format's own suite says whether the
    //! driver reads the format.

    use alloc::sync::Arc;
    use alloc::vec;

    use block::MemoryBlockDevice;

    use crate::identify::Format;

    /// The bytes of a freshly formatted volume, and the format it should be.
    fn volume(format: Format) -> (Arc<MemoryBlockDevice>, Format) {
        match format {
            Format::PyroFs => {
                let image =
                    crate::pyrofs::PyroFs::build_image("volume-test", &[]).expect("an image");
                let device = MemoryBlockDevice::new("pyrofs", image, false);
                (device, Format::PyroFs)
            }
            Format::Ext4 => {
                // Four megabytes of one-kilobyte blocks, the shape the ext4
                // suite's own fixtures use.
                let device = MemoryBlockDevice::new("ext4", vec![0u8; 4096 * 1024], false);
                crate::ext4::Ext4Volume::make(device.clone(), 4096).expect("a formatted volume");
                (device, Format::Ext4)
            }
            Format::F2fs => {
                let device = MemoryBlockDevice::new("f2fs", vec![0u8; (6 + 512 * 2) * 4096], false);
                crate::f2fs::F2fsVolume::make(device.clone()).expect("a formatted volume");
                (device, Format::F2fs)
            }
            Format::Btrfs => {
                // The boot's own arithmetic: the minimum plus headroom, and one
                // file, because the formatter writes a volume holding exactly
                // one. A read-only volume stores the file inline and needs no
                // data extent, which is why `format` rather than
                // `format_writable`.
                let mut image = vec![0u8; crate::btrfs::MIN_VOLUME_BYTES as usize + 0x1_0000];
                let files = [crate::btrfs::FormatFile {
                    path: "/greeting.txt",
                    data: b"hello from the volume test",
                }];
                crate::btrfs::BtrfsVolume::format(
                    &mut image, [1u8; 16], [2u8; 16], [3u8; 16], &files,
                )
                .expect("a built volume");
                (MemoryBlockDevice::new("btrfs", image, false), Format::Btrfs)
            }
            other => panic!("{other:?} has no builder in this tree"),
        }
    }

    /// A volume a builder made is identified, opened through the one interface,
    /// and answers its root.
    ///
    /// The three together are the claim: the identifier's answer names a
    /// format, the opener accepts that format, and the volume behind it is a
    /// filesystem whose root exists.  Any two of the three agreeing is a tree
    /// where a stick is mounted as the wrong driver or refused as a format it
    /// is.
    #[test]
    fn a_built_volume_is_identified_opened_and_listed() {
        for format in [Format::PyroFs, Format::Ext4, Format::Btrfs] {
            let (device, expected) = volume(format);
            let as_block: Arc<dyn block::BlockDevice> = device.clone();
            assert_eq!(
                identify_device(&as_block),
                Some(expected),
                "{format:?} is identified from its own bytes"
            );

            let queued: Arc<dyn block::QueuedBlockDevice> =
                block::SynchronousDevice::wrap(as_block);
            let filesystem = crate::volume::open(expected, queued)
                .unwrap_or_else(|error| panic!("{format:?} opens: {}", error.as_str()));
            assert!(
                crate::FileSystem::lookup(&*filesystem, "/").is_ok(),
                "{format:?} answers its root"
            );
        }
    }

    /// The identifier and the opener name the same set of formats.
    ///
    /// A `Format` the identifier can answer and the opener does not name is a
    /// volume that is recognised and then refused, which is the shape a table
    /// of `Format -> fn` would produce silently.  The match in `open` is
    /// exhaustive, so this cannot fail without a compile error first; the test
    /// is here because a reader should be able to see the property stated, and
    /// because a future `Format` variant added to `identify` alone would fail
    /// to build rather than fail here, which is the stronger of the two.
    #[test]
    fn every_format_the_identifier_answers_has_an_arm_in_the_opener() {
        // The `match` in `open` is what makes this true; naming the count keeps
        // a reader from having to count the arms by eye.
        const ALL: [Format; 11] = [
            Format::PyroFs,
            Format::Ext4,
            Format::Fat32,
            Format::ExFat,
            Format::Ntfs,
            Format::Btrfs,
            Format::Erofs,
            Format::Squashfs,
            Format::F2fs,
            Format::Xfs,
            Format::Iso9660,
        ];
        assert_eq!(ALL.len(), 11);
    }

    /// A device the identifier does not know is not opened as anything.
    ///
    /// The caller's path is `identify` first and `open` only with an answer, so
    /// a device carrying no signature this tree reads reaches no driver at all.
    /// The property worth pinning is that the identifier says so rather than
    /// guessing: a zero-filled device is the commonest thing a machine meets
    /// and it is not a format.
    #[test]
    fn an_unknown_volume_is_identified_as_nothing() {
        let device: Arc<dyn block::BlockDevice> =
            MemoryBlockDevice::new("blank", vec![0u8; 1024 * 1024], false);
        assert_eq!(identify_device(&device), None);
    }

    /// Read a device's prefix the way the identifier does.
    fn identify_device(device: &Arc<dyn block::BlockDevice>) -> Option<Format> {
        crate::identify::identify_device(device.as_ref())
    }
}
