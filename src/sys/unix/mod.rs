use cfg_if::cfg_if;

cfg_if! {
    // ioctl_ficlone / FICLONERANGE are not available on SPARC platforms
    if #[cfg(all(any(target_os = "linux", target_os = "android"), not(any(target_arch = "sparc", target_arch = "sparc64"))))] {
        mod linux;
        pub use linux::{reflink, reflink_file, reflink_file_to_path, reflink_or_copy};
        #[cfg(feature = "cap-std")]
        pub use linux::reflink_file_to_dir;
        pub(crate) use linux::reflink_block;
    } else if #[cfg(any(target_os = "macos", target_os = "ios", target_os = "tvos", target_os = "watchos"))] {
        mod macos;
        pub use macos::{reflink, reflink_file_to_path, reflink_or_copy};
        #[cfg(feature = "cap-std")]
        pub use macos::reflink_file_to_dir;
        pub use super::reflink_file_not_supported as reflink_file;
        pub(crate) use super::reflink_block_not_supported as reflink_block;
    } else {
        pub use super::reflink_not_supported as reflink;
        pub use super::copy_only as reflink_or_copy;
        pub use super::reflink_file_not_supported as reflink_file;
        pub use super::reflink_file_to_path_not_supported as reflink_file_to_path;
        #[cfg(feature = "cap-std")]
        pub use super::reflink_file_to_dir_not_supported as reflink_file_to_dir;
        pub(crate) use super::reflink_block_not_supported as reflink_block;
    }
}
