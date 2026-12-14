//! fs/src/mount.rs
//!
//! The mount table: which filesystem answers for which path.
//!
//! ## What a mount is
//!
//! A mounted filesystem owns a *prefix* of the path namespace.  `/` is one
//! filesystem's root; `/data` is another's; a path is answered by the
//! filesystem whose prefix is the longest one that matches.  That rule is what
//! makes nested mounts work in the order a reader expects: with a volume at
//! `/` and another at `/data`, the path `/data/file` belongs to the second even
//! though the first would also have answered it.
//!
//! ## Why this is here and not in a filesystem
//!
//! It is the one piece of the namespace that every filesystem shares and none
//! of them owns.  A filesystem answers for paths *relative to its own root*, so
//! `PyroFs` sees `/greeting.txt` whether that file is at `/greeting.txt` or at
//! `/data/greeting.txt`, the table strips the prefix and the filesystem never
//! learns where it was mounted.
//!
//! ## What is not here
//!
//! Security, overlay and the zone layout.  All three are decisions about
//! *this* kernel's policy rather than about what a mount table is: an overlay
//! is two filesystems standing where one was, and a zone is a partition of the
//! boot disk.  They arrive with the code that needs them.

use alloc::collections::BTreeSet;
use alloc::format;
use alloc::string::String;
use alloc::string::ToString;
use alloc::sync::Arc;
use alloc::vec::Vec;

use abi::Error;
use abi::Result;

use crate::DirectoryEntry;
use crate::FileSystem;
use crate::NodeKind;
use crate::path::normalize_path;
use crate::vnode::VNode;

/// One filesystem at one prefix.
struct MountPoint {
    /// Where this filesystem starts answering.
    path: String,
    /// What it calls itself.
    name: String,
    /// The device it was mounted from, for a boot line that names it.
    device: String,
    /// What a caller may do with this mount, whatever the volume beneath it
    /// allows.
    flags: MountFlags,
    fs: Arc<dyn FileSystem>,
}

/// What a mount is, as distinct from what the volume behind it holds.
///
/// ## Why this is here and not in the kernel
///
/// The mount table is the only thing that knows a path belongs to `/system`
/// rather than to `/data`, so the flags have to be reachable from where a
/// lookup resolves.  `kernel` may name `fs` and `fs` may not name `kernel`,
/// which is `scripts/layering.txt`'s rule and the reason these live here.
///
/// The old tree had the same split and the same reason: its
/// `StorageZone::flags` lived in the filesystem crate, its security labels
/// lived in the security crate, and a mount was cut with one while the policy
/// decided the other.
///
/// ## What a flag is not
///
/// A flag is not a permission.  It is a property of the **mount**, which the
/// namespace knows and a volume cannot: whether the machine is running the code
/// on it, whether installing into it is the point of it.  Who may write is the
/// security policy's answer, asked against the caller rather than against the
/// path.  The old tree's `/apps` is the case that shows the difference: it is
/// writable at the mount *because* installing is writing it, and a guest is
/// refused by the zone's descriptor rather than by the flag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MountFlags(u32);

impl MountFlags {
    /// Nothing is claimed about this mount.
    pub const NONE: Self = Self(0);
    /// The machine runs code from here, and nothing writes it.
    ///
    /// This is the `/system` bit, and the argument for it is the old tree's: a
    /// running kernel cannot change the code it is running.  An update replaces
    /// a whole system *volume* rather than a file inside it, which is a write
    /// to a different device on purpose.
    pub const READ_ONLY: Self = Self(1 << 0);
    /// Programs are executed from here.
    ///
    /// Executability is a property of the mount because the loader has to
    /// decide before it reads the header, and a volume cannot answer "may I
    /// hold a program": a PyroFS volume serving ELF bytes and a PyroFS volume
    /// serving notes are the same bytes to the driver.
    pub const EXECUTABLE: Self = Self(1 << 1);
    /// This is a user's own data, and the zone a machine keeps across a
    /// reinstall.
    pub const USER_DATA: Self = Self(1 << 2);

    /// Every flag this tree defines, so a caller that validates does not
    /// invent a mask.
    pub const KNOWN: Self = Self(0b111);

    /// Whether `READ_ONLY` is set.
    pub const fn is_read_only(self) -> bool {
        self.0 & Self::READ_ONLY.0 != 0
    }

    /// Whether `EXECUTABLE` is set.
    pub const fn is_executable(self) -> bool {
        self.0 & Self::EXECUTABLE.0 != 0
    }

    /// Whether `USER_DATA` is set.
    pub const fn is_user_data(self) -> bool {
        self.0 & Self::USER_DATA.0 != 0
    }

