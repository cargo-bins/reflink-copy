mod util;

use std::fs::{self, File};
use std::io;
use std::path::Path;
use tempfile::tempdir;

use reflink_copy::{
    ReflinkOutcome, reflink, reflink_or_copy, reflink_or_copy_overwrite, reflink_overwrite,
};
use util::test_dir;

#[test]
fn reflink_file_does_not_exist() {
    let from = Path::new("test/nonexistent-bogus-path");
    let to = Path::new("test/other-bogus-path");

    let err = reflink(from, to).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::NotFound, "{:?}", err);
    assert!(!from.exists());
    assert!(!to.exists());
}

#[test]
fn reflink_src_does_not_exist() {
    let tmpdir = tempdir().unwrap();
    let from = Path::new("test/nonexistent-bogus-path");
    let to = tmpdir.path().join("out.txt");

    fs::write(&to, b"hello").unwrap();
    assert!(reflink(from, &to).is_err());

    assert!(!from.exists());
    assert_eq!(fs::read(&to).unwrap(), b"hello");
}

#[test]
fn reflink_dest_is_dir() {
    let dir = tempdir().unwrap();
    let src_file_path = dir.path().join("src.txt");
    let _src_file = File::create(&src_file_path).unwrap();
    let err = reflink(&src_file_path, dir.path()).unwrap_err();
    println!("{:?}", err);
    if cfg!(windows) {
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
    } else {
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
    }
}

#[cfg(not(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "tvos",
    target_os = "watchos"
)))]
#[test]
fn reflink_src_is_dir() {
    let dir = tempdir().unwrap();
    let dest_file_path = dir.path().join("dest.txt");

    let err = reflink(dir.path(), dest_file_path).unwrap_err();
    println!("{:?}", err);
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    // The original error is kept.
    let source = std::error::Error::source(&err).unwrap();
    assert!(source.is::<io::Error>(), "{:?}", source);
}

#[test]
fn reflink_existing_dest_dir_results_in_error() {
    let dir = tempdir().unwrap();
    let src_file_path = dir.path().join("src");
    let dest_file_path = dir.path().join("dest");

    fs::create_dir(&src_file_path).unwrap();
    fs::create_dir(&dest_file_path).unwrap();

    let err = reflink(&src_file_path, &dest_file_path).unwrap_err();
    println!("{:?}", err);
    if cfg!(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "tvos",
        target_os = "watchos"
    )) {
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
    } else {
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    }
}

#[test]
fn reflink_existing_dest_results_in_error() {
    let dir = tempdir().unwrap();
    let src_file_path = dir.path().join("src.txt");
    let dest_file_path = dir.path().join("dest.txt");

    let _src_file = File::create(&src_file_path).unwrap();
    let _dest_file = File::create(&dest_file_path).unwrap();

    let err = reflink(&src_file_path, &dest_file_path).unwrap_err();
    println!("{:?}", err);
    assert_eq!(err.kind(), io::ErrorKind::AlreadyExists)
}

#[test]
fn reflink_ok() {
    let (dir, must_succeed) = test_dir();
    let src_file_path = dir.path().join("src.txt");
    let dest_file_path = dir.path().join("dest.txt");

    fs::write(&src_file_path, b"this is a test").unwrap();

    let res = reflink(&src_file_path, &dest_file_path);
    println!("{:?}", res);
    assert!(res.is_ok() || !must_succeed);
    if res.is_ok() {
        assert_eq!(fs::read(&dest_file_path).unwrap(), b"this is a test");
    } else {
        assert!(!dest_file_path.exists());
    }
}

#[test]
fn reflink_ok_permissions() {
    let (dir, must_succeed) = test_dir();
    let src_file_path = dir.path().join("src.txt");
    let dest_file_path = dir.path().join("dest.txt");

    fs::write(&src_file_path, b"this is a test").unwrap();

    let mut permissions = fs::metadata(&src_file_path).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&src_file_path, permissions).unwrap();

    let res = reflink(&src_file_path, &dest_file_path);
    println!("{:?}", res);
    assert!(res.is_ok() || !must_succeed);
    if res.is_ok() {
        assert_eq!(fs::read(&dest_file_path).unwrap(), b"this is a test");
        let metadata = fs::metadata(dest_file_path).unwrap();
        assert!(metadata.permissions().readonly());
    }
}

#[test]
fn reflink_or_copy_ok() {
    let (tmpdir, must_succeed) = test_dir();
    let input = tmpdir.path().join("in.txt");
    let out = tmpdir.path().join("out.txt");

    fs::write(&input, b"hello").unwrap();

    let outcome = reflink_or_copy(&input, &out).unwrap();
    assert!(outcome == ReflinkOutcome::Reflinked || !must_succeed);

    assert_eq!(fs::read(&out).unwrap(), b"hello");

    assert_eq!(
        input.metadata().unwrap().permissions(),
        out.metadata().unwrap().permissions()
    );
}

