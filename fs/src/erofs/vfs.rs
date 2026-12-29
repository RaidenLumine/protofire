//! fs/src/erofs/vfs.rs
//!
//! EROFS VFS glue: mounting, lookup, reading directories.
//! VFS integration: [`EroFsVolume`] wrapper, [`FileSystem`] trait impl,
//! [`EroVNode`] implementation.

use alloc::format;
use alloc::string::String;
use alloc::string::ToString;
use alloc::sync::Arc;

use crate::block_cache::CacheStats;
use abi::Error;
use abi::Result;
use sync::Mutex;

use crate::filesystem::FileSystem as VfsFileSystem;
use crate::types::DirectoryEntry;
use crate::types::Metadata;
use crate::types::NodeKind;
use crate::types::ROOT_GROUP_ID;
use crate::types::ROOT_OWNER_ID;
use crate::types::SecurityDescriptor;
use crate::types::SecurityDescriptorMutationSupport;
use crate::types::VolumeCheckReport;
use crate::vnode::VNode;

use super::fs::EroFs;
use super::types::*;

// EroFsVolume

/// A mounted EROFS volume that implements [`VfsFileSystem`].
///
/// Created via [`EroFsVolume::open`], then registered with the kernel's
/// VFS and mounted at a path.
pub struct EroFsVolume {
    name: String,
    fs: Arc<EroFs>,
}

impl EroFsVolume {
    /// Open an EROFS volume from the given block device.
    ///
    /// Reads and validates the superblock.  Returns an error if the
    /// superblock magic does not match or the feature set is
    /// unsupported.
    pub fn open(device: Arc<dyn block::QueuedBlockDevice>) -> Result<Self> {
        let vol_name = device.name().rsplit(':').next().unwrap_or(device.name());
        let name = format!("erofs:{}", vol_name);
        let fs = Arc::new(EroFs::open(device)?);
        Ok(Self { name, fs })
    }
}

// VfsFileSystem implementation

impl VfsFileSystem for EroFsVolume {
    fn name(&self) -> &str {
        &self.name
    }

    fn cache_stats(&self) -> CacheStats {
        self.fs.cache.stats()
    }

    fn lookup(&self, path: &str) -> Result<Arc<dyn VNode>> {
        let (nid, inode) = self.fs.walk_path(path)?;
        let name = path
            .rsplit_once('/')
            .map(|(_, leaf)| {
                if leaf.is_empty() {
                    self.fs.sb().volume_name_string()
                } else {
                    leaf.to_string()
                }
            })
            .unwrap_or_else(|| self.fs.sb().volume_name_string());
        Ok(Arc::new(EroVNode {
            name,
            nid,
            inode: Mutex::new(inode),
            fs: self.fs.clone(),
        }))
    }

    fn stat(&self, path: &str) -> Result<Metadata> {
        let (_nid, inode) = self.fs.walk_path(path)?;
        Ok(metadata_from_inode(&inode))
    }

    fn read_dir(&self, path: &str, index: usize) -> Result<DirectoryEntry> {
        let (dir_nid, dir_inode) = self.fs.walk_path(path)?;
        let kind = erofs_mode_to_kind(dir_inode.mode());
        if kind != NodeKind::Directory {
            return Err(Error::InvalidArgument);
        }

        let entries = self.fs.read_dir_entries(dir_nid)?;
        let entry = entries.get(index).ok_or(Error::NotFound)?;
        let child_nid = entry.nid as u32;

        // Try to read the child inode for size information.
        let child_kind = erofs_ft_to_kind(entry.file_type);
        let child_size = match self.fs.read_inode(child_nid) {
            Ok(child_inode) => child_inode.i_size as usize,
            Err(_) => 0,
        };

        Ok(DirectoryEntry::new(
            child_kind,
            child_size,
            entry.name.clone(),
        ))
    }

    // Mutating operations, all return PermissionDenied

    fn rename(&self, _old_path: &str, _new_path: &str) -> Result<()> {
        // A rename rewrites two directories' entry lists and needs a name
        // area to grow in the destination.  The scope is a directory
        // whose entries already fit; a rename that could reuse a vacated
        // entry is a later change.
        Err(Error::PermissionDenied)
    }

    fn create_file(&self, path: &str) -> Result<Arc<dyn VNode>> {
        let (dir_nid, name) = split_parent(&self.fs, path)?;
        let nid = self.fs.append_dir_entry(
            dir_nid,
            &name,
            EROFS_FT_REG_FILE,
            crate::types::NodeKind::File,
        )?;
        let inode = self.fs.read_inode(nid)?;
        Ok(Arc::new(EroVNode {
            name,
            nid,
            inode: sync::Mutex::new(inode),
            fs: Arc::clone(&self.fs),
        }))
    }

    fn create_dir(&self, path: &str) -> Result<()> {
        // A directory is an entry and an inode, and its own entry list starts
        // empty: this writes the entry, and a directory a later create
        // fills is a block the appended entry gets when it needs one.
        let (dir_nid, name) = split_parent(&self.fs, path)?;
        self.fs.append_dir_entry(
            dir_nid,
            &name,
            EROFS_FT_DIR,
            crate::types::NodeKind::Directory,
        )?;
        Ok(())
    }