    /// The raw bits, for a caller that stores or compares them.
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// These flags together with `other`.
    ///
    /// A `const fn` rather than `BitOr`, because a zone's flags are a `const`
    /// and an operator impl cannot be used in one.  The flags that are
    /// combined are `/system`'s, which is read-only *and* executable and is
    /// one answer rather than a choice between them.
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// The flags these bits name, or `None` for a bit this tree does not
    /// define.
    ///
    /// A caller that passes an unknown bit is a caller asking for a policy this
    /// tree has no opinion about, and answering `NONE` would silently grant
    /// nothing rather than refuse the request.
    pub const fn from_bits(bits: u32) -> Option<Self> {
        if bits & !Self::KNOWN.0 != 0 {
            return None;
        }
        Some(Self(bits))
    }
}

/// What a mount reports about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MountInfo {
    pub path: String,
    pub fs_name: String,
    pub device: String,
    pub flags: MountFlags,
}

/// The namespace: every mounted filesystem, by the prefix it owns.
///
/// The list is behind a lock so that a mount or an unmount takes `&self`.
/// The table is shared through an `Arc` by every resolution path, and a
/// mutation that needed `&mut self` would be one every reader had to give its
/// reference up for: `Mount` would fail whenever another CPU was resolving a
/// path, which is most of the time.  The lock is taken for the mount call and
/// for each resolution, and a resolution's hold is one lookup long.
pub struct MountTable {
    mounts: sync::Mutex<Vec<MountPoint>>,
}

impl MountTable {
    /// An empty namespace.  Every lookup answers `NotFound` until something is
    /// mounted.
    pub fn new() -> Self {
        Self {
            mounts: sync::Mutex::new(Vec::new()),
        }
    }

    /// Mount `fs` at `path`, claiming nothing about it.
    ///
    /// The path is normalised first, so `/data/` and `/data` name the same
    /// mount point and a caller that spelled it either way gets one table
    /// entry rather than two.
    ///
    /// Mounting over an existing mount replaces it, which is what a boot that
    /// tried one volume and then a better one needs.  The replacement is
    /// reported rather than silent: a mount that quietly disappeared is a
    /// volume whose files are gone with nothing to point at.
    ///
    /// A caller with something to claim about the mount -- that it is the
    /// read-only system zone, that programs run from it -- calls
    /// [`mount_with`](Self::mount_with) instead.  This one is the ordinary
    /// case, and it is separate so that the fifty call sites that mount a
    /// scratch volume or a test fixture do not each have to spell `NONE`.
    pub fn mount(
        &self,
        path: &str,
        name: &str,
        device: &str,
        fs: Arc<dyn FileSystem>,
    ) -> Result<bool> {
        self.mount_with(path, name, device, MountFlags::NONE, fs)
    }

    /// Mount `fs` at `path`, claiming `flags` about it.
    ///
    /// The flags are the namespace's statement rather than the volume's: what
    /// the machine means to do with this mount.  See [`MountFlags`] for why
    /// that distinction is the whole point of the type.
    pub fn mount_with(
        &self,
        path: &str,
        name: &str,
        device: &str,
        flags: MountFlags,
        fs: Arc<dyn FileSystem>,
    ) -> Result<bool> {
        let path = normalize_path(path, "/")?;
        let mut mounts = self.mounts.lock();
        let replaced = mounts.iter().any(|mount| mount.path == path);
        mounts.retain(|mount| mount.path != path);
        mounts.push(MountPoint {
            path,
            name: name.to_string(),
            device: device.to_string(),
            flags,
            fs,
        });
        Ok(replaced)
    }

    /// Remove the mount at `path`, and answer whether there was one.
    pub fn unmount(&self, path: &str) -> Result<()> {
        let path = normalize_path(path, "/")?;
        let mut mounts = self.mounts.lock();
        let before = mounts.len();
        mounts.retain(|mount| mount.path != path);
        if mounts.len() == before {
            return Err(Error::NotFound);
        }
        Ok(())
    }

    /// The filesystem that answers for `path`, and the path relative to its
    /// root.
    ///
    /// Longest prefix wins.  The match is on *components*, not on bytes: a
    /// volume at `/data` owns `/data/file` and does not own `/database`, which
    /// a prefix comparison would have claimed.
    pub fn resolve(&self, path: &str) -> Result<(Arc<dyn FileSystem>, String)> {
        let path = normalize_path(path, "/")?;
        let mounts = self.mounts.lock();
        let mount = mounts
            .iter()
            .filter(|mount| owns(&mount.path, &path))
            .max_by_key(|mount| mount.path.len())
            .ok_or(Error::NotFound)?;

        let relative = if mount.path == "/" {
            path
        } else if path.len() == mount.path.len() {
            "/".to_string()
        } else {
            path[mount.path.len()..].to_string()
        };

        Ok((mount.fs.clone(), relative))
    }

    /// Look a path up, answering the node it names.
    pub fn lookup(&self, path: &str) -> Result<Arc<dyn VNode>> {
        let (fs, relative) = self.resolve(path)?;
        fs.lookup(&relative)
    }

    /// Every mount, in the order a boot line should name them.
    pub fn mounts(&self) -> Vec<MountInfo> {
        self.mounts
            .lock()
            .iter()
            .map(|mount| MountInfo {
                path: mount.path.clone(),
                fs_name: mount.name.clone(),
                device: mount.device.clone(),
                flags: mount.flags,
            })
            .collect()
    }

