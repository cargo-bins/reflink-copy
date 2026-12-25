//! Some file systems implement COW (copy on write) functionality in order to speed up file copies.
//! On a high level, the new file does not actually get copied, but shares the same on-disk data
//! with the source file. As soon as one of the files is modified, the actual copying is done by
//! the underlying OS.
//!
//! - [`reflink`] and [`reflink_or_copy`] take paths, like [`std::fs::copy`]. The latter copies the
//!   file if it cannot be reflinked.
//! - [`reflink_file`], [`reflink_file_to_path`] and `reflink_file_to_dir` (feature `cap-std`) take
//!   an opened source file. [`reflink_file`] is not supported on macOS and the other Apple platforms.
//! - [`ReflinkOp`] is one trait for all of the above, except [`reflink_or_copy`].
//! - [`ReflinkBlockBuilder`] reflinks a part of a file, on Linux and Windows only.
//! - [`check_reflink_support`] checks whether two paths can be reflinked, on Windows only.
//!
//! At the moment Linux, Android, macOS, iOS, tvOS, watchOS and Windows are supported. On other
//! platforms, reflinking fails with [`ErrorKind::Unsupported`].
//!
//! Note: On Windows, the integrity information features are only available on Windows Server editions
//! starting from Windows Server 2012. Client versions of Windows do not support these features.
//! [More Information](https://learn.microsoft.com/en-us/windows/win32/api/winioctl/ni-winioctl-fsctl_set_integrity_information)
//!
//! As soon as other OSes support the functionality, support will be added.

#![cfg_attr(docsrs, feature(doc_cfg))]

mod reflink_block;
mod reflink_op;
mod sys;

use std::fs;
use std::io;
use std::io::ErrorKind;
use std::path::Path;

/// Copies a file using COW semantics.
///
/// For compatibility reasons with macOS, the target file will be created using `OpenOptions::create_new`.
/// If you want to overwrite existing files, make sure you manually delete the target file first
/// if it exists.
///
/// ```rust
/// match reflink_copy::reflink("src.txt", "dest.txt") {
///     Ok(()) => println!("file has been reflinked"),
///     Err(e) => println!("error while reflinking: {:?}", e)
/// }
/// ```
///
/// # Implementation details per platform
///
/// ## Linux / Android
///
/// Uses `ioctl_ficlone`. Supported file systems include btrfs, XFS (formatted with `reflink=1`, the
/// default of `mkfs.xfs`), bcachefs, OCFS2 and OpenZFS (2.3 or later, or 2.2 with
/// `zfs_bclone_enabled=1`), as well as NFS (4.2 or later) and SMB (3.0 or later) if the server
/// supports it.
///
/// NOTE that it is not atomic: `to` is created first, then the content is cloned into it. If the
/// clone fails, `to` is removed.
///
/// ## macOS / iOS
///
/// Uses `clonefile` library function. This is supported on macOS version >= 10.12 and iOS version >= 10.0
/// This will work on APFS partitions (which means most desktop systems are capable).
/// If src names a directory, the directory hierarchy is cloned as if each item was cloned individually.
///
/// ## Windows
///
/// Uses ioctl `FSCTL_DUPLICATE_EXTENTS_TO_FILE`.
///
/// Before the clone, the cached data of the source is written to disk through a read-only view of
/// the file (`FlushViewOfFile`). Without this, ReFS can give the target zeros where the source has
/// cached data that is not on disk yet ([details](https://github.com/microsoft/CopyOnWrite/issues/12)).
///
/// ReFS only clones between files with the same integrity setting, so `to` gets the setting of
/// `from` instead of inheriting the one of its directory.
///
/// Supports ReFS on Windows Server and Windows Dev Drives.
/// [More Information on Dev Drives](https://learn.microsoft.com/en-US/windows/dev-drive/#how-does-dev-drive-work)
///
/// NOTE that it is not atomic: `to` is created first, then the content is cloned into it. If the
/// clone fails, `to` is removed.
#[inline(always)]
pub fn reflink(from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<()> {
    #[cfg_attr(feature = "tracing", tracing_attributes::instrument(name = "reflink"))]
    fn inner(from: &Path, to: &Path) -> io::Result<()> {
        sys::reflink(from, to).map_err(|err| add_not_regular_file_context(err, || from.is_file()))
    }

    inner(from.as_ref(), to.as_ref())
}

/// Linux and Windows return an inscrutable error when the source is a directory, so add the real
/// problem to `err` if `is_file` returns `false`. They follow symlinks, and so should `is_file`.
///
/// According to <https://www.manpagez.com/man/2/clonefile/>, macOS otoh can reflink files,
/// directories and symlinks, so the original error is fine there.
fn add_not_regular_file_context(err: io::Error, is_file: impl FnOnce() -> bool) -> io::Error {
    if !cfg!(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "tvos",
        target_os = "watchos"
    )) && !is_file()
    {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("the source is not an existing regular file: {}", err),
        )
    } else {
        err
    }
}

