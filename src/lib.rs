//! Some file systems implement COW (copy on write) functionality in order to speed up file copies.
//! On a high level, the new file does not actually get copied, but shares the same on-disk data
//! with the source file. As soon as one of the files is modified, the actual copying is done by
//! the underlying OS.
//!
//! - [`reflink`] and [`reflink_or_copy`] take paths, like [`std::fs::copy`]. The latter copies the
//!   file if it cannot be reflinked.
//! - [`reflink_file`], [`reflink_file_to_path`] and `reflink_file_to_dir` (feature `cap-std`) take
//!   an opened source file. [`reflink_file`] is not supported on macOS and the other Apple platforms.
//! - [`reflink_file_or_copy`], [`reflink_file_to_path_or_copy`] and `reflink_file_to_dir_or_copy`
//!   do the same, and copy the file if it cannot be reflinked.
//! - [`ReflinkOp`] is one trait for all of the above.
//! - [`reflink_overwrite`] and [`reflink_or_copy_overwrite`] replace an existing destination.
//! - [`ReflinkBlockBuilder`] reflinks a part of a file, on Linux, Android and Windows only.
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

mod overwrite;
mod reflink_block;
mod reflink_op;
mod sys;

use std::error::Error;
use std::fmt;
use std::fs;
use std::io;
use std::io::ErrorKind;
use std::path::Path;

/// Copies a file using COW semantics.
///
/// For compatibility reasons with macOS, the target file will be created using `OpenOptions::create_new`.
/// If you want to overwrite existing files, use [`reflink_overwrite`].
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
        sys::reflink(from, to).map_err(|err| add_not_regular_file_context(err, || from.metadata()))
    }

    inner(from.as_ref(), to.as_ref())
}

/// Linux and Windows return an inscrutable error when the source is a directory, so return the real
/// problem with `err` as its source if `metadata` is not the one of a regular file.
///
/// According to <https://www.manpagez.com/man/2/clonefile/>, macOS otoh can reflink files,
/// directories and symlinks, so the original error is fine there.
fn add_not_regular_file_context(
    err: io::Error,
    metadata: impl FnOnce() -> io::Result<fs::Metadata>,
) -> io::Error {
    if cfg!(target_vendor = "apple") || metadata().map_or(true, |m| m.is_file()) {
        err
    } else {
        NotRegularFile(Some(err)).into()
    }
}

/// The source is not a regular file, and the error it caused, if it was tried.
#[derive(Debug)]
struct NotRegularFile(Option<io::Error>);

impl fmt::Display for NotRegularFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the source is not a regular file")
    }
}

impl Error for NotRegularFile {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.0.as_ref().map(|err| err as _)
    }
}

impl From<NotRegularFile> for io::Error {
    fn from(err: NotRegularFile) -> Self {
        Self::new(ErrorKind::InvalidInput, err)
    }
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
    sys::reflink_file(from, to).map_err(|err| add_not_regular_file_context(err, || from.metadata()))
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
            .map_err(|err| add_not_regular_file_context(err, || from.metadata()))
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
            .map_err(|err| add_not_regular_file_context(err, || from.metadata()))
    }

    inner(from, dir, to.as_ref())
}

/// How the content of the source got into the destination.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReflinkOutcome {
    /// The destination is a reflink of the source.
    Reflinked,
    /// The source could not be reflinked, so this many bytes were copied.
    ///
    /// The file system can still share the data, if it does so for every copy.
    Copied(u64),
}

/// Attempts to reflink a file. If the operation fails, a conventional copy operation is
/// attempted as a fallback.
///
/// The return value tells which of them was done.
///
/// If target file already exists, operation fails with [`ErrorKind::AlreadyExists`].
///
/// ```rust
/// use reflink_copy::ReflinkOutcome;
///
/// match reflink_copy::reflink_or_copy("src.txt", "dest.txt") {
///     Ok(ReflinkOutcome::Reflinked) => println!("file has been reflinked"),
///     Ok(ReflinkOutcome::Copied(written)) => println!("file has been copied ({} bytes)", written),
///     Err(e) => println!("an error occured: {:?}", e)
/// }
/// ```
///
/// # Implementation details per platform
///
/// ## Linux / Android
///
/// The copy only has the content and the permissions of the source, like the reflink.
///
/// ## Windows
///
/// The copy is made by [`fs::copy`], which also copies timestamps, attributes and alternate data
/// streams. The reflink does not.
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
pub fn reflink_or_copy(from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<ReflinkOutcome> {
    #[cfg_attr(
        feature = "tracing",
        tracing_attributes::instrument(name = "reflink_or_copy")
    )]
    fn inner(from: &Path, to: &Path) -> io::Result<ReflinkOutcome> {
        sys::reflink_or_copy(from, to)
            .map_err(|err| add_not_regular_file_context(err, || from.metadata()))
    }

    inner(from.as_ref(), to.as_ref())
}

