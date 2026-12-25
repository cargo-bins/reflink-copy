#![allow(dead_code)]

use std::{
    fs::{File, Metadata, copy, remove_file},
    io,
    path::Path,
};

use crate::ReflinkOutcome;

#[cfg(unix)]
use std::os::unix::{
    fs::MetadataExt,
    io::{AsFd, AsRawFd, BorrowedFd, RawFd},
};

/// Sets how to open a newly created file, for the `OpenOptions` of both `std` and `cap_std`.
macro_rules! create_new_options {
    ($options:expr) => {
        $options
            // Windows denies `FSCTL_SET_INTEGRITY_INFORMATION` on a handle that cannot read.
            .read(cfg!(windows))
            .write(true)
            // pass O_EXCL to mimic macos behaviour
            .create_new(true)
    };
}

/// A newly created file, removed on drop unless
/// [`AutoRemovedFile::persist_with_same_permission_as`] is called.
#[derive(Debug)]
pub(super) struct AutoRemovedFile<'a> {
    // Option<File> uses File's niche, so this is zero cost
    inner: Option<File>,
    path: &'a Path,
    /// The directory `path` is relative to.
    #[cfg(all(feature = "cap-std", any(unix, windows)))]
    dir: Option<&'a cap_std::fs::Dir>,
}

impl<'a> AutoRemovedFile<'a> {
    pub fn create_new(path: &'a Path) -> io::Result<Self> {
        let inner = create_new_options!(File::options()).open(path)?;

        Ok(Self {
            inner: Some(inner),
            path,
            #[cfg(all(feature = "cap-std", any(unix, windows)))]
            dir: None,
        })
    }

    /// Like [`AutoRemovedFile::create_new`], with `path` bounded by `dir`.
    #[cfg(all(feature = "cap-std", any(unix, windows)))]
    pub fn create_new_in(dir: &'a cap_std::fs::Dir, path: &'a Path) -> io::Result<Self> {
        let inner = dir
            .open_with(path, create_new_options!(cap_std::fs::OpenOptions::new()))?
            .into_std();

        Ok(Self {
            inner: Some(inner),
            path,
            dir: Some(dir),
        })
    }

    #[cfg(unix)]
    pub fn as_raw_fd(&self) -> RawFd {
        self.as_inner_file().as_raw_fd()
    }

    /// Keep the file, giving it the same permissions as the file with `metadata`.
    pub fn persist_with_same_permission_as(mut self, metadata: &Metadata) -> io::Result<()> {
        self.as_inner_file()
            .set_permissions(metadata.permissions())?;
        self.inner = None;
        Ok(())
    }

    /// Keep the file, replacing it with a copy of the source, whose path is `from`.
    ///
    /// Unlike a plain [`copy`] this does not overwrite any other file, since the path is
    /// already taken by this one.
    ///
    /// Only for files from [`AutoRemovedFile::create_new`], [`copy`] can't be bounded by a
    /// `Dir`.
    pub fn persist_copy_of(mut self, from: &Path) -> io::Result<ReflinkOutcome> {
        #[cfg(all(feature = "cap-std", any(unix, windows)))]
        debug_assert!(self.dir.is_none());

        // Close it first, an opened file may not be writable by others on windows.
        self.inner = None;
        copy(from, self.path)
            .map(ReflinkOutcome::Copied)
            .inspect_err(|_| self.remove())
    }

    pub fn as_inner_file(&self) -> &File {
        self.inner.as_ref().unwrap()
    }
}

#[cfg(unix)]
impl AsFd for AutoRemovedFile<'_> {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.as_inner_file().as_fd()
    }
}

impl Drop for AutoRemovedFile<'_> {
    fn drop(&mut self) {
        // Close it first, an opened file may not be removable on windows.
        if self.inner.take().is_some() {
            self.remove();
        }
    }
}

impl AutoRemovedFile<'_> {
    fn remove(&self) {
        #[cfg(all(feature = "cap-std", any(unix, windows)))]
        let res = match self.dir {
            Some(dir) => dir.remove_file(self.path),
            None => remove_file(self.path),
        };
        #[cfg(not(all(feature = "cap-std", any(unix, windows))))]
        let res = remove_file(self.path);

        if let Err(_err) = res {
            #[cfg(feature = "tracing")]
            tracing::warn!(
                ?_err,
                "Failed to remove dest file {} on cleanup",
                self.path.display(),
            );
        }
    }
}

/// [`copy`] into a new file: fails if `to` exists.
pub(super) fn copy_to_new(from: &Path, to: &Path) -> io::Result<ReflinkOutcome> {
    // Fail before creating `to` if `from` doesn't exist: both may be the same path.
    File::open(from)?;
    AutoRemovedFile::create_new(to)?.persist_copy_of(from)
}

/// Whether `a` and `b` are the same file, e.g. through a hard link.
///
/// This can also be true for different files, since some file systems, such as
/// bcachefs with snapshots, don't have unique inode numbers.
pub(super) fn is_same_file(a: &File, b: &File) -> io::Result<bool> {
    #[cfg(unix)]
    fn file_id(file: &File) -> io::Result<(u64, u64)> {
        file.metadata().map(|m| (m.dev(), m.ino()))
    }
    #[cfg(windows)]
    use super::windows_impl::file_id;
    #[cfg(not(any(unix, windows)))]
    fn file_id(_: &File) -> io::Result<u64> {
        Err(io::ErrorKind::Unsupported.into())
    }

    Ok(file_id(a)? == file_id(b)?)
}

/// Converts the return value of a libc function into [`io::Result`].
#[cfg(unix)]
pub(super) fn cvt(ret: std::os::raw::c_int) -> io::Result<()> {
    if ret == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

pub(super) fn log_fallback(_err: &io::Error) {
    #[cfg(feature = "tracing")]
    tracing::debug!(?_err, "Failed to reflink, fallback to copy");
}
