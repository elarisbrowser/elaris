// SPDX-License-Identifier: GPL-3.0-only

//! Memory for the key that seals saved passwords in this process: a page of its own, kept out of
//! core dumps on Linux and locked out of swap where the system allows. Without such a page the
//! key stays on the heap, as sealing's own fallback does.

/// Has saved passwords sealed under a key in protected memory. Calling it again does nothing.
pub(crate) fn seal_with_protected_key() {
    static DONE: std::sync::Once = std::sync::Once::new();
    DONE.call_once(|| {
        if let Some(memory) = key_page() {
            elaris::passwords::sealed::use_key_memory(memory);
        }
    });
}

/// A private anonymous page for the key, never freed.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn key_page() -> Option<&'static mut [u8; 32]> {
    // SAFETY: sysconf has no memory-safety preconditions.
    let size = usize::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) })
        .ok()
        .filter(|&size| size >= 32)?;
    // SAFETY: an anonymous private mapping at an address the system picks touches no existing
    // memory.
    let page = unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            size,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE | libc::MAP_ANON,
            -1,
            0,
        )
    };
    if page == libc::MAP_FAILED {
        return None;
    }
    // A dump that would hold the key would hold everything it seals, so without the exclusion the
    // page is no better than the heap; locking is best effort, as the limit is often small.
    #[cfg(target_os = "linux")]
    {
        // SAFETY: `page` is the whole mapping made above.
        if unsafe { libc::madvise(page, size, libc::MADV_DONTDUMP) } != 0 {
            // SAFETY: as above; the mapping isn't used after this.
            unsafe { libc::munmap(page, size) };
            return None;
        }
    }
    // SAFETY: `page` is the whole mapping made above.
    unsafe { libc::mlock(page, size) };
    // SAFETY: the mapping is readable, writable, page-aligned and at least 32 bytes, lives for the
    // rest of the process and is referenced from nowhere else.
    Some(unsafe { &mut *page.cast::<[u8; 32]>() })
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn key_page() -> Option<&'static mut [u8; 32]> {
    None
}
