use super::utility::AutoRemovedFile;
use crate::ReflinkSupport;
use std::num::NonZeroU64;

use std::{
    convert::TryInto,
    ffi::c_void,
    fs::File,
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
        GetFileSizeEx, GetVolumeInformationByHandleW, GetVolumeInformationW,
        GetVolumeNameForVolumeMountPointW, GetVolumePathNameW, FILE_ATTRIBUTE_SPARSE_FILE,
    },
    System::{
        Ioctl::{
            DUPLICATE_EXTENTS_DATA, FSCTL_DUPLICATE_EXTENTS_TO_FILE,
            FSCTL_GET_INTEGRITY_INFORMATION, FSCTL_GET_INTEGRITY_INFORMATION_BUFFER,
            FSCTL_SET_INTEGRITY_INFORMATION, FSCTL_SET_INTEGRITY_INFORMATION_BUFFER,
            FSCTL_SET_SPARSE,
        },
        Memory::{
            CreateFileMappingW, FlushViewOfFile, MapViewOfFile, UnmapViewOfFile, FILE_MAP_READ,
            MEMORY_MAPPED_VIEW_ADDRESS, PAGE_READONLY,
        },
        SystemInformation::{GetSystemInfo, SYSTEM_INFO},
        SystemServices::FILE_SUPPORTS_BLOCK_REFCOUNTING,
        IO::DeviceIoControl,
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

pub fn reflink_file_to_path(from: &File, to: &Path) -> io::Result<()> {
    let dest = AutoRemovedFile::create_new(to)?;
    reflink_file(from, dest.as_inner_file())?;

    dest.persist_with_same_permission_as(from)
}

#[cfg(feature = "cap-std")]
pub fn reflink_file_to_dir(from: &File, dir: &cap_std::fs::Dir, to: &Path) -> io::Result<()> {
    let dest = AutoRemovedFile::create_new_in(dir, to)?;
    reflink_file(from, dest.as_inner_file())?;

    dest.persist_with_same_permission_as(from)
}

/// Reflink the whole content of `src` into `dest`.
///
/// `dest` must be opened for writing, and is truncated / extended to the
/// length of `src`.
pub fn reflink_file(src: &File, dest: &File) -> io::Result<()> {
    // Inspired by https://github.com/0xbadfca11/reflink/blob/master/reflink.cpp
    let src_metadata = src.metadata()?;
    let src_file_size = src_metadata.file_size();
    let src_is_sparse = (src_metadata.file_attributes() & FILE_ATTRIBUTE_SPARSE_FILE) != 0;

    // Set the destination to be sparse while we clone.
    // Important to avoid allocating zero-backed real storage when cloning
    // below which will just be released when cloning file extents.
    dest.set_sparse()?;

    let src_integrity_info = src.get_integrity_information()?;
    let cluster_size: i64 = src_integrity_info.ClusterSizeInBytes.into();
    if cluster_size != 0 {
        if cluster_size != 4 * 1024 && cluster_size != 64 * 1024 {
            return Err(io::Error::new(
                io::ErrorKind::Other,
                "Cluster size of source must either be 4K or 64K (restricted by ReFS)",
            ));
        }
        // Copy over integrity information. Not sure if this is required.
        let mut dest_integrity_info = FSCTL_SET_INTEGRITY_INFORMATION_BUFFER {
            ChecksumAlgorithm: src_integrity_info.ChecksumAlgorithm,
            Reserved: src_integrity_info.Reserved,
            Flags: src_integrity_info.Flags,
        };

        // ignore the error if it fails, the clone will still work
        if let Err(_e) = dest.set_integrity_information(&mut dest_integrity_info) {
            #[cfg(feature = "tracing")]
            tracing::warn!(
                ?_e,
                "Failed to set integrity information (probably on DevDriver), but the clone still works"
            );
        }
    }

    // file_size must be sufficient to hold the data.
    // TODO test if the current implementation works:
    // Later on, we round up the bytes to copy in order to end at a cluster boundary.
    // This might very well result in us cloning past the file end.
    // Let's hope windows api sanitizes this, because otherwise a clean implementation is not really possible.
    dest.set_len(src_file_size)?;

    // We must end at a cluster boundary
    let total_copy_len: i64 = {
        if cluster_size == 0 {
            src_file_size.try_into().unwrap()
        } else {
            // Round to the next cluster size
            round_up(src_file_size.try_into().unwrap(), cluster_size)
        }
    };

    let cluster_size = if cluster_size != 0 {
        Some(NonZeroU64::new(cluster_size as u64).unwrap())
    } else {
        None
    };
    reflink_block(
        src.as_handle(),
        0,
        dest.as_handle(),
        0,
        total_copy_len as u64,
        cluster_size,
    )?;
    if !src_is_sparse {
        dest.unset_sparse()?;
    }

    Ok(())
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
    fn is_block_cloning_supported(&self) -> io::Result<bool>;

    fn as_win32_handle(&self) -> HANDLE;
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

    fn is_block_cloning_supported(&self) -> io::Result<bool> {
        let mut flags = 0u32;
        cvt(unsafe {
            GetVolumeInformationByHandleW(
                self.as_win32_handle(),
                ptr::null_mut(),
                0,
                ptr::null_mut(),
                ptr::null_mut(),
                &mut flags,
                ptr::null_mut(),
                0,
            )
        })?;
        Ok((flags & FILE_SUPPORTS_BLOCK_REFCOUNTING) != 0)
    }

    fn as_win32_handle(&self) -> HANDLE {
        self.as_raw_handle() as HANDLE
    }
}

impl FileExt for AutoRemovedFile<'_> {
    fn set_sparse(&self) -> io::Result<()> {
        self.as_inner_file().set_sparse()
    }

    fn unset_sparse(&self) -> io::Result<()> {
        self.as_inner_file().unset_sparse()
    }

    fn get_integrity_information(&self) -> io::Result<FSCTL_GET_INTEGRITY_INFORMATION_BUFFER> {
        self.as_inner_file().get_integrity_information()
    }

    fn set_integrity_information(
        &self,
        integrity_info: &mut FSCTL_SET_INTEGRITY_INFORMATION_BUFFER,
    ) -> io::Result<()> {
        self.as_inner_file()
            .set_integrity_information(integrity_info)
    }

    fn is_block_cloning_supported(&self) -> io::Result<bool> {
        self.as_inner_file().is_block_cloning_supported()
    }

    fn as_win32_handle(&self) -> HANDLE {
        self.as_inner_file().as_win32_handle()
    }
}

