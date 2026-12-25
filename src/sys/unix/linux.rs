use std::{fs, io, path::Path};

use crate::{
    ReflinkOutcome,
    sys::{reflink_file_to_path_or_copy, utility::AutoRemovedFile},
};

mod ffi {
    use crate::sys::utility::cvt;
    use std::{
        io,
        os::unix::io::{AsFd, AsRawFd},
    };

    /// Clone the whole content of `src` into `dest`.
    pub fn ficlone(dest: impl AsFd, src: impl AsFd) -> io::Result<()> {
        // SAFETY: FICLONE takes a file descriptor by value.
        cvt(unsafe {
            libc::ioctl(
                dest.as_fd().as_raw_fd(),
                libc::FICLONE,
                src.as_fd().as_raw_fd(),
            )
        })
    }

    /// Clone a range of `src` into `dest`.
    pub fn ficlonerange(
        dest: impl AsFd,
        dest_offset: u64,
        src: impl AsFd,
        src_offset: u64,
        src_length: u64,
    ) -> io::Result<()> {
        // SAFETY: FICLONERANGE reads a `file_clone_range`.
        cvt(unsafe {
            libc::ioctl(
                dest.as_fd().as_raw_fd(),
                libc::FICLONERANGE,
                &libc::file_clone_range {
                    src_fd: src.as_fd().as_raw_fd().into(),
                    src_offset,
                    src_length,
                    dest_offset,
                },
            )
        })
    }
}

pub fn reflink(from: &Path, to: &Path) -> io::Result<()> {
    reflink_file_to_path(&fs::File::open(from)?, to)
}

pub fn reflink_or_copy(from: &Path, to: &Path) -> io::Result<ReflinkOutcome> {
    reflink_file_to_path_or_copy(&fs::File::open(from)?, to)
}

pub fn reflink_file_to_path(from: &fs::File, to: &Path) -> io::Result<()> {
    // pass O_EXCL to mimic macos behaviour
    let dest = AutoRemovedFile::create_new(to)?;
    ffi::ficlone(&dest, from)?;

    dest.persist_with_same_permission_as(&from.metadata()?)
}

#[cfg(feature = "cap-std")]
pub fn reflink_file_to_dir(from: &fs::File, dir: &cap_std::fs::Dir, to: &Path) -> io::Result<()> {
    // pass O_EXCL to mimic macos behaviour
    let dest = AutoRemovedFile::create_new_in(dir, to)?;
    ffi::ficlone(&dest, from)?;

    dest.persist_with_same_permission_as(&from.metadata()?)
}

/// [`reflink_file`] for an empty `to`, which never has to be truncated.
pub(crate) fn reflink_to_new_file(from: &fs::File, to: &fs::File) -> io::Result<()> {
    ffi::ficlone(to, from)
}

pub fn reflink_file(from: &fs::File, to: &fs::File) -> io::Result<()> {
    // `to` first: if both are the same file and it grows meanwhile, it is not cut.
    let to_len = to.metadata()?.len();
    let from_metadata = from.metadata()?;
    let from_len = from_metadata.len();

    // FICLONE never shrinks `to`: if `to` is larger than `from`, it either
    // keeps the old tail of `to` (`from` ends at a block boundary) or fails
    // with EINVAL (it does not, since a partial block cannot be cloned into
    // the middle of a file).
    //
    // Never truncate to 0 instead: both may be the same file, which FICLONE
    // rejects with EINVAL, and its content must not be lost.
    //
    // If `from` is not a regular file, the clone fails, so leave `to` alone.
    if from_metadata.is_file() && to_len > from_len {
        to.set_len(from_len)?;
    }
    ffi::ficlone(to, from)
}

pub(crate) fn reflink_block(
    from: crate::sys::BorrowedFile<'_>,
    from_offset: u64,
    to: crate::sys::BorrowedFile<'_>,
    to_offset: u64,
    src_length: u64,
    _cluster_size: Option<std::num::NonZeroU64>,
) -> io::Result<()> {
    ffi::ficlonerange(to, to_offset, from, from_offset, src_length)
}
