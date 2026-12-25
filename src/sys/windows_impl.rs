use super::utility::{AutoRemovedFile, log_fallback};
use crate::{ReflinkOutcome, ReflinkSupport};
use std::num::NonZeroU64;

use std::{
    ffi::c_void,
    fs::{File, Metadata},
    io,
    mem::{self, MaybeUninit},
    os::windows::{
        ffi::OsStrExt,
        fs::MetadataExt,
        io::{AsHandle, AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle, RawHandle},
    },
    path::Path,
    ptr,
};

use windows_sys::Win32::{
    Foundation::{HANDLE, MAX_PATH},
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_SPARSE_FILE, FILE_ID_INFO, FileIdInfo,
        GetFileInformationByHandle, GetFileInformationByHandleEx, GetFileSizeEx,
        GetVolumeInformationByHandleW, GetVolumeInformationW, GetVolumeNameForVolumeMountPointW,
        GetVolumePathNameW,
    },
    System::{
        IO::DeviceIoControl,
        Ioctl::{
            DUPLICATE_EXTENTS_DATA, FSCTL_DUPLICATE_EXTENTS_TO_FILE,
            FSCTL_GET_INTEGRITY_INFORMATION, FSCTL_GET_INTEGRITY_INFORMATION_BUFFER,
            FSCTL_SET_INTEGRITY_INFORMATION, FSCTL_SET_INTEGRITY_INFORMATION_BUFFER,
            FSCTL_SET_SPARSE,
        },
        Memory::{
            CreateFileMappingW, FILE_MAP_READ, FlushViewOfFile, MEMORY_MAPPED_VIEW_ADDRESS,
            MapViewOfFile, PAGE_READONLY, UnmapViewOfFile,
        },
        SystemInformation::{GetSystemInfo, SYSTEM_INFO},
        SystemServices::FILE_SUPPORTS_BLOCK_REFCOUNTING,
    },
};