    /// The flags of the mount that answers for `path`.
    ///
    /// A path no mount owns answers `None` rather than `NONE`, because the two
    /// are different statements: "nothing claims this path" and "a mount
    /// claims it and claims nothing about it".  A caller deciding whether a
    /// write is allowed needs the first to be distinguishable from the second.
    pub fn flags_for(&self, path: &str) -> Option<MountFlags> {
        let path = normalize_path(path, "/").ok()?;
        self.mounts
            .lock()
            .iter()
            .filter(|mount| owns(&mount.path, &path))
            .max_by_key(|mount| mount.path.len())
            .map(|mount| mount.flags)
    }

    /// Flush every mounted filesystem to its device, answering how many were
    /// asked.
    ///
    /// What `Sync` is: the explicit half of durability, where a descriptor's
    /// `Fsync` is the per-file half.  Each entry point is the filesystem's own
    /// `sync`, which for a volume with a block cache is "write the dirty blocks
    /// and flush the device" and for the tmpfs is nothing, because its bytes
    /// are the only copy there is.
    ///
    /// A filesystem that refuses does not stop the others: the answer is the
    /// first error, and the count is of the ones that were asked.  Stopping at
    /// the first failure would leave the rest dirty for a reason a caller
    /// cannot see, and "one of them refused" is the fact that matters.
    ///
    /// The answer is a `Result` of the count rather than of `()` because a
    /// caller wants both: whether everything flushed, and how many there were.
    pub fn sync_all(&self) -> abi::Result<usize> {
        let mut asked = 0;
        let mut first_error = None;
        for mount in self.mounts.lock().iter() {
            asked += 1;
            if let Err(error) = mount.fs.sync() {
                first_error.get_or_insert(error);
            }
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(asked),
        }
    }

    /// The `index`-th entry of the directory at `path`, with the mounts under
    /// it merged in.
    ///
    /// ## Why this is the table's and not a filesystem's
    ///
    /// A filesystem answers for paths below its own root, so it cannot know
    /// that something else is mounted at one of its children.  The table is the
    /// only thing that knows both what a directory holds and what is mounted
    /// where, which is why the merge happens here.
    ///
    /// ## What the merge is
    ///
    /// The entries a directory holds, then one directory entry for every mount
    /// whose parent is exactly this path.  A mount's name shadows a real entry
    /// of the same name, so a directory listing can never show a mount and the
    /// thing it covers as two rows.
    ///
    /// Without this, a mounted filesystem is reachable by path and invisible to
    /// a listing: `ls /` on this tree printed the boot volume's two files and
    /// nothing else, while seven more filesystems answered paths below `/`.
    /// The old tree had the same merge (`mount_overlay_entries`) and this is
    /// the shape it had.
    ///
    /// ## Why it is one call and not a cursor
    ///
    /// The ABI's directory read is `(path, index)`, and the caller walks it
    /// from zero until `NotFound`.  Merging per call means the real entries are
    /// read to their end on every index, which is what makes a mount inserted
    /// among them countable: the alternative is a cursor the table would have
    /// to keep per caller, and a caller that abandoned a listing would leave
    /// one behind.
    pub fn read_dir(&self, path: &str, index: usize) -> Result<DirectoryEntry> {
        let path = normalize_path(path, "/")?;
        let mounts = self.mounts.lock();

        // The directory's own entries, with a mount's name shadowing one.
        // The set answers the duplicate test in one comparison per entry;
        // a walk of N entries used to compare each name against all the
        // names already collected.
        let mut names: BTreeSet<String> = BTreeSet::new();
        let mut entries: Vec<DirectoryEntry> = Vec::new();
        let (filesystem, relative) = self.resolve_locked(&mounts, &path)?;
        let mut at = 0;
        // Every index in the ABI starts the walk again, so there is no cursor
        // to keep, and the whole listing is read before it is answered: a
        // directory that named its entries in storage order made `ls` print
        // them in that order, which is not the order a person reads.  The
        // answer is the name order, which is also what the previous tree's
        // `ls` printed.
        loop {
            match filesystem.read_dir(&relative, at) {
                Ok(entry) => {
                    if names.insert(entry.name.clone()) {
                        entries.push(entry);
                    }
                    at += 1;
                }
                // The end of the listing, which is how the ABI says so.
                Err(Error::NotFound) => break,
                // Anything else is the path's own answer and is passed on:
                // a listing of a **file** is `InvalidArgument`, not "the
                // directory ended".  Swallowing it here answered `NotFound`
                // for a path that exists, which is a lie about which of the
                // two the caller got wrong.
                Err(other) => return Err(other),
            }
        }

        // One entry per mount whose parent is exactly here, after the real
        // entries and before the sort, so a mount's name and a directory's
        // own name stand in one order.
        for mount in mounts.iter() {
            let Some(name) = child_name(&path, &mount.path) else {
                continue;
            };
            if !names.insert(name.to_string()) {
                continue;
            }
            entries.push(DirectoryEntry::new(
                NodeKind::Directory,
                0,
                name.to_string(),
            ));
        }

        entries.sort_by(|a, b| a.name.cmp(&b.name));
        entries.into_iter().nth(index).ok_or(Error::NotFound)
    }

