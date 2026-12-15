//! apps/shell/src/heap.rs
//!
//! The shell's `alloc` heap, grown from its own break with `brk`.
//!
//! ## Why the shell needs one
//!
//! The language state and the hot paths do not allocate, but a sourced
//! script's buffer and anything a future command builds with `Vec` do.  This
//! tree's kernel heap is the kernel's; a ring-3 program that wants `alloc`
//! asks the kernel for pages with `brk`, which is the one memory call the ABI
//! gives it.
//!
//! ## Why a bump allocator
//!
//! The shell is one process with one thread that runs one command at a time,
//! and the sizes here are buffers that live for a command.  A bump pointer
//! over `brk` pages is the whole allocator that needs: no free lists, no
//! merging, no lock.  `dealloc` is a no-op, which is why the heap is for
//! short-lived buffers and not a general allocator; a long interactive
//! session reclaims its frames when the shell exits and not before.

use core::alloc::GlobalAlloc;
use core::alloc::Layout;
use core::cell::UnsafeCell;

use user_abi::sys_brk;

/// The one page size the growth step asks for.
const PAGE_BYTES: usize = 4096;

struct Bump {
    next: usize,
    end: usize,
}

struct HeapCell(UnsafeCell<Bump>);

// SAFETY: the shell has one execution thread and one global allocator; the
// allocation path takes no lock because no second thread can enter it.
unsafe impl Sync for HeapCell {}

static HEAP: HeapCell = HeapCell(UnsafeCell::new(Bump { next: 0, end: 0 }));

/// The allocator installed as the shell's `#[global_allocator]`.
pub struct ShellAllocator;

// SAFETY: `alloc` returns a non-overlapping region inside pages the kernel
// gave this process and aligned to the caller's `Layout`; `dealloc` does
// nothing because the bump pointer never reuses a block and the pages belong
// to the process until it exits.
unsafe impl GlobalAlloc for ShellAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the shell has one thread, and this is the only reference
        // taken to the bump state.
        let heap = unsafe { &mut *HEAP.0.get() };
        if heap.next == 0 {
            let current = sys_brk(0);
            if user_abi::is_error(current) {
                return core::ptr::null_mut();
            }
            heap.next = current;
            heap.end = current;
        }
        let align = layout.align().max(core::mem::size_of::<usize>());
        let Some(aligned) = heap.next.checked_add(align - 1) else {
            return core::ptr::null_mut();
        };
        let start = aligned & !(align - 1);
        let size = layout.size().max(1);
        let Some(end) = start.checked_add(size) else {
            return core::ptr::null_mut();
        };
        if end > heap.end {
            let need = end - heap.end;
            let pages = need.div_ceil(PAGE_BYTES);
            let Some(want) = heap.end.checked_add(pages * PAGE_BYTES) else {
                return core::ptr::null_mut();
            };
            let got = sys_brk(want);
            if user_abi::is_error(got) || got < end {
                return core::ptr::null_mut();
            }
            heap.end = got;
        }
        heap.next = end;
        start as *mut u8
    }

    unsafe fn dealloc(&self, _ptr: *mut u8, _layout: Layout) {}
}

#[global_allocator]
static ALLOCATOR: ShellAllocator = ShellAllocator;