/// Converts the `BOOL` returned by win32 functions into `io::Result`.
fn cvt(ret: i32) -> io::Result<()> {
    if ret == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

pub fn reflink(from: &Path, to: &Path) -> io::Result<()> {
    reflink_file_to_path(&File::open(from)?, to)
}

pub fn reflink_or_copy(from: &Path, to: &Path) -> io::Result<ReflinkOutcome> {
    let from_file = File::open(from)?;
    let metadata = from_file.metadata()?;
    let dest = AutoRemovedFile::create_new(to)?;

    match reflink_file_with_metadata(&from_file, &metadata, dest.as_inner_file()) {
        Ok(()) => dest
            .persist_with_same_permission_as(&metadata)
            .map(|()| ReflinkOutcome::Reflinked),
        Err(err) => {
            log_fallback(&err);
            dest.persist_copy_of(from)
        }
    }
}

pub fn reflink_file_to_path(from: &File, to: &Path) -> io::Result<()> {
    let metadata = from.metadata()?;
    let dest = AutoRemovedFile::create_new(to)?;
    reflink_file_with_metadata(from, &metadata, dest.as_inner_file())?;

    dest.persist_with_same_permission_as(&metadata)
}

#[cfg(feature = "cap-std")]
pub fn reflink_file_to_dir(from: &File, dir: &cap_std::fs::Dir, to: &Path) -> io::Result<()> {
    let metadata = from.metadata()?;
    let dest = AutoRemovedFile::create_new_in(dir, to)?;
    reflink_file_with_metadata(from, &metadata, dest.as_inner_file())?;

    dest.persist_with_same_permission_as(&metadata)
}

/// Reflink the whole content of `src` into `dest`.
///
/// `dest` must be opened for writing, and is truncated / extended to the
/// length of `src`. It must also be opened for reading if its integrity
/// setting differs from that of `src`.
pub fn reflink_file(src: &File, dest: &File) -> io::Result<()> {
    reflink_file_with_metadata(src, &src.metadata()?, dest)
}

/// [`reflink_file`] for callers which already have the metadata of `src`.
pub(super) fn reflink_file_with_metadata(
    src: &File,
    src_metadata: &Metadata,
    dest: &File,
) -> io::Result<()> {
    // `dest` is not touched if this fails.
    check_volumes(src, dest)?;
    let dest_is_sparse = dest.metadata().is_ok_and(|m| is_sparse(&m));

    clone_file(src, src_metadata, dest).inspect_err(|_| {
        // Best effort: don't leave `dest` sparse if it was not.
        if !dest_is_sparse {
            let _ = dest.unset_sparse();
        }
    })
}

/// Fails if `src` is known to be on a file system without block cloning, such
/// as NTFS, or on another volume than `dest`.
fn check_volumes(src: &File, dest: &File) -> io::Result<()> {
    // If the volume cannot be queried, e.g. on a network share, let the clone
    // itself fail.
    let Ok((src_serial, src_flags)) = volume_information(src) else {
        return Ok(());
    };
    if src_flags & FILE_SUPPORTS_BLOCK_REFCOUNTING == 0 {
        return Err(io::ErrorKind::Unsupported.into());
    }

    match volume_information(dest) {
        Ok((dest_serial, _)) if dest_serial != src_serial => {
            Err(io::ErrorKind::CrossesDevices.into())
        }
        _ => Ok(()),
    }
}

/// Returns the serial number and the `FileSystemFlags` of the volume `file` is on.
fn volume_information(file: &File) -> io::Result<(u32, u32)> {
    let mut serial = 0;
    let mut flags = 0;
    cvt(unsafe {
        GetVolumeInformationByHandleW(
            file.as_raw_handle() as HANDLE,
            ptr::null_mut(),
            0,
            &mut serial,
            ptr::null_mut(),
            &mut flags,
            ptr::null_mut(),
            0,
        )
    })?;
    Ok((serial, flags))
}

/// The serial number of the volume `file` is on, and the id of `file` in it.
pub(super) fn file_id(file: &File) -> io::Result<(u64, u128)> {
    let handle = file.as_raw_handle() as HANDLE;

    let mut info = MaybeUninit::<FILE_ID_INFO>::uninit();
    // SAFETY: FileIdInfo writes a FILE_ID_INFO.
    let ret = cvt(unsafe {
        GetFileInformationByHandleEx(
            handle,
            FileIdInfo,
            info.as_mut_ptr().cast(),
            mem::size_of::<FILE_ID_INFO>() as u32,
        )
    });
    if ret.is_ok() {
        // SAFETY: the call succeeded and filled in the whole struct.
        let info = unsafe { info.assume_init() };
        return Ok((
            info.VolumeSerialNumber,
            u128::from_le_bytes(info.FileId.Identifier),
        ));
    }

    // Not all file systems, e.g. FAT, support FILE_ID_INFO.
    let mut info = MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::uninit();
    cvt(unsafe { GetFileInformationByHandle(handle, info.as_mut_ptr()) })?;
    // SAFETY: the call succeeded and filled in the whole struct.
    let info = unsafe { info.assume_init() };
    Ok((
        info.dwVolumeSerialNumber.into(),
        (u128::from(info.nFileIndexHigh) << 32) | u128::from(info.nFileIndexLow),
    ))
}

fn clone_file(src: &File, src_metadata: &Metadata, dest: &File) -> io::Result<()> {
    // Inspired by https://github.com/0xbadfca11/reflink/blob/master/reflink.cpp
    let src_file_size = src_metadata.file_size();
    let src_is_sparse = is_sparse(src_metadata);

    // Set the destination to be sparse while we clone.
    // Important to avoid allocating zero-backed real storage when cloning
    // below which will just be released when cloning file extents.
    dest.set_sparse()?;

    let src_integrity_info = src.get_integrity_information()?;
    let cluster_size = NonZeroU64::new(src_integrity_info.ClusterSizeInBytes.into());
    if let Some(cluster_size) = cluster_size {
        if !matches!(cluster_size.get(), 0x1000 | 0x10000) {
            return Err(io::Error::other(
                "Cluster size of source must either be 4K or 64K (restricted by ReFS)",
            ));
        }
        // ReFS only clones between files with the same integrity setting, and a
        // new file inherits the setting of its directory.
        let mut dest_integrity_info = FSCTL_SET_INTEGRITY_INFORMATION_BUFFER {
            ChecksumAlgorithm: src_integrity_info.ChecksumAlgorithm,
            Reserved: src_integrity_info.Reserved,
            Flags: src_integrity_info.Flags,
        };

        // Ignore the error, the clone still works if the settings already match.
        if let Err(_e) = dest.set_integrity_information(&mut dest_integrity_info) {
            #[cfg(feature = "tracing")]
            tracing::warn!(
                ?_e,
                "Failed to set integrity information, the clone fails if it differs from the source"
            );
        }
    }

    // The destination must be large enough to hold the data. The length to clone is rounded up to a
    // cluster boundary below, so it can go past the end of both files. ReFS allows that within the
    // last cluster, see `test_reflink_unaligned_file`.
    dest.set_len(src_file_size)?;

    // We must end at a cluster boundary
    let total_copy_len = match cluster_size {
        Some(cluster_size) => src_file_size.next_multiple_of(cluster_size.get()),
        None => src_file_size,
    };

    reflink_block(
        src.as_handle(),
        0,
        dest.as_handle(),
        0,
        total_copy_len,
        cluster_size,
    )?;
    if !src_is_sparse {
        dest.unset_sparse()?;
    }

    Ok(())
}

fn is_sparse(metadata: &Metadata) -> bool {
    metadata.file_attributes() & FILE_ATTRIBUTE_SPARSE_FILE != 0
}

/// Additional functionality for windows files, needed for reflink
trait FileExt {
    fn set_sparse(&self) -> io::Result<()>;
    fn unset_sparse(&self) -> io::Result<()>;
    fn get_integrity_information(&self) -> io::Result<FSCTL_GET_INTEGRITY_INFORMATION_BUFFER>;
    fn set_integrity_information(
        &self,
        integrity_info: &mut FSCTL_SET_INTEGRITY_INFORMATION_BUFFER,
    ) -> io::Result<()>;
}

impl FileExt for File {
    fn set_sparse(&self) -> io::Result<()> {
        // SAFETY: FSCTL_SET_SPARSE optionally takes a FILE_SET_SPARSE_BUFFER
        // and has no output.
        unsafe { device_io_control(self.as_handle(), FSCTL_SET_SPARSE, &()) }
    }

    fn unset_sparse(&self) -> io::Result<()> {
        let sparse_flag: u32 = 0;
        // SAFETY: FSCTL_SET_SPARSE reads `SetSparse: BOOLEAN` from the first
        // byte of the input and has no output.
        unsafe { device_io_control(self.as_handle(), FSCTL_SET_SPARSE, &sparse_flag) }
    }

    fn get_integrity_information(&self) -> io::Result<FSCTL_GET_INTEGRITY_INFORMATION_BUFFER> {
        // SAFETY: FSCTL_GET_INTEGRITY_INFORMATION has no input and writes a
        // FSCTL_GET_INTEGRITY_INFORMATION_BUFFER.
        unsafe { device_io_control(self.as_handle(), FSCTL_GET_INTEGRITY_INFORMATION, &()) }
    }

    fn set_integrity_information(
        &self,
        integrity_info: &mut FSCTL_SET_INTEGRITY_INFORMATION_BUFFER,
    ) -> io::Result<()> {
        // SAFETY: FSCTL_SET_INTEGRITY_INFORMATION reads a
        // FSCTL_SET_INTEGRITY_INFORMATION_BUFFER and has no output.
        unsafe {
            device_io_control(
                self.as_handle(),
                FSCTL_SET_INTEGRITY_INFORMATION,
                integrity_info,
            )
        }
    }
}

/// Checks whether reflink is supported on the filesystem for the specified source and target paths.
///
/// This function verifies that both paths are on the same volume and that the filesystem supports
/// reflink.
pub fn check_reflink_support(
    from: impl AsRef<Path>,
    to: impl AsRef<Path>,
) -> io::Result<ReflinkSupport> {
    let from_volume = get_volume_path(from)?;
    let to_volume = get_volume_path(to)?;

    let from_guid = get_volume_guid_path(&from_volume)?;
    let to_guid = get_volume_guid_path(&to_volume)?;
    if from_guid != to_guid {
        // The source and destination files must be on the same volume
        return Ok(ReflinkSupport::NotSupported);
    }

    let volume_flags = get_volume_flags(&from_volume)?;
    if volume_flags & FILE_SUPPORTS_BLOCK_REFCOUNTING != 0 {
        Ok(ReflinkSupport::Supported)
    } else {
        Ok(ReflinkSupport::NotSupported)
    }
}

/// A wrapper function for
/// [GetVolumePathNameW](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-getvolumepathnamew)
/// that retrieves the volume mount point where the specified path is mounted.
fn get_volume_path(path: impl AsRef<Path>) -> io::Result<Vec<u16>> {
    let path_wide: Vec<u16> = path
        .as_ref()
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    let mut volume_name_buffer = vec![0u16; MAX_PATH as usize];

    cvt(unsafe {
        GetVolumePathNameW(
            path_wide.as_ptr(),
            volume_name_buffer.as_mut_ptr(),
            volume_name_buffer.len() as u32,
        )
    })?;

    if let Some(pos) = volume_name_buffer.iter().position(|&c| c == 0) {
        volume_name_buffer.truncate(pos);
    }

    Ok(volume_name_buffer)
}

/// A wrapper function for
/// [GetVolumeNameForVolumeMountPointW](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-getvolumenameforvolumemountpointw)
/// that retrieves a volume GUID path for the volume that is associated with the specified volume
/// mount point (drive letter, volume GUID path, or mounted folder).
fn get_volume_guid_path(volume_path_w: &[u16]) -> io::Result<Vec<u16>> {
    let mut volume_guid_path = vec![0u16; 50usize];
    cvt(unsafe {
        GetVolumeNameForVolumeMountPointW(
            volume_path_w.as_ptr(),
            volume_guid_path.as_mut_ptr(),
            volume_guid_path.len() as u32,
        )
    })?;

    if let Some(pos) = volume_guid_path.iter().position(|&c| c == 0) {
        volume_guid_path.truncate(pos);
    }

    Ok(volume_guid_path)
}

/// A wrapper function for
/// [GetVolumeInformationW](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-getvolumeinformationw)
/// that returns `FileSystemFlags`.
fn get_volume_flags(volume_path_w: &[u16]) -> io::Result<u32> {
    let mut file_system_flags = 0u32;

    cvt(unsafe {
        GetVolumeInformationW(
            volume_path_w.as_ptr(),
            ptr::null_mut(),
            0,
            ptr::null_mut(),
            ptr::null_mut(),
            &mut file_system_flags,
            ptr::null_mut(),
            0,
        )
    })?;

    Ok(file_system_flags)
}

pub(crate) fn reflink_block(
    from: BorrowedHandle<'_>,
    from_offset: u64,
    to: BorrowedHandle<'_>,
    to_offset: u64,
    src_length: u64,
    cluster_size: Option<NonZeroU64>,
) -> io::Result<()> {
    const GB: u64 = 1024u64 * 1024 * 1024;
    const MAX_REFS_CLUSTER_SIZE: u64 = 64 * 1024;

    // Must be smaller than 4GB; This is always a multiple of ClusterSize
    let max_io_size = 4u64 * GB
        - cluster_size
            .map(NonZeroU64::get)
            .unwrap_or(MAX_REFS_CLUSTER_SIZE);

    // Best effort: a source that cannot be flushed is cloned without the flush.
    if let Err(_e) = flush_source(from, from_offset, src_length) {
        #[cfg(feature = "tracing")]
        tracing::warn!(?_e, "Failed to flush the source before cloning it");
    }

    let mut bytes_copied = 0;
    while bytes_copied < src_length {
        let bytes_to_copy = max_io_size.min(src_length - bytes_copied);
        if let Some(cluster_size) = cluster_size {
            debug_assert_eq!(bytes_to_copy % cluster_size, 0);
            debug_assert_eq!(bytes_copied % cluster_size, 0);
        }

        duplicate_extent_to_file(
            from,
            from_offset + bytes_copied,
            to,
            to_offset + bytes_copied,
            bytes_to_copy,
        )?;

        bytes_copied += bytes_to_copy;
    }

    Ok(())
}

/// Writes the cached data of `file` in `offset..offset + len` to disk.
///
/// ReFS can report success for `FSCTL_DUPLICATE_EXTENTS_TO_FILE` and still give
/// the target zeros where the source has cached data that is not on disk yet.
/// This happens when other threads or processes clone the same source at the
/// same time, for example right after the source was written.
/// See <https://github.com/microsoft/CopyOnWrite/issues/12>.
///
/// `FlushFileBuffers` needs a handle with write access. Flushing a read-only view
/// of the file needs only read access, which the clone needs anyway.
fn flush_source(file: BorrowedHandle<'_>, offset: u64, len: u64) -> io::Result<()> {
    // Bounds the address space a view takes, which matters for 32-bit processes.
    // A multiple of the allocation granularity, so every view starts on one.
    const MAX_VIEW_LEN: u64 = 64 * 1024 * 1024;

    let mut file_len = 0;
    cvt(unsafe { GetFileSizeEx(file.as_raw_handle() as HANDLE, &mut file_len) })?;
    // A view cannot extend past the end of the file, and the range to clone often does.
    // This also skips empty files, which cannot be mapped.
    let end = offset.saturating_add(len).min(file_len as u64);
    if end <= offset {
        return Ok(());
    }

    let mapping = FileMapping::read_only(file)?;
    let mut view_start = offset - offset % allocation_granularity();
    while view_start < end {
        let view_len = (end - view_start).min(MAX_VIEW_LEN);
        mapping.view(view_start, view_len as usize)?.flush()?;
        view_start += view_len;
    }
    Ok(())
}

/// A view must start at a multiple of this.
fn allocation_granularity() -> u64 {
    let mut info = MaybeUninit::<SYSTEM_INFO>::uninit();
    // SAFETY: GetSystemInfo always fills in the whole struct.
    let info = unsafe {
        GetSystemInfo(info.as_mut_ptr());
        info.assume_init()
    };
    info.dwAllocationGranularity.into()
}

/// A read-only file mapping object.
struct FileMapping(OwnedHandle);

impl FileMapping {
    fn read_only(file: BorrowedHandle<'_>) -> io::Result<Self> {
        let handle = unsafe {
            CreateFileMappingW(
                file.as_raw_handle() as HANDLE,
                ptr::null(),
                PAGE_READONLY,
                0,
                0,
                ptr::null(),
            )
        };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `handle` is a new, valid handle that nothing else owns.
        Ok(Self(unsafe {
            OwnedHandle::from_raw_handle(handle as RawHandle)
        }))
    }

    fn view(&self, offset: u64, len: usize) -> io::Result<MappedView> {
        let address = unsafe {
            MapViewOfFile(
                self.0.as_raw_handle() as HANDLE,
                FILE_MAP_READ,
                (offset >> 32) as u32,
                offset as u32,
                len,
            )
        };
        if address.Value.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(MappedView { address, len })
    }
}

/// A mapped view of a file, unmapped on drop.
struct MappedView {
    address: MEMORY_MAPPED_VIEW_ADDRESS,
    len: usize,
}

impl MappedView {
    fn flush(&self) -> io::Result<()> {
        cvt(unsafe { FlushViewOfFile(self.address.Value, self.len) })
    }
}

impl Drop for MappedView {
    fn drop(&mut self) {
        if let Err(_e) = cvt(unsafe { UnmapViewOfFile(self.address) }) {
            #[cfg(feature = "tracing")]
            tracing::warn!(?_e, "Failed to unmap the view of the source");
        }
    }
}

fn duplicate_extent_to_file(
    from: BorrowedHandle<'_>,
    from_offset: u64,
    to: BorrowedHandle<'_>,
    to_offset: u64,
    src_length: u64,
) -> io::Result<()> {
    let dup_extent = DUPLICATE_EXTENTS_DATA {
        FileHandle: from.as_raw_handle() as HANDLE,
        SourceFileOffset: from_offset as i64,
        TargetFileOffset: to_offset as i64,
        ByteCount: src_length as i64,
    };

    // SAFETY: FSCTL_DUPLICATE_EXTENTS_TO_FILE reads a DUPLICATE_EXTENTS_DATA
    // (whose `FileHandle` is borrowed from `from`) and has no output.
    unsafe { device_io_control(to, FSCTL_DUPLICATE_EXTENTS_TO_FILE, &dup_extent) }
}

/// Synchronous [DeviceIoControl] with a typed input and output buffer.
///
/// Returns an error if the call fails or if it did not write a whole `O`.
///
/// # Safety
///
/// `code` must be a control code that reads at most an `I` from its input
/// buffer, writes at most an `O` to its output buffer (`()` for "no buffer"),
/// does not dereference any pointer stored in them, and for which every
/// fully written `O` is valid.
///
/// [DeviceIoControl]: https://learn.microsoft.com/en-us/windows/win32/api/ioapiset/nf-ioapiset-deviceiocontrol
unsafe fn device_io_control<I, O>(
    handle: BorrowedHandle<'_>,
    code: u32,
    input: &I,
) -> io::Result<O> {
    fn buf_len<T>() -> u32 {
        mem::size_of::<T>().try_into().unwrap()
    }
    fn buf_ptr<T>(ptr: *mut T) -> *mut c_void {
        if mem::size_of::<T>() == 0 {
            ptr::null_mut()
        } else {
            ptr.cast()
        }
    }

    let mut output = MaybeUninit::<O>::uninit();
    // lpBytesReturned must not be null when lpOverlapped is null.
    let mut bytes_returned = 0u32;

    // SAFETY: both buffers are valid for their sizes and `handle` is a live
    // handle; the caller guarantees `code` matches `I` and `O`.
    cvt(unsafe {
        DeviceIoControl(
            handle.as_raw_handle() as HANDLE,
            code,
            buf_ptr(input as *const I as *mut I),
            buf_len::<I>(),
            buf_ptr(output.as_mut_ptr()),
            buf_len::<O>(),
            &mut bytes_returned,
            ptr::null_mut(),
        )
    })?;

    if bytes_returned != buf_len::<O>() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "DeviceIoControl returned a truncated output buffer",
        ));
    }

    // SAFETY: the call succeeded and wrote all `size_of::<O>()` bytes, which
    // the caller guarantees forms a valid `O`.
    Ok(unsafe { output.assume_init() })
}

