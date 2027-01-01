//! `ttycode`: VS Code's workbench inside a terminal, drawn natively.

pub mod assets;
pub mod cli;
pub mod config;
pub mod editor;
pub mod extensions;
pub mod files;
pub mod gfx;
pub mod git;
pub mod import;
pub mod ipc;
pub mod jsonc;
pub mod keys;
pub mod lang;
pub mod lsp;
pub mod paths;
pub mod run;
pub mod serve;
pub mod shortcuts;
pub mod split;
pub mod ssh;
pub mod term;
pub mod text;
pub mod theme;
pub mod watch;
pub mod web;
pub mod workbench;
pub mod zip;

/// Keeps the allocator from holding on to memory that was freed: large blocks go back to the
/// system at once, and threads share their pools rather than each keeping its own.
pub fn frugal_memory() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: only sets parameters of the allocator.
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 2);
        libc::mallopt(libc::M_MMAP_THRESHOLD, 256 << 10);
        libc::mallopt(libc::M_TRIM_THRESHOLD, 512 << 10);
    }
}

/// Gives back what was freed, after something large was let go.
pub fn release_memory() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: walks the allocator's own lists.
    unsafe {
        libc::malloc_trim(0);
    }
}