fn is_file(file: &fs::File) -> bool {
    file.metadata().is_ok_and(|m| m.is_file())
}

/// Reflinks the whole content of the opened file `from` into the opened file `to`.
///
/// Unlike [`reflink`], `to` already exists: its content is replaced, so it must be opened for
/// writing. Its permissions are left untouched, and if the operation fails its content is
/// unspecified. If both are the same file, its content is kept.
///
/// `from` must not be modified at the same time, otherwise the content of `to` is unspecified.
///
/// ```no_run
/// use std::fs::File;
///
/// fn clone() -> std::io::Result<()> {
///     let src = File::open("src.txt")?;
///     let dest = File::create_new("dest.txt")?;
///     reflink_copy::reflink_file(&src, &dest)
/// }
/// ```
///
/// # Implementation details per platform
///
/// ## Linux / Android
///
/// Uses `ioctl_ficlone`. If `to` is longer than `from`, it is truncated first, since `FICLONE`
/// never shrinks it.
///
/// ## Windows
///
/// Uses ioctl `FSCTL_DUPLICATE_EXTENTS_TO_FILE`, with the same restrictions as [`reflink`].
///
/// ReFS only clones between files with the same integrity setting. `to` is given the setting of
/// `from`, which only works if `to` is opened for both reading and writing.
///
/// ## Other platforms
///
/// Returns an error of kind [`ErrorKind::Unsupported`], including on macOS, whose `clonefile`
/// can only create a new file.
#[cfg_attr(
    feature = "tracing",
    tracing_attributes::instrument(name = "reflink_file")
)]
pub fn reflink_file(from: &fs::File, to: &fs::File) -> io::Result<()> {
    sys::reflink_file(from, to).map_err(|err| add_not_regular_file_context(err, || is_file(from)))
}

/// Reflinks the opened file `from` into a new file at `to`.
///
/// Same as [`reflink`], except that the source is already opened: `to` is created using
/// `OpenOptions::create_new`, gets the permissions of `from`, and is removed if the operation
/// fails.
///
/// # Implementation details per platform
///
/// Same as [`reflink`], except that macOS uses `fclonefileat`.
#[inline(always)]
pub fn reflink_file_to_path(from: &fs::File, to: impl AsRef<Path>) -> io::Result<()> {
    #[cfg_attr(
        feature = "tracing",
        tracing_attributes::instrument(name = "reflink_file_to_path")
    )]
    fn inner(from: &fs::File, to: &Path) -> io::Result<()> {
        sys::reflink_file_to_path(from, to)
            .map_err(|err| add_not_regular_file_context(err, || is_file(from)))
    }

    inner(from, to.as_ref())
}

/// Reflinks the opened file `from` into a new file at `to`, relative to `dir`.
///
/// Same as [`reflink_file_to_path`], except that `to` is resolved by [`cap_std`] and can never
/// escape `dir`: absolute paths, `..` going above `dir` and symlinks pointing outside of it are
/// rejected.
///
/// ```no_run
/// use cap_std::{ambient_authority, fs::Dir};
/// use std::fs::File;
///
/// fn clone() -> std::io::Result<()> {
///     let dir = Dir::open_ambient_dir("install-dir", ambient_authority())?;
///     let src = File::open("src.txt")?;
///     reflink_copy::reflink_file_to_dir(&src, &dir, "bin/dest.txt")
/// }
/// ```
///
/// # Implementation details per platform
///
/// Same as [`reflink_file_to_path`]. On macOS, the parent of `to` is opened with `cap_std`, then
/// `fclonefileat` is called with only the last component of `to`.
#[cfg(all(feature = "cap-std", any(unix, windows)))]
#[inline(always)]
pub fn reflink_file_to_dir(
    from: &fs::File,
    dir: &cap_std::fs::Dir,
    to: impl AsRef<Path>,
) -> io::Result<()> {
    #[cfg_attr(
        feature = "tracing",
        tracing_attributes::instrument(name = "reflink_file_to_dir")
    )]
    fn inner(from: &fs::File, dir: &cap_std::fs::Dir, to: &Path) -> io::Result<()> {
        sys::reflink_file_to_dir(from, dir, to)
            .map_err(|err| add_not_regular_file_context(err, || is_file(from)))
    }

    inner(from, dir, to.as_ref())
}

