// SPDX-License-Identifier: GPL-3.0-only

//! What the compiler calls of antt, as functions that C could call. `rattle shims` writes them.

#[path = "antt.shims"]
mod shims;

use mimalloc::MiMalloc;
use std::alloc::{GlobalAlloc, Layout};

/// mimalloc, but for its `realloc`. On macOS that reads a null pointer if it is the first of mimalloc's
/// functions that a thread calls, as of version 0.1.52.
struct Allocator;

// SAFETY: each call is passed on, and mimalloc takes back a block without its size.
unsafe impl GlobalAlloc for Allocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        unsafe { MiMalloc.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        unsafe { MiMalloc.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        unsafe { MiMalloc.dealloc(block, layout) }
    }

    unsafe fn realloc(&self, block: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        // A block stays where it is if that wastes at most half of it, as mimalloc has it.
        if size <= layout.size() && size >= layout.size() / 2 {
            return block;
        }
        unsafe {
            let moved = MiMalloc.alloc(Layout::from_size_align_unchecked(size, layout.align()));
            if !moved.is_null() {
                std::ptr::copy_nonoverlapping(block, moved, size.min(layout.size()));
                MiMalloc.dealloc(block, layout);
            }
            moved
        }
    }
}

#[global_allocator]
static ALLOCATOR: Allocator = Allocator;
