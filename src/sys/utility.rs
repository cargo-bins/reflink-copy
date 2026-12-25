#![allow(dead_code)]

use std::{
    fs::{File, Permissions, remove_file},
    io,
    path::Path,
};

#[cfg(unix)]
use std::os::unix::{
    fs::{OpenOptionsExt, PermissionsExt},
    io::{AsFd, AsRawFd, BorrowedFd, RawFd},
};

/// How to open a newly created file, for the `OpenOptions` of both `std` and `cap_std`.
macro_rules! create_new_options {
    ($options:expr, $permissions:expr) => {{
        let mut options = $options;
        options
            // Windows denies `FSCTL_SET_INTEGRITY_INFORMATION` on a handle that cannot read.
            .read(cfg!(windows))
            .write(true)
            // pass O_EXCL to mimic macos behaviour
            .create_new(true);
        #[cfg(unix)]
        options.mode(create_mode($permissions));
        options
    }};
}

/// A newly created copy of a file, removed on drop unless
/// [`AutoRemovedFile::persist`] is called.
#[derive(Debug)]
pub(super) struct AutoRemovedFile<'a> {
    // Option<File> uses File's niche, so this is zero cost
    inner: Option<File>,
    path: &'a Path,
    /// The permissions of the source.
    permissions: Permissions,
    /// The directory `path` is relative to.
    #[cfg(all(feature = "cap-std", any(unix, windows)))]
    dir: Option<&'a cap_std::fs::Dir>,
}

impl<'a> AutoRemovedFile<'a> {
    /// Creates the file at `path`, to be filled with the content of `from`.
    pub fn create_new(from: &File, path: &'a Path) -> io::Result<Self> {
        let permissions = from.metadata()?.permissions();
        let options = create_new_options!(File::options(), &permissions);

        Ok(Self {
            inner: Some(options.open(path)?),
            path,
            permissions,
            #[cfg(all(feature = "cap-std", any(unix, windows)))]
            dir: None,
        })
    }

    /// Like [`AutoRemovedFile::create_new`], with `path` bounded by `dir`.
    #[cfg(all(feature = "cap-std", any(unix, windows)))]
    pub fn create_new_in(
        from: &File,
        dir: &'a cap_std::fs::Dir,
        path: &'a Path,
    ) -> io::Result<Self> {
        #[cfg(unix)]
        use cap_std::fs::OpenOptionsExt;

        let permissions = from.metadata()?.permissions();
        let options = create_new_options!(cap_std::fs::OpenOptions::new(), &permissions);

        Ok(Self {
            inner: Some(dir.open_with(path, &options)?.into_std()),
            path,
            permissions,
            dir: Some(dir),
        })
    }

    #[cfg(unix)]
    pub fn as_raw_fd(&self) -> RawFd {
        self.as_inner_file().as_raw_fd()
    }

    /// Keep the file, giving it the same permissions as the source.
    pub fn persist(mut self) -> io::Result<()> {
        // Not limited by the umask, unlike the mode the file is created with.
        self.as_inner_file()
            .set_permissions(self.permissions.clone())?;
        self.inner = None;
        Ok(())
    }

    pub fn as_inner_file(&self) -> &File {
        self.inner.as_ref().unwrap()
    }
}

/// The mode to create a file with, so that it is never more accessible than after
/// [`AutoRemovedFile::persist`].
#[cfg(unix)]
fn create_mode(permissions: &Permissions) -> u32 {
    permissions.mode() & 0o777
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
        let Some(_) = self.inner.take() else {
            return;
        };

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
                "Failed to remove dest file {} on cleanup (failed to reflink)",
                self.path.display(),
            );
        }
    }
}

#[cfg(all(test, unix))]
mod test {
    use super::*;
    use std::fs;

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o7777
    }

    /// Create `dest` from a private `src` using `create`, and check that it is
    /// never readable by others.
    fn check_private(create: impl FnOnce(&File, &Path) -> io::Result<()>) {
        let dir = tempfile::tempdir().unwrap();
        let src_path = dir.path().join("src");
        fs::write(&src_path, b"secret").unwrap();
        fs::set_permissions(&src_path, Permissions::from_mode(0o600)).unwrap();

        create(&File::open(&src_path).unwrap(), dir.path()).unwrap();
        assert_eq!(mode(&dir.path().join("dest")), 0o600);
    }

    #[test]
    fn create_new_is_private_from_the_start() {
        check_private(|src, dir| {
            let path = dir.join("dest");
            let dest = AutoRemovedFile::create_new(src, &path)?;
            assert_eq!(mode(&path), 0o600);
            dest.persist()
        });
    }

    #[cfg(feature = "cap-std")]
    #[test]
    fn create_new_in_is_private_from_the_start() {
        check_private(|src, dir| {
            let cap_dir = cap_std::fs::Dir::open_ambient_dir(dir, cap_std::ambient_authority())?;
            let dest = AutoRemovedFile::create_new_in(src, &cap_dir, Path::new("dest"))?;
            assert_eq!(mode(&dir.join("dest")), 0o600);
            dest.persist()
        });
    }
}