    /// The filesystem that answers for `path`, in a table the caller already
    /// holds.
    ///
    /// `resolve` takes the lock itself; a listing that must not release it
    /// between reading the directory and adding the mounts uses this instead,
    /// so a mount arriving mid-listing cannot make the two halves disagree.
    fn resolve_locked(
        &self,
        mounts: &[MountPoint],
        path: &str,
    ) -> Result<(Arc<dyn FileSystem>, String)> {
        let mount = mounts
            .iter()
            .filter(|mount| owns(&mount.path, path))
            .max_by_key(|mount| mount.path.len())
            .ok_or(Error::NotFound)?;
        let relative = if mount.path == "/" {
            path.to_string()
        } else if path.len() == mount.path.len() {
            "/".to_string()
        } else {
            path[mount.path.len()..].to_string()
        };
        Ok((mount.fs.clone(), relative))
    }

    /// Write back every mounted filesystem's **aged** dirty blocks, answering
    /// how many blocks went out.
    ///
    /// The automatic half of durability, where [`Self::sync_all`] is the
    /// explicit half.  A volume with a block cache answers with
    /// [`FileSystem::flush_aged`], which writes the blocks whose age has
    /// passed the caller's threshold and leaves the rest; a volume with no
    /// cache, and the tmpfs, answer zero because their default is zero.
    ///
    /// The count is the **blocks**, not the filesystems, because the question
    /// a caller asks is "did anything reach the device" and a count of mounts
    /// would answer it yes for a namespace of empty caches.  A refusal is
    /// reported as the first error and does not stop the others, the same rule
    /// `sync_all` keeps and for the same reason.
    pub fn flush_aged_all(&self, age_ticks: u64) -> abi::Result<usize> {
        let mut flushed = 0;
        let mut first_error = None;
        for mount in self.mounts.lock().iter() {
            match mount.fs.flush_aged(age_ticks) {
                Ok(count) => flushed += count,
                Err(error) => {
                    first_error.get_or_insert(error);
                }
            }
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(flushed),
        }
    }

    /// How many filesystems are mounted.
    pub fn len(&self) -> usize {
        self.mounts.lock().len()
    }

    /// Whether nothing is mounted.
    pub fn is_empty(&self) -> bool {
        self.mounts.lock().is_empty()
    }

    /// The lowest `<prefix>/<n>` this namespace has no mount at.
    ///
    /// A device that appeared after the boot has to be given somewhere to
    /// stand, and the number has to be chosen from what is already mounted:
    /// mounting at a path another volume holds would replace it, which
    /// `mount` does deliberately for a boot that tries one volume and then a
    /// better one, and which is the wrong answer for a second stick.
    ///
    /// It is the **lowest** free number rather than the highest plus one, so a
    /// stick unplugged and plugged back in takes the same name it had.  A
    /// count that only ever grows is a namespace where a machine left running
    /// overnight accumulates `/media/47` for the fourth stick it has seen.
    ///
    /// The prefix is normalised, so `/media/` and `/media` are one prefix.
    pub fn free_mount_point(&self, prefix: &str) -> Result<String> {
        let prefix = normalize_path(prefix, "/")?;
        let mounts = self.mounts.lock();
        for number in 0.. {
            let candidate = format!("{prefix}/{number}");
            if !mounts.iter().any(|mount| mount.path == candidate) {
                return Ok(candidate);
            }
        }
        // The loop is bounded by the number of mounts: each iteration names a
        // distinct path and the table is finite.  An unreachable arm is still
        // one the compiler makes a caller handle.
        Err(Error::OutOfMemory)
    }
}

impl Default for MountTable {
    fn default() -> Self {
        Self::new()
    }
}

/// Whether a mount at `prefix` owns a path.
///
/// A component boundary, not a byte prefix: `/data` owns `/data` and
/// `/data/file`, and does not own `/database`.  The distinction is the whole
/// reason this is a function rather than a `starts_with`.
/// The name `mount_path` appears under, when its parent is exactly `parent`.
///
/// `Some("data")` for `("/", "/data")`, and `Some("svc")` for `("/proc",
/// "/proc/svc")`.  `None` when the mount is not a direct child: `/data/x` is
/// reached through `/data` and must not appear in `/`'s listing, which is what
/// keeps a two-level mount from showing up twice.
fn child_name<'a>(parent: &str, mount_path: &'a str) -> Option<&'a str> {
    if mount_path == parent || mount_path == "/" {
        return None;
    }
    let rest = if parent == "/" {
        mount_path.strip_prefix('/')?
    } else {
        mount_path.strip_prefix(parent)?.strip_prefix('/')?
    };
    // A direct child has no separator left; one that does is a grandchild and
    // belongs to a listing further down.
    if rest.is_empty() || rest.contains('/') {
        return None;
    }
    Some(rest)
}