/// Attempts to reflink a file. If the operation fails, a conventional copy operation is
/// attempted as a fallback.
///
/// If the function reflinked a file, the return value will be `Ok(None)`.
///
/// If the function copied a file, the return value will be `Ok(Some(written))`.
///
/// If target file already exists, operation fails with [`ErrorKind::AlreadyExists`].
///
/// ```rust
/// match reflink_copy::reflink_or_copy("src.txt", "dest.txt") {
///     Ok(None) => println!("file has been reflinked"),
///     Ok(Some(written)) => println!("file has been copied ({} bytes)", written),
///     Err(e) => println!("an error occured: {:?}", e)
/// }
/// ```
///
/// # Implementation details per platform
///
/// ## MacOS / OS X / iOS
///
/// If src names a directory, the directory hierarchy is cloned as if each item was cloned
/// individually. This method does not provide a fallback for directories, so the fallback will also
/// fail if reflinking failed. Macos supports reflinking symlinks, which is supported by the
/// fallback.
///
/// ## Windows
///
/// A reflinked file gets the integrity setting of `from`, see [`reflink`].
#[inline(always)]
pub fn reflink_or_copy(from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<Option<u64>> {
    #[cfg_attr(
        feature = "tracing",
        tracing_attributes::instrument(name = "reflink_or_copy")
    )]
    fn inner(from: &Path, to: &Path) -> io::Result<Option<u64>> {
        if let Err(err) = sys::reflink(from, to) {
            match err.kind() {
                ErrorKind::NotFound | ErrorKind::PermissionDenied | ErrorKind::AlreadyExists => {
                    return Err(err);
                }
                _ => {}
            }

            #[cfg(feature = "tracing")]
            tracing::warn!(?err, "Failed to reflink, fallback to fs::copy");

            fs::copy(from, to).map(Some).map_err(|err| {
                // Both regular files and symlinks to regular files can be copied, so unlike
                // `reflink` we don't want to report invalid input on both files and symlinks
                if from.is_file() {
                    err
                } else {
                    io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!("the source path is not an existing regular file: {}", err),
                    )
                }
            })
        } else {
            Ok(None)
        }
    }

    inner(from.as_ref(), to.as_ref())
}
/// Checks whether reflink is supported on the filesystem for the specified source and target paths.
///
/// This function verifies that both paths are on the same volume and that the filesystem supports
/// reflink.
///
/// > Note: Currently the function works only for windows. It returns `Ok(ReflinkSupport::Unknown)`
/// > for any other platform.
///
/// # Example
/// ```
/// fn main() -> std::io::Result<()> {
///     let support = reflink_copy::check_reflink_support("C:\\path\\to\\file", "C:\\path\\to\\another_file")?;
///     println!("{support:?}");
///     let support = reflink_copy::check_reflink_support("path\\to\\folder", "path\\to\\another_folder")?;
///     println!("{support:?}");
///     Ok(())
/// }
/// ```
#[cfg_attr(not(windows), allow(unused_variables))]
pub fn check_reflink_support(
    from: impl AsRef<Path>,
    to: impl AsRef<Path>,
) -> io::Result<ReflinkSupport> {
    #[cfg(windows)]
    return sys::check_reflink_support(from, to);
    #[cfg(not(windows))]
    Ok(ReflinkSupport::Unknown)
}

/// Enum indicating the reflink support status.
#[derive(Debug, PartialEq, Eq)]
pub enum ReflinkSupport {
    /// Reflink is supported.
    Supported,
    /// Reflink is not supported.
    NotSupported,
    /// Reflink support is unconfirmed.
    Unknown,
}

pub use reflink_block::ReflinkBlockBuilder;
pub use reflink_op::ReflinkOp;
