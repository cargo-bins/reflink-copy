#[cfg(target_os = "linux")]
use std::os::unix::io::AsRawFd;
use std::{fs, io, path::Path};

use crate::sys::utility::{AutoRemovedFile, log_fallback};

pub fn reflink(from: &Path, to: &Path) -> io::Result<()> {
    reflink_file_to_path(&fs::File::open(from)?, to)
}

pub fn reflink_or_copy(from: &Path, to: &Path) -> io::Result<Option<u64>> {
    let from = &fs::File::open(from)?;
    let metadata = from.metadata()?;
    // pass O_EXCL to mimic macos behaviour
    let dest = AutoRemovedFile::create_new(to)?;

    // Whatever the error is, a copy may still work: restricted systems such as
    // containers and Android can return e.g. EPERM or EACCES for the ioctl.
    let copied = match rustix::fs::ioctl_ficlone(&dest, from) {
        Ok(()) => None,
        // Something is wrong with the disk or the kernel, and a copy could hide
        // that by silently writing bad data, see <https://bugs.gnu.org/60489>.
        Err(err @ rustix::io::Errno::IO) => return Err(err.into()),
        // E.g. a directory, or a device which could be read forever.
        Err(err) if !metadata.is_file() => return Err(err.into()),
        Err(err) => {
            log_fallback(&err.into());
            Some(io::copy(&mut &*from, &mut dest.as_inner_file())?)
        }
    };

    dest.persist_with_same_permission_as(&metadata)?;
    Ok(copied)
}

pub fn reflink_file_to_path(from: &fs::File, to: &Path) -> io::Result<()> {
    // pass O_EXCL to mimic macos behaviour
    let dest = AutoRemovedFile::create_new(to)?;
    rustix::fs::ioctl_ficlone(&dest, from)?;

    dest.persist_with_same_permission_as(&from.metadata()?)
}

#[cfg(feature = "cap-std")]
pub fn reflink_file_to_dir(from: &fs::File, dir: &cap_std::fs::Dir, to: &Path) -> io::Result<()> {
    // pass O_EXCL to mimic macos behaviour
    let dest = AutoRemovedFile::create_new_in(dir, to)?;
    rustix::fs::ioctl_ficlone(&dest, from)?;

    dest.persist_with_same_permission_as(&from.metadata()?)
}

pub fn reflink_file(from: &fs::File, to: &fs::File) -> io::Result<()> {
    // `to` first: if both are the same file and it grows meanwhile, it is not cut.
    let to_len = to.metadata()?.len();
    let from_len = from.metadata()?.len();

    // FICLONE never shrinks `to`: if `to` is larger than `from`, it either
    // keeps the old tail of `to` (`from` ends at a block boundary) or fails
    // with EINVAL (it does not, since a partial block cannot be cloned into
    // the middle of a file).
    //
    // Never truncate to 0 instead: both may be the same file, which FICLONE
    // rejects with EINVAL, and its content must not be lost.
    if to_len > from_len {
        to.set_len(from_len)?;
    }
    rustix::fs::ioctl_ficlone(to, from)?;
    Ok(())
}

#[cfg(target_os = "linux")]
pub(crate) fn reflink_block(
    from: crate::sys::BorrowedFile<'_>,
    from_offset: u64,
    to: crate::sys::BorrowedFile<'_>,
    to_offset: u64,
    src_length: u64,
    _cluster_size: Option<std::num::NonZeroU64>,
) -> io::Result<()> {
    let ret = unsafe {
        libc::ioctl(
            to.as_raw_fd(),
            // `c_ulong` with glibc, `c_int` with musl.
            libc::FICLONERANGE as _,
            &libc::file_clone_range {
                src_fd: from.as_raw_fd().into(),
                src_offset: from_offset,
                src_length,
                dest_offset: to_offset,
            },
        )
    };

    if ret == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(target_os = "android")]
pub(crate) use crate::sys::reflink_block_not_supported as reflink_block;