fn owns(prefix: &str, path: &str) -> bool {
    if prefix == "/" {
        return true;
    }
    if !path.starts_with(prefix) {
        return false;
    }
    matches!(path.as_bytes().get(prefix.len()), None | Some(b'/'))
}

/// A one-line summary of the namespace, for a boot that has to say what it
/// mounted.
///
/// A `String` rather than a write to the console: this crate does not own one,
/// and a caller that has a console formats this where it is convenient.
pub fn describe(table: &MountTable) -> String {
    let mounts = table.mounts();
    if mounts.is_empty() {
        return "nothing mounted".to_string();
    }
    let mut text = String::new();
    for (index, mount) in mounts.iter().enumerate() {
        if index > 0 {
            text.push_str(", ");
        }
        text.push_str(&format!(
            "{} on {} ({})",
            mount.fs_name, mount.path, mount.device
        ));
    }
    text
}

#[cfg(test)]
mod tests {
    //! The tests for this module.
    //!
    //! The mount table: the longest prefix a path resolves against, and the
    //! mounts that overlap.
    //!
    //! Extracted from the module so that a reader following the mechanism does
    //! not have to scroll past every case it has to satisfy; see
    //! `docs/fmts/testing.md` §1.

    use crate::StaticFileSystem;
    use crate::mount::MountTable;
    use crate::mount::owns;
    use crate::types::NodeKind;
    use abi::Error;
    use alloc::string::ToString;
    use alloc::sync::Arc;
    use alloc::vec;
    use alloc::vec::Vec;
    use core::sync::atomic::AtomicUsize;
    use core::sync::atomic::Ordering as AtomicOrdering;

    /// A volume holding one file, and a root the file hangs under.
    ///
    /// The root is explicit because `read_dir` answers `InvalidArgument` for a
    /// path that is not a directory node, and a volume built from its files
    /// alone has no node at `/`.  A test volume without one lists nothing,
    /// which is a property of the fixture rather than of the merge under test.
    fn volume(name: &'static str, file: &'static str) -> Arc<StaticFileSystem> {
        Arc::new(StaticFileSystem::with_entries(
            name,
            &[
                ("/", NodeKind::Directory, b""),
                (file, NodeKind::File, b"contents"),
            ],
        ))
    }

    /// A listing of a directory carries its real entries and its mounts.
    ///
    /// The two halves are both needed: a directory with no mount under it lists
    /// what it holds, and a directory that only exists because something is
    /// mounted at it lists that something.  A listing that had one without the
    /// other is the state this tree was in -- `ls /` showed the boot volume's
    /// files and none of the seven filesystems mounted below it.
    #[test]
    fn a_listing_carries_its_entries_and_its_mounts() {
        let table = MountTable::new();
        table
            .mount("/", "root-fs", "root-dev", volume("root-fs", "/root.txt"))
            .unwrap();
        table
            .mount(
                "/data",
                "data-fs",
                "data-dev",
                volume("data-fs", "/note.txt"),
            )
            .unwrap();
        table
            .mount(
                "/proc",
                "proc-fs",
                "proc-dev",
                volume("proc-fs", "/version"),
            )
            .unwrap();

        let mut names = Vec::new();
        let mut index = 0;
        while let Ok(entry) = table.read_dir("/", index) {
            names.push(entry.name.clone());
            index += 1;
        }
        assert!(names.contains(&"root.txt".to_string()), "{names:?}");
        assert!(names.contains(&"data".to_string()), "{names:?}");
        assert!(names.contains(&"proc".to_string()), "{names:?}");
        assert_eq!(names.len(), 3, "nothing else is invented: {names:?}");
    }

    /// A mount shows up as a directory, whatever it holds.
    #[test]
    fn a_mount_lists_as_a_directory() {
        let table = MountTable::new();
        table
            .mount("/", "root-fs", "root-dev", volume("root-fs", "/root.txt"))
            .unwrap();
        table
            .mount(
                "/data",
                "data-fs",
                "data-dev",
                volume("data-fs", "/note.txt"),
            )
            .unwrap();

        let mut index = 0;
        let mut found = None;
        while let Ok(entry) = table.read_dir("/", index) {
            if entry.name == "data" {
                found = Some(entry);
                break;
            }
            index += 1;
        }
        let entry = found.expect("the mount is listed");
        assert_eq!(entry.kind, NodeKind::Directory);
    }

    /// A mount's name shadows a real entry of the same name.
    ///
    /// One row, not two: a listing that showed both would be a directory with
    /// two things called `data`, and a caller reading the list cannot tell
    /// which one a path would reach.
    #[test]
    fn a_mount_shadows_an_entry_of_the_same_name() {
        let table = MountTable::new();
        table
            .mount("/", "root-fs", "root-dev", volume("root-fs", "/data"))
            .unwrap();
        table
            .mount(
                "/data",
                "data-fs",
                "data-dev",
                volume("data-fs", "/note.txt"),
            )
            .unwrap();

        let mut names = Vec::new();
        let mut index = 0;
        while let Ok(entry) = table.read_dir("/", index) {
            names.push(entry.name.clone());
            index += 1;
        }
        assert_eq!(names, vec!["data".to_string()], "{names:?}");
    }