#[cfg(test)]
mod test {
    use super::*;
    use std::{io::Write, os::windows::fs::OpenOptionsExt};
    use windows_sys::Win32::{
        Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS,
        System::Ioctl::{CHECKSUM_TYPE_CRC32, CHECKSUM_TYPE_NONE},
    };

    #[test]
    fn test_get_volume_path_is_same() -> io::Result<()> {
        let src_volume_path = get_volume_path("./src")?;
        let tests_volume_path = get_volume_path("./tests")?;
        assert_eq!(src_volume_path, tests_volume_path);

        Ok(())
    }

    #[test]
    fn test_get_volume_guid() -> io::Result<()> {
        let volume_path = get_volume_path(".")?;

        let re = regex::Regex::new(r"\\\\\?\\Volume\{.{8}-.{4}-.{4}-.{4}-.{12}\}\\").unwrap();
        let volume_guid = get_volume_guid_path(&volume_path)?;
        let volume_guid = String::from_utf16(&volume_guid).unwrap();
        assert!(re.is_match(&volume_guid));

        Ok(())
    }

    #[test]
    fn test_get_volume_flags() -> io::Result<()> {
        let volume_path = get_volume_path(".")?;
        let volume_flags = get_volume_flags(&volume_path)?;
        assert!(volume_flags > 0);
        Ok(())
    }