/// Rounds `num_to_round` to the next multiple of `multiple`
///
/// # Precondition
///  - `multiple` > 0
///  - `mutliple` is a power of 2
fn round_up(num_to_round: i64, multiple: i64) -> i64 {
    debug_assert!(multiple > 0);
    debug_assert_eq!((multiple & (multiple - 1)), 0);
    (num_to_round + multiple - 1) & -multiple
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
    let source = SourceMapping::new(from)
        .inspect_err(|_e| {
            #[cfg(feature = "tracing")]
            tracing::warn!(
                ?_e,
                "Failed to map the source to flush it before cloning it"
            );
        })
        .ok()
        .flatten();

    let mut bytes_copied = 0;
    while bytes_copied < src_length {
        let bytes_to_copy = max_io_size.min(src_length - bytes_copied);
        if let Some(cluster_size) = cluster_size {
            debug_assert_eq!(bytes_to_copy % cluster_size, 0);
            debug_assert_eq!(bytes_copied % cluster_size, 0);
        }

        if let Some(source) = &source {
            if let Err(_e) = source.flush(from_offset + bytes_copied, bytes_to_copy) {
                #[cfg(feature = "tracing")]
                tracing::warn!(?_e, "Failed to flush the source range before cloning it");
            }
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

/// A read-only mapping of a clone source, used to write its cached data to disk.
///
/// ReFS can report success for `FSCTL_DUPLICATE_EXTENTS_TO_FILE` and still give
/// the target zeros where the source has cached data that is not on disk yet.
/// This happens when other threads or processes clone the same source at the
/// same time, for example right after the source was written.
/// See <https://github.com/microsoft/CopyOnWrite/issues/12>.
///
/// `FlushFileBuffers` needs a handle with write access. Flushing a read-only view
/// of the file needs only read access, which the clone needs anyway.
struct SourceMapping {
    mapping: FileMapping,
    file_len: u64,
    allocation_granularity: u64,
}

impl SourceMapping {
    /// `None` for an empty file, which cannot be mapped and has nothing to flush.
    fn new(file: BorrowedHandle<'_>) -> io::Result<Option<Self>> {
        let mut file_len = 0;
        cvt(unsafe { GetFileSizeEx(file.as_raw_handle() as HANDLE, &mut file_len) })?;
        if file_len == 0 {
            return Ok(None);
        }
        Ok(Some(Self {
            mapping: FileMapping::read_only(file)?,
            file_len: file_len as u64,
            allocation_granularity: allocation_granularity(),
        }))
    }

    /// Writes the cached data in `offset..offset + len` to disk.
    fn flush(&self, offset: u64, len: u64) -> io::Result<()> {
        // Bounds the address space a view takes, which matters for 32-bit processes.
        // A multiple of the allocation granularity, so every view starts on one.
        const MAX_VIEW_LEN: u64 = 64 * 1024 * 1024;

        // A view cannot extend past the end of the file, and the range to clone often does.
        let end = offset.saturating_add(len).min(self.file_len);
        if end <= offset {
            return Ok(());
        }

        let mut view_start = offset - offset % self.allocation_granularity;
        while view_start < end {
            let view_len = (end - view_start).min(MAX_VIEW_LEN);
            self.mapping.view(view_start, view_len as usize)?.flush()?;
            view_start += view_len;
        }
        Ok(())
    }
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

    #[test]
    fn test_round_up() {
        assert_eq!(round_up(0, 2), 0);
        assert_eq!(round_up(1, 2), 2);
        assert_eq!(round_up(2, 2), 2);

        assert_eq!(round_up(15, 8), 16);
        assert_eq!(round_up(17, 8), 24);

        assert_eq!(round_up(100000, 4096), 102400);
        assert_eq!(round_up(100000, 65536), 131072);
    }

    #[test]
    #[should_panic]
    fn test_invalid_multiple_zero() {
        round_up(10, 0);
    }
    #[test]
    #[should_panic]
    fn test_invalid_multiple_non_power_of_two() {
        round_up(10, 3);
    }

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
    fn test_source_mapping_flush() -> io::Result<()> {
        let dir = tempfile::tempdir()?;

        let empty = dir.path().join("empty");
        std::fs::write(&empty, b"")?;
        assert!(SourceMapping::new(File::open(&empty)?.as_handle())?.is_none());

        // A read-only file opened for reading only can still be flushed.
        let path = dir.path().join("data");
        let len = 1024 * 1024 + 1;
        std::fs::write(&path, vec![1u8; len])?;
        let mut permissions = std::fs::metadata(&path)?.permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&path, permissions)?;
        let file = File::open(&path)?;
        let source = SourceMapping::new(file.as_handle())?.expect("a file with data is mapped");

        let len = len as u64;
        source.flush(0, len)?;
        // Not on an allocation granularity boundary.
        source.flush(100_000, 200_000)?;
        // Ends past the end of the file, as a range rounded up to the cluster size does.
        source.flush(1024 * 1024, 64 * 1024)?;
        // Starts past the end of the file.
        source.flush(2 * len, 4096)?;
        Ok(())
    }
}