    /// A grandchild mount is not in its grandparent's listing.
    ///
    /// `/proc/svc` belongs to the listing of `/proc`.  A merge that took every
    /// mount whose prefix matched would put `svc` in `/` as well, which is a
    /// directory that does not exist there.
    #[test]
    fn a_grandchild_mount_is_listed_one_level_down() {
        let table = MountTable::new();
        table
            .mount("/", "root-fs", "root-dev", volume("root-fs", "/root.txt"))
            .unwrap();
        table
            .mount(
                "/proc",
                "proc-fs",
                "proc-dev",
                volume("proc-fs", "/version"),
            )
            .unwrap();
        table
            .mount("/proc/svc", "svc-fs", "svc-dev", volume("svc-fs", "/state"))
            .unwrap();

        let mut root = Vec::new();
        let mut index = 0;
        while let Ok(entry) = table.read_dir("/", index) {
            root.push(entry.name.clone());
            index += 1;
        }
        assert!(!root.contains(&"svc".to_string()), "{root:?}");

        let mut proc = Vec::new();
        let mut index = 0;
        while let Ok(entry) = table.read_dir("/proc", index) {
            proc.push(entry.name.clone());
            index += 1;
        }
        assert!(proc.contains(&"svc".to_string()), "{proc:?}");
    }

    /// Listing a path that names a **file** is `InvalidArgument`, not
    /// `NotFound`.
    ///
    /// The two answers are different facts: `NotFound` says no such path, and
    /// `InvalidArgument` says this path is not a directory.  A merge that read
    /// "the listing ended" from any error turned the second into the first.
    #[test]
    fn listing_a_file_is_invalid_argument() {
        let table = MountTable::new();
        table
            .mount("/", "root-fs", "root-dev", volume("root-fs", "/file.txt"))
            .unwrap();
        assert_eq!(
            table.read_dir("/file.txt", 0).unwrap_err(),
            Error::InvalidArgument
        );
    }

    /// A path nothing answers for is still `NotFound`.
    ///
    /// The other half of the pair above: a resolver that answered
    /// `InvalidArgument` for everything would pass that test and be wrong here.
    #[test]
    fn listing_an_unmounted_path_is_not_found() {
        let table = MountTable::new();
        table
            .mount("/", "root-fs", "root-dev", volume("root-fs", "/file.txt"))
            .unwrap();
        assert_eq!(table.read_dir("/nowhere", 0).unwrap_err(), Error::NotFound);
    }

    /// Walking the listing past its last entry answers `NotFound`, which is how
    /// a caller knows to stop.
    #[test]
    fn a_listing_ends_with_not_found() {
        let table = MountTable::new();
        table
            .mount("/", "root-fs", "root-dev", volume("root-fs", "/only.txt"))
            .unwrap();
        assert!(table.read_dir("/", 0).is_ok());
        assert_eq!(table.read_dir("/", 1).unwrap_err(), Error::NotFound);
        assert_eq!(table.read_dir("/", 99).unwrap_err(), Error::NotFound);
    }

    /// A mount owns paths below it, and the root owns everything.
    ///
    /// The component boundary is the point: `/data` owns `/data/file` and does
    /// not own `/database`, which a byte-prefix comparison would have claimed,
    /// /// and claiming it means a file in one volume is answered by another.
    #[test]
    fn a_mount_owns_paths_below_it_and_not_its_siblings() {
        assert!(owns("/", "/anything"));
        assert!(owns("/data", "/data"));
        assert!(owns("/data", "/data/file"));
        assert!(!owns("/data", "/database"));
        assert!(!owns("/data", "/"));
        assert!(!owns("/data", "/dat"));
    }

    /// A path is answered by the filesystem whose prefix is longest.
    ///
    /// This is what makes a nested mount work: `/data/file` belongs to the
    /// volume at `/data` even though the root volume would also have answered.
    #[test]
    fn the_longest_prefix_wins() {
        let table = MountTable::new();
        table
            .mount("/", "root-fs", "root-dev", volume("root-fs", "/root.txt"))
            .expect("mount root");
        table
            .mount(
                "/data",
                "data-fs",
                "data-dev",
                volume("data-fs", "/file.txt"),
            )
            .expect("mount data");

        let (fs, relative) = table.resolve("/data/file.txt").expect("resolve");
        assert_eq!(fs.name(), "data-fs");
        assert_eq!(relative, "/file.txt");

        let (fs, relative) = table.resolve("/root.txt").expect("resolve");
        assert_eq!(fs.name(), "root-fs");
        assert_eq!(relative, "/root.txt");
    }

