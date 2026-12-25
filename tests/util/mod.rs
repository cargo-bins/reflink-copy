use tempfile::TempDir;

/// Create a temporary directory, and return whether reflink must succeed in it.
///
/// Set `REFLINK_COPY_TEST_DIR` to a directory on a file system supporting
/// reflink (e.g. btrfs or XFS on Linux) to require the reflink to succeed,
/// otherwise failing to reflink because of the file system is tolerated.
pub fn test_dir() -> (TempDir, bool) {
    match std::env::var_os("REFLINK_COPY_TEST_DIR") {
        Some(dir) => (tempfile::tempdir_in(dir).unwrap(), true),
        None => (tempfile::tempdir().unwrap(), false),
    }
}