/// Same as [`reflink_file`], except that the content is copied if it can't be reflinked, like
/// [`reflink_or_copy`] does.
///
/// The position of both files is unspecified afterwards. `to` must not be opened for appending. If
/// both are the same file, its content is kept.
#[cfg_attr(
    feature = "tracing",
    tracing_attributes::instrument(name = "reflink_file_or_copy")
)]
pub fn reflink_file_or_copy(from: &fs::File, to: &fs::File) -> io::Result<ReflinkOutcome> {
    sys::reflink_file_or_copy(from, to)
        .map_err(|err| add_not_regular_file_context(err, || from.metadata()))
}

/// Same as [`reflink_file_to_path`], except that the content is copied if it can't be reflinked,
/// like [`reflink_or_copy`] does.
///
/// The position of `from` is unspecified afterwards. On all platforms, a copy only has the content
/// and the permissions of the source.
#[inline(always)]
pub fn reflink_file_to_path_or_copy(
    from: &fs::File,
    to: impl AsRef<Path>,
) -> io::Result<ReflinkOutcome> {
    #[cfg_attr(
        feature = "tracing",
        tracing_attributes::instrument(name = "reflink_file_to_path_or_copy")
    )]
    fn inner(from: &fs::File, to: &Path) -> io::Result<ReflinkOutcome> {
        sys::reflink_file_to_path_or_copy(from, to)
            .map_err(|err| add_not_regular_file_context(err, || from.metadata()))
    }

    inner(from, to.as_ref())
}

/// Same as [`reflink_file_to_dir`], except that the content is copied if it can't be reflinked,
/// like [`reflink_file_to_path_or_copy`] does.
#[cfg(all(feature = "cap-std", any(unix, windows)))]
#[inline(always)]
pub fn reflink_file_to_dir_or_copy(
    from: &fs::File,
    dir: &cap_std::fs::Dir,
    to: impl AsRef<Path>,
) -> io::Result<ReflinkOutcome> {
    #[cfg_attr(
        feature = "tracing",
        tracing_attributes::instrument(name = "reflink_file_to_dir_or_copy")
    )]
    fn inner(from: &fs::File, dir: &cap_std::fs::Dir, to: &Path) -> io::Result<ReflinkOutcome> {
        sys::reflink_file_to_dir_or_copy(from, dir, to)
            .map_err(|err| add_not_regular_file_context(err, || from.metadata()))
    }

    inner(from, dir, to.as_ref())
}

/// Same as [`reflink`], except that an existing `to` is replaced.
///
/// `from` is reflinked to a temporary file next to `to`, which is then renamed to `to`. So other
/// processes see either the old or the new file, and `to` is not changed if this fails.
///
/// The new file is not synced to the disk, so its content can be lost on a power failure. If the
/// process is killed, the temporary file, named `.reflink-*`, can be left behind.
///
/// `to` becomes a new file: other hard links to the old one keep the old content, and if `to` is a
/// symlink, the symlink itself is replaced. `from` must be a regular file, or a symlink to one.
///
/// On Windows, this fails if `to` is read-only. Since the permissions are copied as well, this
/// includes a `to` that was created from a read-only `from`.
#[inline(always)]
pub fn reflink_overwrite(from: impl AsRef<Path>, to: impl AsRef<Path>) -> io::Result<()> {
    overwrite::overwrite(from.as_ref(), to.as_ref(), |from, to| reflink(from, to))
}

/// Same as [`reflink_or_copy`], except that an existing `to` is replaced, like
/// [`reflink_overwrite`] does.
#[inline(always)]
pub fn reflink_or_copy_overwrite(
    from: impl AsRef<Path>,
    to: impl AsRef<Path>,
) -> io::Result<ReflinkOutcome> {
    overwrite::overwrite(from.as_ref(), to.as_ref(), |from, to| {
        reflink_or_copy(from, to)
    })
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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