    /// The mount point itself resolves to the mounted filesystem's root.
    #[test]
    fn the_mount_point_resolves_to_its_own_root() {
        let table = MountTable::new();
        table
            .mount(
                "/data",
                "data-fs",
                "data-dev",
                volume("data-fs", "/file.txt"),
            )
            .expect("mount");
        let (_, relative) = table.resolve("/data").expect("resolve");
        assert_eq!(relative, "/");
    }

    /// A lookup through the table reaches the file the volume holds.
    ///
    /// The end-to-end shape: a path names a mount, the mount names a
    /// filesystem, and the filesystem answers a path relative to its own root,
    /// /// which it never learns.
    #[test]
    fn a_lookup_reaches_the_file_the_volume_holds() {
        let table = MountTable::new();
        table
            .mount(
                "/data",
                "data-fs",
                "data-dev",
                volume("data-fs", "/file.txt"),
            )
            .expect("mount");

        let node = table.lookup("/data/file.txt").expect("lookup");
        assert_eq!(node.name(), "file.txt");
        assert_eq!(node.size(), 8);
    }

    /// Any path with nothing mounted at or above it answers `NotFound`.
    #[test]
    fn an_unmounted_path_is_not_found() {
        let table = MountTable::new();
        assert_eq!(table.resolve("/anything").err(), Some(abi::Error::NotFound));
    }

    /// A second mount at one path replaces the first, and says so.
    #[test]
    fn mounting_twice_replaces_and_reports_it() {
        let table = MountTable::new();
        assert!(
            !table
                .mount("/", "first", "dev-a", volume("first", "/a.txt"))
                .expect("first"),
            "the first mount replaced nothing"
        );
        assert!(
            table
                .mount("/", "second", "dev-b", volume("second", "/b.txt"))
                .expect("second"),
            "the second mount replaced the first, and says so"
        );
        assert_eq!(table.len(), 1);
        assert_eq!(table.mounts()[0].fs_name, "second");
    }

    /// A path with a trailing slash names the same mount as one without.
    ///
    /// The normalization is what keeps a table with one entry out of having
    /// two, and it is why `mount` normalizes before it compares.
    #[test]
    fn a_trailing_slash_names_the_same_mount() {
        let table = MountTable::new();
        table
            .mount(
                "/data/",
                "data-fs",
                "data-dev",
                volume("data-fs", "/file.txt"),
            )
            .expect("mount");
        assert_eq!(table.len(), 1);
        assert!(table.resolve("/data/file.txt").is_ok());
    }

    /// Unmounting a path that has no mount answers `NotFound` rather than
    /// succeeding at nothing.
    #[test]
    fn unmounting_nothing_is_not_found() {
        let table = MountTable::new();
        assert_eq!(table.unmount("/nothing").err(), Some(abi::Error::NotFound));
    }

    /// The description names every mount, and a caller with a console prints
    /// it without the crate owning one.
    #[test]
    fn the_description_names_the_namespace() {
        let table = MountTable::new();
        assert_eq!(crate::mount::describe(&table), "nothing mounted");
        table
            .mount("/", "root-fs", "root-dev", volume("root-fs", "/a.txt"))
            .expect("mount");
        table
            .mount("/data", "data-fs", "data-dev", volume("data-fs", "/b.txt"))
            .expect("mount");
        let text = crate::mount::describe(&table);
        assert!(text.contains("root-fs on / (root-dev)"));
        assert!(text.contains("data-fs on /data (data-dev)"));
    }

    /// `to_string` on a mount path is the path, so a caller can name one.
    #[test]
    fn a_mount_info_path_is_the_normalized_one() {
        let table = MountTable::new();
        table
            .mount("/data/./sub", "fs", "dev", volume("fs", "/x"))
            .expect("mount");
        assert_eq!(table.mounts()[0].path.to_string(), "/data/sub");
    }

    /// A filesystem whose aged write-back reports a count it is told, and
    /// which counts how many times it was asked.
    ///
    /// The point of the tests is the **table's** arithmetic -- the sum, the
    /// first error, and the rule that one refusal does not stop the others --
    /// so the filesystem is a counter and an ask-count and nothing else.  The
    /// ask-count is what makes "did not stop" testable: asserting only the
    /// error would pass on an implementation that broke out of the loop.
    struct AgedFs {
        flushed: usize,
        refuses: bool,
        asked: AtomicUsize,
    }

    impl crate::FileSystem for AgedFs {
        fn name(&self) -> &str {
            "aged"
        }
        fn lookup(&self, _path: &str) -> abi::Result<Arc<dyn crate::VNode>> {
            Err(Error::NotFound)
        }
        fn read_dir(&self, _path: &str, _index: usize) -> abi::Result<crate::DirectoryEntry> {
            Err(Error::NotFound)
        }
        fn rename(&self, _old: &str, _new: &str) -> abi::Result<()> {
            Err(Error::PermissionDenied)
        }
        fn create_file(&self, _path: &str) -> abi::Result<Arc<dyn crate::VNode>> {
            Err(Error::PermissionDenied)
        }
        fn create_dir(&self, _path: &str) -> abi::Result<()> {
            Err(Error::PermissionDenied)
        }
        fn remove_path(&self, _path: &str) -> abi::Result<()> {
            Err(Error::PermissionDenied)
        }
        fn flush_aged(&self, _age_ticks: u64) -> abi::Result<usize> {
            self.asked.fetch_add(1, AtomicOrdering::Relaxed);
            if self.refuses {
                Err(Error::DeviceError)
            } else {
                Ok(self.flushed)
            }
        }
    }