    fn remove_path(&self, _path: &str) -> Result<()> {
        // The entry would go and the blocks would not: EROFS has no free-block
        // map, so a removal leaks by construction.  The design accepts that as
        // the format's price, and this answers the reason rather than
        // performing half of it.
        Err(Error::PermissionDenied)
    }

    fn security_descriptor_mutation_support(&self) -> SecurityDescriptorMutationSupport {
        SecurityDescriptorMutationSupport::LayoutDerivedOnly
    }

    fn check_and_repair(&self) -> Result<VolumeCheckReport> {
        let mut issues = 0usize;

        if self.fs.sb().magic != EROFS_MAGIC {
            issues += 1;
        }

        if self.fs.sb().block_size() == 0 {
            issues += 1;
        }

        if self.lookup("/").is_err() {
            issues += 1;
        }

        Ok(VolumeCheckReport {
            issues_detected: issues,
            ..Default::default()
        })
    }
}

// VNode implementation

struct EroVNode {
    name: String,
    nid: u32,
    inode: Mutex<ErofsInodeCompact>,
    fs: Arc<EroFs>,
}

impl VNode for EroVNode {
    fn name(&self) -> &str {
        &self.name
    }

    fn kind(&self) -> NodeKind {
        // Re-read from disk to avoid stale cached data.
        self.fs
            .read_inode(self.nid)
            .map(|inode| erofs_mode_to_kind(inode.mode()))
            .unwrap_or_else(|_| erofs_mode_to_kind(self.inode.lock().mode()))
    }

    fn size(&self) -> usize {
        self.fs
            .read_inode(self.nid)
            .map(|inode| inode.i_size as usize)
            .unwrap_or_else(|_| self.inode.lock().i_size as usize)
    }

    fn metadata(&self) -> Result<Metadata> {
        let inode = self.fs.read_inode(self.nid)?;
        Ok(metadata_from_inode(&inode))
    }

    fn read(&self, offset: u64, buffer: &mut [u8]) -> Result<usize> {
        self.fs.read_file_data(self.nid, offset, buffer)
    }

    fn write(&self, offset: u64, buffer: &[u8]) -> Result<usize> {
        self.fs.write_file_data(self.nid, offset, buffer)
    }

    fn set_len(&self, length: u64) -> Result<()> {
        // A length change inside the file's blocks rewrites only `i_size`, and
        // a growth to a length the four pointers cannot reach is refused by
        // the same rule `write_file_data` states.
        let mut inode = self.fs.read_inode(self.nid)?;
        let blocks_needed = (length as usize).div_ceil(self.fs.block_size());
        if blocks_needed > crate::erofs::fs::EroFs::MAX_DIRECT_BLOCKS {
            return Err(Error::PermissionDenied);
        }
        for slot in inode.direct_block_count()..blocks_needed {
            if inode.direct_block(slot).is_none() {
                return Err(Error::NoSpace);
            }
        }
        inode.i_size = length.min(u32::MAX as u64) as u32;
        self.fs.write_inode(self.nid, &inode)
    }

    fn sync(&self) -> Result<()> {
        // Read-only volume, nothing to sync.
        Ok(())
    }

    fn sync_data(&self) -> Result<()> {
        Ok(())
    }

    fn readlink(&self) -> Result<alloc::vec::Vec<u8>> {
        self.fs.read_symlink_target(self.nid)
    }
}

// Helpers

fn metadata_from_inode(inode: &ErofsInodeCompact) -> Metadata {
    let kind = erofs_mode_to_kind(inode.mode());
    let size = inode.i_size as usize;
    let perm = inode.perm();
    // EROFS compact inodes don't store UID/GID directly, default to
    // root:root with the mode from i_format.
    Metadata::new(kind, size).with_security(SecurityDescriptor::new(
        ROOT_OWNER_ID,
        ROOT_GROUP_ID,
        perm,
    ))
}

impl ErofsSuperblock {
    /// Return the volume name as a String, truncating at the first NUL
    /// byte or using the full 16 bytes.
    fn volume_name_string(&self) -> String {
        let end = self
            .volume_name
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(self.volume_name.len());
        String::from_utf8_lossy(&self.volume_name[..end]).to_string()
    }
}

/// Split a creation path into the directory's NID and the new name.
///
/// The parent must exist and be a directory, which is the same walk the read
/// path does; a path with no name, or one whose parent is a file, is
/// `InvalidArgument` rather than a create somewhere else.
fn split_parent(fs: &EroFs, path: &str) -> Result<(u32, String)> {
    let trimmed = path.trim_end_matches('/');
    let Some((parent, name)) = trimmed.rsplit_once('/') else {
        return Err(Error::InvalidArgument);
    };
    if name.is_empty() || name.contains('/') {
        return Err(Error::InvalidArgument);
    }
    let parent = if parent.is_empty() { "/" } else { parent };
    // The parent has to resolve and be a directory: a create whose parent is a
    // file is a name nothing could ever hold.
    let (nid, inode) = fs.walk_path(parent)?;
    if erofs_mode_to_kind(inode.mode()) != NodeKind::Directory {
        return Err(Error::InvalidArgument);
    }
    Ok((nid, String::from(name)))
}