#[test]
fn reflink_or_copy_missing_src_is_not_created() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("missing.txt");

    let err = reflink_or_copy(&path, &path).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::NotFound);
    assert!(!path.exists());
}

#[test]
fn reflink_or_copy_existing_dest() {
    let tmpdir = tempdir().unwrap();
    let input = tmpdir.path().join("in.txt");
    let out = tmpdir.path().join("out.txt");

    fs::write(&input, b"new").unwrap();
    fs::write(&out, b"old").unwrap();

    let err = reflink_or_copy(&input, &out).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::AlreadyExists, "{:?}", err);
    assert_eq!(fs::read(&out).unwrap(), b"old");
}

#[cfg(target_os = "linux")]
#[test]
fn reflink_or_copy_src_is_not_a_file() {
    let tmpdir = tempdir().unwrap();
    let out = tmpdir.path().join("out");

    // Copying /dev/zero would never end.
    for input in [tmpdir.path(), Path::new("/dev/zero")] {
        let err = reflink_or_copy(input, &out).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput, "{:?}", err);
        assert!(!out.exists());
    }
}

/// Create `from` and `to` in a new [`test_dir`].
fn overwrite_dir() -> (
    tempfile::TempDir,
    bool,
    std::path::PathBuf,
    std::path::PathBuf,
) {
    let (dir, must_succeed) = test_dir();
    let from = dir.path().join("from");
    let to = dir.path().join("to");
    fs::write(&from, b"new").unwrap();
    fs::write(&to, b"old").unwrap();
    (dir, must_succeed, from, to)
}

/// Check that no temporary file is left in `dir`.
fn assert_no_temp(dir: &tempfile::TempDir) {
    for entry in fs::read_dir(dir.path()).unwrap() {
        let name = entry.unwrap().file_name().into_string().unwrap();
        assert!(!name.starts_with(".reflink"), "{}", name);
    }
}

#[test]
fn overwrite_existing_dest() {
    let (dir, must_succeed, from, to) = overwrite_dir();
    let link = dir.path().join("link");
    fs::hard_link(&to, &link).unwrap();

    reflink_or_copy_overwrite(&from, &to).unwrap();
    assert_eq!(fs::read(&to).unwrap(), b"new");
    // `to` is a new file.
    assert_eq!(fs::read(&link).unwrap(), b"old");
    assert_no_temp(&dir);

    match reflink_overwrite(&from, &link) {
        Ok(()) => assert_eq!(fs::read(&link).unwrap(), b"new"),
        Err(err) => {
            assert!(!must_succeed, "{:?}", err);
            assert_eq!(fs::read(&link).unwrap(), b"old");
        }
    }
    assert_no_temp(&dir);
}

#[test]
fn overwrite_missing_dest() {
    let (dir, _, from, to) = overwrite_dir();
    fs::remove_file(&to).unwrap();

    reflink_or_copy_overwrite(&from, &to).unwrap();
    assert_eq!(fs::read(&to).unwrap(), b"new");
    assert_no_temp(&dir);
}

#[test]
fn overwrite_with_itself() {
    let (dir, _, from, _) = overwrite_dir();

    reflink_or_copy_overwrite(&from, &from).unwrap();
    assert_eq!(fs::read(&from).unwrap(), b"new");
    assert_no_temp(&dir);
}

#[test]
fn overwrite_errors() {
    let (dir, _, from, to) = overwrite_dir();

    let err = reflink_or_copy_overwrite(dir.path().join("missing"), &to).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::NotFound, "{:?}", err);
    let err = reflink_or_copy_overwrite(dir.path(), &to).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput, "{:?}", err);
    assert_eq!(fs::read(&to).unwrap(), b"old");

    // The rename fails.
    let to_dir = dir.path().join("dir");
    fs::create_dir(&to_dir).unwrap();
    reflink_or_copy_overwrite(&from, &to_dir).unwrap_err();
    assert!(to_dir.is_dir());
    assert_no_temp(&dir);
}

#[test]
fn overwrite_read_only_dest() {
    let (dir, _, from, to) = overwrite_dir();
    let mut permissions = fs::metadata(&to).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&to, permissions).unwrap();

    let res = reflink_or_copy_overwrite(&from, &to);
    if cfg!(windows) {
        let err = res.unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied, "{:?}", err);
        assert_eq!(fs::read(&to).unwrap(), b"old");
    } else {
        res.unwrap();
        assert_eq!(fs::read(&to).unwrap(), b"new");
    }
    assert_no_temp(&dir);
}

#[cfg(unix)]
#[test]
fn overwrite_symlink() {
    let (dir, _, from, to) = overwrite_dir();
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&to, &link).unwrap();

    reflink_or_copy_overwrite(&from, &link).unwrap();
    assert!(fs::symlink_metadata(&link).unwrap().is_file());
    assert_eq!(fs::read(&link).unwrap(), b"new");
    assert_eq!(fs::read(&to).unwrap(), b"old");
}