    #[test]
    fn the_aged_flush_sums_every_mounts_blocks() {
        let table = MountTable::new();
        table
            .mount(
                "/a",
                "aged",
                "one",
                Arc::new(AgedFs {
                    flushed: 3,
                    refuses: false,
                    asked: AtomicUsize::new(0),
                }),
            )
            .expect("mount");
        table
            .mount(
                "/b",
                "aged",
                "two",
                Arc::new(AgedFs {
                    flushed: 4,
                    refuses: false,
                    asked: AtomicUsize::new(0),
                }),
            )
            .expect("mount");
        // A mount that answers zero adds nothing, which is the shape a
        // cacheless volume has.
        table
            .mount(
                "/c",
                "aged",
                "three",
                Arc::new(AgedFs {
                    flushed: 0,
                    refuses: false,
                    asked: AtomicUsize::new(0),
                }),
            )
            .expect("mount");

        assert_eq!(table.flush_aged_all(600).expect("sum"), 7);
    }

    #[test]
    fn a_refusing_mount_does_not_stop_the_others() {
        let table = MountTable::new();
        let refusing = Arc::new(AgedFs {
            flushed: 3,
            refuses: true,
            asked: AtomicUsize::new(0),
        });
        let answering = Arc::new(AgedFs {
            flushed: 4,
            refuses: false,
            asked: AtomicUsize::new(0),
        });
        table
            .mount("/a", "aged", "one", refusing.clone())
            .expect("mount");
        table
            .mount("/b", "aged", "two", answering.clone())
            .expect("mount");

        assert_eq!(table.flush_aged_all(600).err(), Some(Error::DeviceError));
        // Both were asked.  Measured: adding a `break` to the error arm left
        // the error assertion passing, because the first mount is the one that
        // refuses and the error is the same either way -- the ask-count is
        // what tells a refusal that stopped the sweep from one that did not.
        assert_eq!(
            refusing.asked.load(AtomicOrdering::Relaxed),
            1,
            "the refusing mount was asked"
        );
        assert_eq!(
            answering.asked.load(AtomicOrdering::Relaxed),
            1,
            "and the mount after it was asked too, which is the rule"
        );
    }

    #[test]
    fn an_empty_namespace_flushes_nothing() {
        let table = MountTable::new();
        assert_eq!(table.flush_aged_all(600).expect("nothing to do"), 0);
    }

    /// The lowest free mount point is chosen, and a freed one is reused.
    ///
    /// The number has to come from what is already mounted, because mounting
    /// over a path another volume holds replaces it: `mount` does that
    /// deliberately for a boot that tries one volume and then a better one,
    /// and it is the wrong answer for a second stick.
    ///
    /// Reuse is the property that makes the choice stable.  A count that only
    /// ever grew would answer `/media/47` for the fourth stick a machine left
    /// running overnight had seen, and a stick unplugged and plugged back in
    /// would take a different name than it had.
    #[test]
    fn the_lowest_free_mount_point_is_chosen_and_reused() {
        let table = MountTable::new();
        table
            .mount("/", "root-fs", "root-dev", volume("root-fs", "/root.txt"))
            .unwrap();
        assert_eq!(table.free_mount_point("/media").unwrap(), "/media/0");

        table
            .mount("/media/0", "one", "first", volume("one", "/a.txt"))
            .unwrap();
        assert_eq!(table.free_mount_point("/media").unwrap(), "/media/1");

        table
            .mount("/media/1", "two", "second", volume("two", "/b.txt"))
            .unwrap();
        assert_eq!(table.free_mount_point("/media").unwrap(), "/media/2");

        // The middle one leaves, and its name is the next answer.
        table.unmount("/media/1").unwrap();
        assert_eq!(
            table.free_mount_point("/media").unwrap(),
            "/media/1",
            "a freed mount point is taken before a new number"
        );
    }

    /// A prefix spelled two ways names one prefix.
    ///
    /// `MountTable::mount` normalises the path it is given, so a caller that
    /// asked with a trailing slash would otherwise be answered a candidate
    /// that the table considers distinct from the path it is already mounted
    /// at.
    #[test]
    fn a_mount_point_prefix_is_normalised() {
        let table = MountTable::new();
        table
            .mount("/media/0", "one", "first", volume("one", "/a.txt"))
            .unwrap();
        assert_eq!(table.free_mount_point("/media/").unwrap(), "/media/1");
    }
}
