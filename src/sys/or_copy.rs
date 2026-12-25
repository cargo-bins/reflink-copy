//! The file based functions falling back to a copy, which are the same on all
//! platforms.

use std::{
    fs::{File, Metadata},
    io::{self, Seek},
    path::Path,
};

use super::{
    reflink_file, reflink_file_to_path,
    utility::{AutoRemovedFile, is_same_file, log_fallback},
};
use crate::ReflinkOutcome;

pub fn reflink_file_or_copy(from: &File, mut to: &File) -> io::Result<ReflinkOutcome> {
    let Err(err) = reflink_file(from, to) else {
        return Ok(ReflinkOutcome::Reflinked);
    };
    check_can_copy(&from.metadata()?, err)?;

    if is_same_file(from, to)? {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the source and the destination are the same file",
        ));
    }

    to.rewind()?;
    let len = copy(from, to)?;
    if to.stream_position()? != len {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the destination is opened for appending",
        ));
    }
    // Never truncate `to` before the copy: if both are the same file and
    // `is_same_file` can't tell, e.g. because of an overlay mount, that would
    // lose the content, while the copy only writes the same bytes again.
    to.set_len(len)?;
    Ok(ReflinkOutcome::Copied(len))
}

pub fn reflink_file_to_path_or_copy(from: &File, to: &Path) -> io::Result<ReflinkOutcome> {
    // Apple platforms can only reflink into a new file, not into an opened one.
    // If `to` exists, creating it below fails as well.
    if cfg!(target_vendor = "apple") {
        match reflink_file_to_path(from, to) {
            Ok(()) => return Ok(ReflinkOutcome::Reflinked),
            Err(err) => log_fallback(&err),
        }
    }

    fill(AutoRemovedFile::create_new(to)?, from)
}

#[cfg(all(feature = "cap-std", any(unix, windows)))]
pub fn reflink_file_to_dir_or_copy(
    from: &File,
    dir: &cap_std::fs::Dir,
    to: &Path,
) -> io::Result<ReflinkOutcome> {
    // See `reflink_file_to_path_or_copy`.
    if cfg!(target_vendor = "apple") {
        match super::reflink_file_to_dir(from, dir, to) {
            Ok(()) => return Ok(ReflinkOutcome::Reflinked),
            Err(err) => log_fallback(&err),
        }
    }

    fill(AutoRemovedFile::create_new_in(dir, to)?, from)
}

/// Fill the new file `dest` with the content of `from`, and keep it.
fn fill(dest: AutoRemovedFile<'_>, from: &File) -> io::Result<ReflinkOutcome> {
    let to = dest.as_inner_file();
    let metadata = from.metadata()?;
    let res = cfg_select! {
        any(target_os = "linux", target_os = "android") => super::unix::reflink_to_new_file(from, to),
        windows => super::windows_impl::reflink_file_with_metadata(from, &metadata, to),
        _ => reflink_file(from, to),
    };
    let outcome = match res {
        Ok(()) => ReflinkOutcome::Reflinked,
        Err(err) => {
            check_can_copy(&metadata, err)?;
            ReflinkOutcome::Copied(copy(from, to)?)
        }
    };

    dest.persist_with_same_permission_as(&metadata)?;
    Ok(outcome)
}

/// Returns the `err` of the failed reflink if a copy should not be tried.
///
/// Otherwise a copy may still work, whatever `err` is: restricted systems such
/// as containers and Android can return e.g. EPERM or EACCES for the ioctl.
fn check_can_copy(from: &Metadata, err: io::Error) -> io::Result<()> {
    // Something is wrong with the disk or the kernel, and a copy could hide that
    // by silently writing bad data, see <https://bugs.gnu.org/60489>.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    if err.raw_os_error() == Some(libc::EIO) {
        return Err(err);
    }

    // E.g. a directory, or a device which could be read forever.
    if !from.is_file() {
        return Err(err);
    }

    log_fallback(&err);
    Ok(())
}

/// Copy the whole content of `from` to the current position of `to`.
fn copy(mut from: &File, mut to: &File) -> io::Result<u64> {
    // `from` may have been read already.
    from.rewind()?;

    // Linux copies it in the kernel, the others with the buffer of a `BufReader`.
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let mut from = io::BufReader::with_capacity(256 * 1024, from);
    io::copy(&mut from, &mut to)
}
