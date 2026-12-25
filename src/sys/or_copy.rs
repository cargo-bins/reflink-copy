//! The file based functions falling back to a copy, which are the same on all
//! platforms.

use std::{
    fs::File,
    io::{self, BufReader, Seek},
    path::Path,
};

use super::{
    reflink_file, reflink_file_to_path,
    utility::{is_same_file, log_fallback, AutoRemovedFile},
};
use crate::ReflinkOutcome;

pub fn reflink_file_or_copy(from: &File, mut to: &File) -> io::Result<ReflinkOutcome> {
    let Err(err) = reflink_file(from, to) else {
        return Ok(ReflinkOutcome::Reflinked);
    };
    check_can_copy(from, err)?;

    // Truncating `to` would lose the content.
    if is_same_file(from, to)? {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the source and the destination are the same file",
        ));
    }

    to.set_len(0)?;
    to.rewind()?;
    copy(from, to)
}

pub fn reflink_file_to_path_or_copy(from: &File, to: &Path) -> io::Result<ReflinkOutcome> {
    // Apple platforms can only reflink into a new file, not into an opened one.
    // If `to` exists, creating it below fails as well.
    if cfg!(target_vendor = "apple") && reflink_file_to_path(from, to).is_ok() {
        return Ok(ReflinkOutcome::Reflinked);
    }

    fill(AutoRemovedFile::create_new(from, to)?, from)
}

#[cfg(all(feature = "cap-std", any(unix, windows)))]
pub fn reflink_file_to_dir_or_copy(
    from: &File,
    dir: &cap_std::fs::Dir,
    to: &Path,
) -> io::Result<ReflinkOutcome> {
    // See `reflink_file_to_path_or_copy`.
    if cfg!(target_vendor = "apple") && super::reflink_file_to_dir(from, dir, to).is_ok() {
        return Ok(ReflinkOutcome::Reflinked);
    }

    fill(AutoRemovedFile::create_new_in(from, dir, to)?, from)
}

/// Fill the new file `dest` with the content of `from`, and keep it.
fn fill(dest: AutoRemovedFile<'_>, from: &File) -> io::Result<ReflinkOutcome> {
    let to = dest.as_inner_file();
    let outcome = match reflink_file(from, to) {
        Ok(()) => ReflinkOutcome::Reflinked,
        Err(err) => {
            check_can_copy(from, err)?;
            copy(from, to)?
        }
    };

    dest.persist()?;
    Ok(outcome)
}

/// Returns the `err` of the failed reflink if a copy should not be tried.
///
/// Otherwise a copy may still work, whatever `err` is: restricted systems such
/// as containers and Android can return e.g. EPERM or EACCES for the ioctl.
fn check_can_copy(from: &File, err: io::Error) -> io::Result<()> {
    // Something is wrong with the disk or the kernel, and a copy could hide that
    // by silently writing bad data, see <https://bugs.gnu.org/60489>.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    if err.raw_os_error() == Some(libc::EIO) {
        return Err(err);
    }

    // E.g. a directory, or a device which could be read forever.
    if !from.metadata()?.is_file() {
        return Err(err);
    }

    log_fallback(&err);
    Ok(())
}

/// Copy the whole content of `from` to the current position of `to`.
fn copy(mut from: &File, mut to: &File) -> io::Result<ReflinkOutcome> {
    // `from` may have been read already.
    from.rewind()?;
    // The buffer is not used on Linux, which copies the file in the kernel.
    io::copy(&mut BufReader::with_capacity(256 * 1024, from), &mut to).map(ReflinkOutcome::Copied)
}
