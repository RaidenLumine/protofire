//! fs/src/squashfs/volume.rs
//!
//! The SquashFS driver: LZ4 and ZSTD decompression, and an in-place write.
//!
//! ## Supported features
//!
//! - Superblock parsing and validation
//! - Compressed metadata block reading (LZ4, ZSTD)
//! - Inode table caching
//! - Directory traversal
//! - File data reading with compression support (LZ4, ZSTD)
//! - Fragment table support
//! - Extended attributes from the xattr ID table and value stream, for the
//!   user, trusted and security namespaces the format names
//!
//! ## Limitations
//!
//! - The write path is one in-place write into an uncompressed single-block
//!   file; a compressed block, a multi-block file, a growth and every metadata
//!   mutation answer [`Error::PermissionDenied`].
//! - Unknown xattr namespaces are skipped rather than guessed, and reading one
//!   attribute by name is still the VNode default's `Unsupported`.
//! - No XZ compression support.

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use super::fs;
use crate::filesystem::FileSystem as VfsFileSystem;
use crate::profiler::FsProfilerSnapshot;
use crate::types::DirectoryEntry;
use crate::types::Metadata;
use crate::types::NodeKind;
use crate::types::SecurityDescriptor;
use crate::types::SecurityDescriptorMutationSupport;
use crate::types::VolumeCheckReport;
use crate::types::XattrEntry;
use crate::vnode::VNode;
use abi::Error;
use abi::Result;
use block::BlockDevice;

use super::fs::inode_at;
use super::types::Inode;
use super::types::SQUASHFS_MAGIC;
use super::types::Superblock;

// SquashfsVolume

pub struct SquashfsVolume {
    device: Arc<dyn BlockDevice>,
    sb: Superblock,
    inodes: Vec<u8>, // decompressed inode table
}

impl SquashfsVolume {
    pub fn open(device: Arc<dyn BlockDevice>) -> Result<Self> {
        let sb = fs::read_superblock(&device)?;
        let inodes = fs::load_inode_table(&device, &sb)?;

        // The root's reference names a position in the decompressed table:
        // the high bits the uncompressed metadata block, the low 16 the
        // offset within it.  A root past the table is a volume no lookup
        // can walk.
        let root = sb.inode_position(sb.root_inode);
        if root >= inodes.len() {
            return Err(Error::InvalidArgument);
        }

        Ok(Self { device, sb, inodes })
    }

    /// The root inode's position in the decompressed table.
    fn root_position(&self) -> usize {
        self.sb.inode_position(self.sb.root_inode)
    }

    /// Resolve a clean path to a position in the inode table.
    fn resolve(&self, clean_path: &str) -> Result<usize> {
        if clean_path.is_empty() || clean_path == "/" {
            return Ok(self.root_position());
        }

        let segments: Vec<&str> = clean_path
            .strip_prefix('/')
            .unwrap_or(clean_path)
            .split('/')
            .filter(|s| !s.is_empty())
            .collect();

        let mut current_off = self.root_position();

        for name in &segments {
            let (inode, _) = inode_at(&self.inodes, &self.sb, current_off)?;
            let dir_inode = match &inode {
                Inode::Directory(d) => d,
                _ => return Err(Error::NotFound),
            };
            let entries = fs::read_dir_entries(&self.device, &self.sb, dir_inode)?;
            let found = entries
                .iter()
                .find(|e| e.name == *name)
                .ok_or(Error::NotFound)?;
            current_off = found.inode_offset as usize;
        }

        Ok(current_off)
    }
}

impl VfsFileSystem for SquashfsVolume {
    fn name(&self) -> &str {
        "squashfs"
    }

    fn lookup(&self, path: &str) -> Result<Arc<dyn VNode>> {
        let clean = clean_path(path);
        let inode_off = self.resolve(&clean)?;
        let (inode, _) = inode_at(&self.inodes, &self.sb, inode_off)?;

        let (kind, size, xattr) = match &inode {
            Inode::Directory(d) => (NodeKind::Directory, 0usize, d.xattr),
            Inode::File(f) => (NodeKind::File, f.file_size as usize, f.xattr),
            Inode::Symlink(s) => (NodeKind::Symlink, 0usize, s.xattr),
        };

        Ok(Arc::new(SquashfsVNode {
            name: extract_name(&clean),
            kind,
            size,
            xattr,
            inode_offset: inode_off as u32,
            device: self.device.clone(),
            sb: self.sb.clone(),
            inodes: self.inodes.clone(),
        }))
    }

    fn stat(&self, path: &str) -> Result<Metadata> {
        self.lookup(path)?.metadata()
    }

    fn read_dir(&self, path: &str, index: usize) -> Result<DirectoryEntry> {
        let clean = clean_path(path);
        let inode_off = self.resolve(&clean)?;
        let (inode, _) = inode_at(&self.inodes, &self.sb, inode_off)?;
        let dir_inode = match &inode {
            Inode::Directory(d) => d,
            _ => return Err(Error::InvalidArgument),
        };
        let entries = fs::read_dir_entries(&self.device, &self.sb, dir_inode)?;
        let entry = entries.get(index).ok_or(Error::NotFound)?;

        let (child_inode, _) = inode_at(&self.inodes, &self.sb, entry.inode_offset as usize)?;

        let (kind, size) = match &child_inode {
            Inode::Directory(_) => (NodeKind::Directory, 0usize),
            Inode::File(f) => (NodeKind::File, f.file_size as usize),
            Inode::Symlink(_) => (NodeKind::Symlink, 0usize),
        };

        Ok(DirectoryEntry {
            kind,
            size,
            name: entry.name.clone(),
            security: SecurityDescriptor {
                owner_uid: 0,
                owner_gid: 0,
                mode: 0o555,
            },
        })
    }

