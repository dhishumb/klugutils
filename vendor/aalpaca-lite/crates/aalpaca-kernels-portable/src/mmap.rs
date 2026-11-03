//! Safe wrapper around `memmap2::Mmap` for read-only file mapping.
//!
//! `memmap2::Mmap::map` is `unsafe` because the kernel will SIGBUS our process
//! if the underlying file is truncated by another process while we're holding
//! the mapping. The accepted mitigation is the "open-and-hold" pattern: the
//! caller opens the file `O_RDONLY` and keeps the file descriptor alive for
//! the lifetime of the mapping, then takes care to map files that aren't
//! mutated by other processes. We bundle the `File` and the `Mmap` together so
//! the `Mmap` cannot outlive the FD, and expose only an immutable `&[u8]` view.

use std::fs::File;
use std::io;
use std::path::Path;

use memmap2::Mmap;

/// A read-only memory map of a file.
///
/// The file is opened by `ReadMmap::open` and kept alive for the lifetime of
/// the mapping. Callers see only a `&[u8]` view, which is sound provided no
/// other process mutates the file.
pub struct ReadMmap {
    mmap: Mmap,
    // Kept alive for the lifetime of the mapping. SIGBUS hazard if the file is
    // truncated or replaced underneath us, but holding the FD is the standard
    // mitigation.
    _file: File,
}

impl ReadMmap {
    /// Open `path` as a read-only memory map.
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        // SAFETY: `_file` is kept alive for the lifetime of `Self`. The
        // `&[u8]` view we expose is immutable. Callers are responsible for
        // not pointing this at files that other processes mutate
        // concurrently — see the module doc.
        let mmap = unsafe { Mmap::map(&file)? };
        Ok(Self { mmap, _file: file })
    }

    pub fn as_slice(&self) -> &[u8] {
        &self.mmap
    }

    pub fn len(&self) -> usize {
        self.mmap.len()
    }

    pub fn is_empty(&self) -> bool {
        self.mmap.is_empty()
    }

    /// Drop this process's resident pages of the mapping
    /// (`madvise(MADV_DONTNEED)`), for a GPU backend that copied the
    /// weights into device memory and no longer reads them here: resident
    /// memory falls to about one copy. The contents do not change — the
    /// mapping is read-only and file-backed, so a later read faults the
    /// page back in from the page cache (or the file).
    #[cfg(unix)]
    pub fn release_resident_pages(&self) -> io::Result<()> {
        // SAFETY: MADV_DONTNEED is "unchecked" in memmap2 because on a
        // private writable mapping it discards modifications. This
        // mapping is `Mmap::map` of a file opened read-only: shared,
        // PROT_READ, never written, so dropping its pages only drops page
        // table entries and every later access re-reads identical bytes
        // from the page cache. No `&[u8]` handed out is invalidated.
        unsafe {
            self.mmap
                .unchecked_advise(memmap2::UncheckedAdvice::DontNeed)
        }
    }

    /// No-op where `madvise` is unavailable.
    #[cfg(not(unix))]
    pub fn release_resident_pages(&self) -> io::Result<()> {
        Ok(())
    }
}

impl AsRef<[u8]> for ReadMmap {
    fn as_ref(&self) -> &[u8] {
        self.as_slice()
    }
}

impl std::ops::Deref for ReadMmap {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        self.as_slice()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Releasing the resident pages leaves the contents as they were: the
    /// next read faults the same bytes back in from the file.
    #[test]
    fn released_pages_read_back_unchanged() {
        let path =
            std::env::temp_dir().join(format!("aalpaca-mmap-release-{}.bin", std::process::id()));
        let data: Vec<u8> = (0..3 * 4096 + 17).map(|i| (i * 31 % 251) as u8).collect();
        std::fs::write(&path, &data).unwrap();
        let m = ReadMmap::open(&path).unwrap();
        assert_eq!(m.as_slice(), &data[..]);
        m.release_resident_pages().unwrap();
        assert_eq!(m.as_slice(), &data[..]);
        drop(m);
        let _ = std::fs::remove_file(&path);
    }
}