    #[test]
    fn test_flush_source() -> io::Result<()> {
        let dir = tempfile::tempdir()?;

        let empty = dir.path().join("empty");
        std::fs::write(&empty, b"")?;
        flush_source(File::open(&empty)?.as_handle(), 0, 4096)?;

        // A read-only file opened for reading only can still be flushed.
        let path = dir.path().join("data");
        let len = 1024 * 1024 + 1;
        std::fs::write(&path, vec![1u8; len])?;
        let mut permissions = std::fs::metadata(&path)?.permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&path, permissions)?;
        let file = File::open(&path)?;
        let file = file.as_handle();

        let len = len as u64;
        flush_source(file, 0, len)?;
        // Not on an allocation granularity boundary.
        flush_source(file, 100_000, 200_000)?;
        // Ends past the end of the file, as a range rounded up to the cluster size does.
        flush_source(file, 1024 * 1024, 64 * 1024)?;
        // Starts past the end of the file.
        flush_source(file, 2 * len, 4096)?;
        Ok(())
    }

    fn set_integrity(file: &File, checksum: u32) -> io::Result<()> {
        file.set_integrity_information(&mut FSCTL_SET_INTEGRITY_INFORMATION_BUFFER {
            ChecksumAlgorithm: checksum as u16,
            Reserved: 0,
            Flags: 0,
        })
    }

    fn integrity(path: &Path) -> io::Result<u32> {
        let info = File::open(path)?.get_integrity_information()?;
        Ok(info.ChecksumAlgorithm.into())
    }

    /// Clones a file with `src_checksum` to a folder whose new files inherit `folder_checksum`.
    fn check_integrity_is_copied(src_checksum: u32, folder_checksum: u32) -> io::Result<()> {
        const DATA: &[u8] = &[1; 100_000];

        // Set up in build.yml
        let refs = std::env::var_os("RUNNER_TEMP").expect("RUNNER_TEMP is not set");
        let dir = tempfile::tempdir_in(Path::new(&refs).join("refs1"))?;

        let src_path = dir.path().join("src");
        let mut src = File::options()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&src_path)?;
        set_integrity(&src, src_checksum)?;
        src.write_all(DATA)?;
        drop(src);
        assert_eq!(integrity(&src_path)?, src_checksum);

        let folder = dir.path().join("folder");
        std::fs::create_dir(&folder)?;
        let folder_handle = File::options()
            .read(true)
            .write(true)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(&folder)?;
        set_integrity(&folder_handle, folder_checksum)?;

        let check = |dest: &Path| {
            assert_eq!(integrity(dest)?, src_checksum);
            assert!(std::fs::read(dest)? == DATA);
            io::Result::Ok(())
        };

        let dest = folder.join("reflink");
        crate::reflink(&src_path, &dest)?;
        check(&dest)?;

        let dest = folder.join("reflink_or_copy");
        assert_eq!(
            crate::reflink_or_copy(&src_path, &dest)?,
            ReflinkOutcome::Reflinked
        );
        check(&dest)?;

        #[cfg(feature = "cap-std")]
        {
            let dir = cap_std::fs::Dir::open_ambient_dir(&folder, cap_std::ambient_authority())?;
            crate::reflink_file_to_dir(&File::open(&src_path)?, &dir, "reflink_file_to_dir")?;
            check(&folder.join("reflink_file_to_dir"))?;
        }

        // `reflink_file` also replaces a file that already has data.
        for (name, old_data) in [("empty", &[][..]), ("longer", &[2; 300_000])] {
            let dest_path = folder.join(name);
            std::fs::write(&dest_path, old_data)?;
            assert_eq!(integrity(&dest_path)?, folder_checksum);

            let dest = File::options().read(true).write(true).open(&dest_path)?;
            crate::reflink_file(&File::open(&src_path)?, &dest)?;
            drop(dest);
            check(&dest_path)?;
        }

        Ok(())
    }

    #[test]
    #[ignore]
    fn test_reflink_to_folder_without_integrity() -> io::Result<()> {
        check_integrity_is_copied(CHECKSUM_TYPE_CRC32, CHECKSUM_TYPE_NONE)
    }

    #[test]
    #[ignore]
    fn test_reflink_to_folder_with_integrity() -> io::Result<()> {
        check_integrity_is_copied(CHECKSUM_TYPE_NONE, CHECKSUM_TYPE_CRC32)
    }
}
