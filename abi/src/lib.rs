//! abi/src/lib.rs
//!
//! The one description of everything the kernel and a program both have to
//! agree on.
//!
//! ## The rule this crate exists to hold
//!
//! `abi` names `core` and nothing else.  Not `alloc`, not `kernel`, not any
//! crate beside it.  A type that lives here is one both sides compile against,
//! so a dependency of this crate is a dependency every program inherits, and a
//! program is not a kernel, which is what makes the rule load-bearing rather
//! than tidy.
//!
//! ## Why there is no mirror
//!
//! A payload is compiled separately and cannot `use` the kernel's crate, so a
//! tree whose ABI lives in the kernel has to carry it twice: one copy for the
//! kernel and one for the user side, kept identical below the header by a
//! census script with a baseline of recorded differences.  A crate both sides
//! depend on removes the reason.  There is one definition, and the script that
//! compared two of them is not needed.
//!
//! The cost is that everything in here must be `no_std` and allocation-free.
//! That is not a hardship for a wire format, a syscall argument is a word,
//! and where it would be, the type does not belong in this crate.

#![no_std]

pub mod boot;
pub mod epoll;
pub mod error;
pub mod exception;
pub mod fs;
pub mod futex;
pub mod identity;
pub mod introspect;
pub mod memory;
pub mod network;
pub mod number;
pub mod power;
pub mod process;
pub mod syscall;
pub mod system;
pub mod time;

pub use boot::BootInfo;
pub use boot::DeviceTreeSummary;
pub use boot::Loader;
pub use error::Error;
pub use error::Result;
pub use number::ALL;
pub use number::SyscallNumber;
pub use power::CpuFreqDriver;
pub use system::AbiInfo;
pub use system::SystemInfo;
pub use time::TimeRecord;

/// The `e_machine` a program image for this build's machine must carry.
///
/// The three numbers are the ELF specification's, and this crate is where a
/// fact both sides have to agree on belongs: the kernel's loader compares an
/// image's `e_machine` against this number, and a program that builds or
/// inspects an ELF -- `init` builds hostile images to prove the loader refuses
/// them -- needs the same number to build one its own loader would otherwise
/// accept.  One definition is what keeps the two from drifting.
///
/// The gates are here rather than in `arch/` because `arch` is the layer a
/// *kernel* build reaches and a program the arch layer does not link cannot.
/// The kernel's own copy is `arch::ELF_MACHINE`, and the two agreeing is what a
/// boot proves: an image built with a number this does not name is refused
/// `built for another machine` before any segment is mapped.
pub const ELF_MACHINE: u16 = {
    #[cfg(target_arch = "x86_64")]
    {
        62
    }
    #[cfg(target_arch = "aarch64")]
    {
        183
    }
    #[cfg(target_arch = "riscv64")]
    {
        243
    }
};