    fn rename(&self, _o: &str, _n: &str) -> Result<()> {
        Err(Error::PermissionDenied)
    }
    fn create_file(&self, _p: &str) -> Result<Arc<dyn VNode>> {
        Err(Error::PermissionDenied)
    }
    fn create_dir(&self, _p: &str) -> Result<()> {
        Err(Error::PermissionDenied)
    }
    fn create_symlink(&self, _t: &str, _p: &str) -> Result<Arc<dyn VNode>> {
        Err(Error::PermissionDenied)
    }
    fn create_device(&self, _p: &str, _m: u32, _n: u32) -> Result<Arc<dyn VNode>> {
        Err(Error::PermissionDenied)
    }
    fn remove_path(&self, _p: &str) -> Result<()> {
        Err(Error::PermissionDenied)
    }
    fn security_descriptor_mutation_support(&self) -> SecurityDescriptorMutationSupport {
        SecurityDescriptorMutationSupport::LayoutDerivedOnly
    }
    fn update_security_descriptor(&self, _path: &str, _security: SecurityDescriptor) -> Result<()> {
        Err(Error::PermissionDenied)
    }
    fn check_and_repair(&self) -> Result<VolumeCheckReport> {
        let mut issues = 0usize;

        if self.sb.magic != SQUASHFS_MAGIC {
            issues += 1;
        }

        if self.sb.block_size == 0 {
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
    fn fs_profiler_snapshot(&self) -> FsProfilerSnapshot {
        FsProfilerSnapshot::default()
    }

    fn list_xattrs(&self, path: &str) -> Result<Vec<XattrEntry>> {
        self.lookup(path)?.list_xattrs()
    }
}

// SquashfsVNode

struct SquashfsVNode {
    name: String,
    kind: NodeKind,
    size: usize,
    xattr: Option<u32>,
    inode_offset: u32,
    device: Arc<dyn BlockDevice>,
    sb: Superblock,
    inodes: Vec<u8>,
}

impl VNode for SquashfsVNode {
    fn name(&self) -> &str {
        &self.name
    }
    fn kind(&self) -> NodeKind {
        self.kind
    }
    fn size(&self) -> usize {
        self.size
    }

    fn metadata(&self) -> Result<Metadata> {
        Ok(Metadata {
            kind: self.kind,
            size: self.size,
            security: SecurityDescriptor {
                owner_uid: 0,
                owner_gid: 0,
                mode: 0o555,
            },
            created: 0,
            modified: 0,
            accessed: 0,
        })
    }

    fn read(&self, offset: u64, buffer: &mut [u8]) -> Result<usize> {
        if self.kind != NodeKind::File {
            return Err(Error::InvalidArgument);
        }
        let (inode, _) = inode_at(&self.inodes, &self.sb, self.inode_offset as usize)?;
        match &inode {
            Inode::File(f) => fs::read_file(&self.device, &self.sb, f, offset, buffer),
            _ => Err(Error::InvalidArgument),
        }
    }

    fn write(&self, offset: u64, buffer: &[u8]) -> Result<usize> {
        // The one operation: an in-place write into the single
        // uncompressed block the file already has.  Every other shape is
        // refused by the function this calls, with the reason.
        let (inode, _) = inode_at(&self.inodes, &self.sb, self.inode_offset as usize)?;
        match &inode {
            Inode::File(f) => fs::write_file_in_place(&self.device, &self.sb, f, offset, buffer),
            _ => Err(Error::InvalidArgument),
        }
    }

    fn set_len(&self, _l: u64) -> Result<()> {
        // A length change would leave the block's tail stale, or need the
        // block rewritten at a new length and every later offset moved.
        // Refuse it for that reason.
        Err(Error::PermissionDenied)
    }

    fn readlink(&self) -> Result<Vec<u8>> {
        let (inode, _) = inode_at(&self.inodes, &self.sb, self.inode_offset as usize)?;
        match &inode {
            Inode::Symlink(s) => Ok(s.target.clone()),
            _ => Err(Error::InvalidArgument),
        }
    }

    fn sync(&self) -> Result<()> {
        Ok(())
    }
    fn sync_data(&self) -> Result<()> {
        Ok(())
    }

    fn list_xattrs(&self) -> Result<Vec<XattrEntry>> {
        // A basic inode has no ID to follow, and a volume with no xattr
        // table has nothing to answer even when the inode is extended.
        match self.xattr {
            Some(id) => fs::read_xattrs(&self.device, &self.sb, id),
            None => Ok(Vec::new()),
        }
    }
}

// Helpers

fn clean_path(path: &str) -> String {
    if path.is_empty() || path == "/" {
        return "/".into();
    }
    let mut out = String::with_capacity(path.len());
    for seg in path.split('/').filter(|s| !s.is_empty()) {
        out.push('/');
        out.push_str(seg);
    }
    if out.is_empty() {
        out.push('/');
    }
    out
}

fn extract_name(path: &str) -> String {
    let clean = clean_path(path);
    if clean == "/" {
        return "/".into();
    }
    clean
        .rsplit('/')
        .find(|s| !s.is_empty())
        .unwrap_or("/")
        .into()
}
