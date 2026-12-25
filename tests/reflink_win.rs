#![cfg(windows)]

use reflink_copy::{
    check_reflink_support, reflink, reflink_or_copy, ReflinkBlockBuilder, ReflinkOp,
    ReflinkOutcome, ReflinkSupport,
};
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::num::NonZeroU64;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_SPARSE_FILE;

const FILE_SIZE: usize = 256 * 1024;
const FILENAME: &str = "test_file.dat";
const CLUSTER_SIZE: usize = 4 * 1024;

// paths are defined in build.yml

fn temp_dir() -> PathBuf {
    PathBuf::from(std::env::var("RUNNER_TEMP").expect("RUNNER_TEMP is not set"))
}
fn refs1_dir() -> PathBuf {
    temp_dir().join("refs1")
}
fn refs2_dir() -> PathBuf {
    temp_dir().join("refs2")
}
fn ntfs_dir() -> PathBuf {
    temp_dir().join("ntfs")
}

fn make_subfolder(folder: &Path, line: u32) -> std::io::Result<PathBuf> {
    let subfolder = folder.join(format!("subfolder_{line}"));
    std::fs::create_dir_all(&subfolder)?;
    Ok(subfolder)
}

fn create_test_file(path: &Path) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }

    let mut file = File::create(path)?;
    // Not zeros, which a file that is only extended has as well.
    file.write_all(&vec![1u8; FILE_SIZE])?;
    Ok(())
}

#[test]
#[ignore]
fn test_correct_deployment() {
    assert!(temp_dir().join("ntfs.vhdx").exists());
}

#[test]
#[ignore]
fn test_reflink_support_refs1_to_refs2() -> std::io::Result<()> {
    let result = check_reflink_support(refs1_dir(), refs2_dir())?;
    assert_eq!(result, ReflinkSupport::NotSupported);

    let from = make_subfolder(&refs1_dir(), line!())?;
    let to = make_subfolder(&refs2_dir(), line!())?;
    let result = check_reflink_support(from, to)?;
    assert_eq!(result, ReflinkSupport::NotSupported);
    Ok(())
}

#[test]
#[ignore]
fn test_reflink_support_ntfs_to_refs1() -> std::io::Result<()> {
    let result = check_reflink_support(ntfs_dir(), refs1_dir())?;
    assert_eq!(result, ReflinkSupport::NotSupported);

    let from = make_subfolder(&ntfs_dir(), line!())?;
    let to = make_subfolder(&refs1_dir(), line!())?;
    let result = check_reflink_support(from, to)?;
    assert_eq!(result, ReflinkSupport::NotSupported);
    Ok(())
}

#[test]
#[ignore]
fn test_reflink_support_refs1_to_ntfs() -> std::io::Result<()> {
    let result = check_reflink_support(refs1_dir(), ntfs_dir())?;
    assert_eq!(result, ReflinkSupport::NotSupported);

    let from = make_subfolder(&refs1_dir(), line!())?;
    let to = make_subfolder(&ntfs_dir(), line!())?;
    let result = check_reflink_support(from, to)?;
    assert_eq!(result, ReflinkSupport::NotSupported);
    Ok(())
}

#[test]
#[ignore]
fn test_reflink_support_refs1() -> std::io::Result<()> {
    let result = check_reflink_support(refs1_dir(), refs1_dir())?;
    assert_eq!(result, ReflinkSupport::Supported);

    let from = make_subfolder(&refs1_dir(), line!())?;
    let to = make_subfolder(&refs1_dir(), line!())?;
    let result = check_reflink_support(from, to)?;
    assert_eq!(result, ReflinkSupport::Supported);
    Ok(())
}

#[test]
#[ignore]
fn test_reflink_on_supported_config() -> std::io::Result<()> {
    let from = make_subfolder(&refs1_dir(), line!())?;
    let to = make_subfolder(&refs1_dir(), line!())?;
    create_test_file(&from.join(FILENAME))?;
    reflink(from.join(FILENAME), to.join(FILENAME))
}

#[test]
#[ignore]
fn test_reflink_on_unsupported_config() -> std::io::Result<()> {
    let from = make_subfolder(&refs1_dir(), line!())?;
    let to = make_subfolder(&refs2_dir(), line!())?;
    create_test_file(&from.join(FILENAME))?;
    let _ = reflink(from.join(FILENAME), to.join(FILENAME)).unwrap_err();
    Ok(())
}

#[test]
#[ignore]
fn test_reflink_or_copy_on_supported_config() -> std::io::Result<()> {
    let from = make_subfolder(&refs1_dir(), line!())?;
    let to = make_subfolder(&refs1_dir(), line!())?;
    create_test_file(&from.join(FILENAME))?;
    let result = reflink_or_copy(from.join(FILENAME), to.join(FILENAME))?;
    assert_eq!(result, ReflinkOutcome::Reflinked);
    Ok(())
}

#[test]
#[ignore]
fn test_reflink_or_copy_on_unsupported_config() -> std::io::Result<()> {
    for (from, to) in [(refs1_dir(), refs2_dir()), (ntfs_dir(), ntfs_dir())] {
        let from = make_subfolder(&from, line!())?.join(FILENAME);
        let to = make_subfolder(&to, line!())?.join(FILENAME);
        create_test_file(&from)?;
        let result = reflink_or_copy(&from, &to)?;
        assert_eq!(result, ReflinkOutcome::Copied(FILE_SIZE as u64));
        compare_files_eq(&from, &to)?;
    }
    Ok(())
}

#[test]
#[ignore]
fn test_reflink_file_on_supported_config() -> std::io::Result<()> {
    let from = make_subfolder(&refs1_dir(), line!())?.join(FILENAME);
    let to = make_subfolder(&refs1_dir(), line!())?.join(FILENAME);
    create_test_file(&from)?;

    let src = File::open(&from)?;
    let dest = File::create_new(&to)?;
    src.reflink(&dest)?;
    drop(src);
    drop(dest);

    compare_files_eq(&from, &to)
}

#[test]
#[ignore]
fn test_reflink_file_to_path_on_supported_config() -> std::io::Result<()> {
    let from = make_subfolder(&refs1_dir(), line!())?.join(FILENAME);
    let to = make_subfolder(&refs1_dir(), line!())?.join(FILENAME);
    create_test_file(&from)?;

    let src = File::open(&from)?;
    src.reflink(to.as_path())?;
    drop(src);

    compare_files_eq(&from, &to)
}

#[test]
#[ignore]
fn test_reflink_file_on_unsupported_config() -> std::io::Result<()> {
    for (from, to, kind) in [
        (refs1_dir(), refs2_dir(), ErrorKind::CrossesDevices),
        (ntfs_dir(), ntfs_dir(), ErrorKind::Unsupported),
    ] {
        let from = make_subfolder(&from, line!())?.join(FILENAME);
        let to = make_subfolder(&to, line!())?.join(FILENAME);
        create_test_file(&from)?;
        fs::write(&to, b"old")?;

        let src = File::open(&from)?;
        let dest = File::options().write(true).open(&to)?;
        let err = src.reflink(&dest).unwrap_err();
        assert_eq!(err.kind(), kind, "{err:?}");
        drop(dest);

        // The destination is untouched.
        assert_eq!(fs::read(&to)?, b"old");
        assert_eq!(
            fs::metadata(&to)?.file_attributes() & FILE_ATTRIBUTE_SPARSE_FILE,
            0
        );
    }
    Ok(())
}

#[test]
#[ignore]
fn test_failed_reflink_file_keeps_dest_sparse() -> std::io::Result<()> {
    let path = make_subfolder(&refs1_dir(), line!())?.join(FILENAME);
    create_test_file(&path)?;

    let src = File::open(&path)?;
    let dest = File::options().write(true).open(&path)?;
    set_sparse(&dest)?;
    // The ranges overlap.
    src.reflink(&dest).unwrap_err();
    drop(dest);

    assert_eq!(fs::read(&path)?, vec![1u8; FILE_SIZE]);
    assert_ne!(
        fs::metadata(&path)?.file_attributes() & FILE_ATTRIBUTE_SPARSE_FILE,
        0
    );
    Ok(())
}

#[derive(Clone, Copy)]
enum Source {
    Writable,
    ReadOnly,
}

#[derive(Clone, Copy)]
enum CloneWith {
    Reflink,
    ReflinkBlock,
}

fn clone_new_file(with: CloneWith, from: &Path, to: &Path, len: usize) -> std::io::Result<()> {
    match with {
        CloneWith::Reflink => reflink(from, to),
        CloneWith::ReflinkBlock => {
            let source = File::open(from)?;
            let destination = File::create_new(to)?;
            destination.set_len(len as u64)?;
            ReflinkBlockBuilder::new(&source, &destination, NonZeroU64::new(len as u64).unwrap())
                .reflink_block()
        }
    }
}

/// ReFS can return success for a clone of a source whose data is not on disk yet and leave zeros
/// in the target. Writing a file and at once cloning it from many threads, as a package manager
/// does when it links one store file into many projects, triggers this.
fn clone_new_files_from_many_threads(
    folder: &Path,
    source: Source,
    with: CloneWith,
) -> std::io::Result<()> {
    const ROUNDS: usize = 20;
    const THREADS: usize = 8;
    let sizes = match with {
        // `reflink` rounds the length up to the cluster size itself.
        CloneWith::Reflink => [CLUSTER_SIZE / 2, 3 * 1024 * 1024 + 1],
        // Multiples of 64 KiB, the largest ReFS cluster size, so the block is aligned on any volume.
        CloneWith::ReflinkBlock => [64 * 1024, 3 * 1024 * 1024],
    };
    for round in 0..ROUNDS {
        for size in sizes {
            let from = folder.join(format!("source_{round}_{size}.dat"));
            let data: Vec<u8> = (0..size).map(|i| (i % 251) as u8 + 1).collect();
            std::fs::write(&from, &data)?;
            if let Source::ReadOnly = source {
                let mut permissions = std::fs::metadata(&from)?.permissions();
                permissions.set_readonly(true);
                std::fs::set_permissions(&from, permissions)?;
            }

            let targets: Vec<PathBuf> = (0..THREADS)
                .map(|thread| folder.join(format!("target_{round}_{size}_{thread}.dat")))
                .collect();
            let from = &from;
            std::thread::scope(|scope| {
                let clones: Vec<_> = targets
                    .iter()
                    .map(|to| scope.spawn(move || clone_new_file(with, from, to, size)))
                    .collect();
                clones
                    .into_iter()
                    .try_for_each(|clone| clone.join().unwrap())
            })?;

            for to in &targets {
                let cloned = std::fs::read(to)?;
                let first_difference = cloned.iter().zip(&data).position(|(a, b)| a != b);
                assert_eq!(
                    (cloned.len(), first_difference),
                    (data.len(), None),
                    "{} differs from {}",
                    to.display(),
                    from.display()
                );
            }
        }
    }
    Ok(())
}

#[test]
#[ignore]
fn test_reflink_new_file_from_many_threads() -> std::io::Result<()> {
    let folder = make_subfolder(&refs1_dir(), line!())?;
    clone_new_files_from_many_threads(&folder, Source::Writable, CloneWith::Reflink)
}

#[test]
#[ignore]
fn test_reflink_new_read_only_file_from_many_threads() -> std::io::Result<()> {
    let folder = make_subfolder(&refs1_dir(), line!())?;
    clone_new_files_from_many_threads(&folder, Source::ReadOnly, CloneWith::Reflink)
}

#[test]
#[ignore]
fn test_reflink_block_new_file_from_many_threads() -> std::io::Result<()> {
    let folder = make_subfolder(&refs2_dir(), line!())?;
    clone_new_files_from_many_threads(&folder, Source::Writable, CloneWith::ReflinkBlock)
}

fn compare_files_eq(file1: &Path, file2: &Path) -> std::io::Result<()> {
    let mut f1 = File::open(file1)?;
    let mut f2 = File::open(file2)?;
    let block_size = f1.metadata()?.len().min(1024 * 1024) as usize;

    let mut buffer1 = vec![0; block_size];
    let mut buffer2 = vec![0; block_size];

    loop {
        let bytes_read1 = f1.read(&mut buffer1)?;
        let bytes_read2 = f2.read(&mut buffer2)?;
        assert_eq!(bytes_read1, bytes_read2);

        if bytes_read1 == 0 {
            break;
        }
        assert_eq!(&buffer1[..bytes_read1], &buffer2[..bytes_read1]);
    }

    Ok(())
}

#[test]
#[ignore]
fn test_reflink_block_whole_file() -> std::io::Result<()> {
    let num_clusters = 3;
    let data_size = CLUSTER_SIZE * num_clusters;

    let from = make_subfolder(&refs2_dir(), line!())?.join(FILENAME);
    let to = make_subfolder(&refs2_dir(), line!())?.join(FILENAME);

    let mut source_file = File::create_new(&from)?;

    let data: Vec<u8> = (1..=num_clusters)
        .flat_map(|i| vec![i as u8; CLUSTER_SIZE])
        .collect();
    source_file.write_all(&data)?;
    source_file.flush()?;
    assert_eq!(source_file.metadata()?.len(), data_size as u64);

    let mut dest_file = File::create_new(&to)?;

    dest_file.set_len(data_size as u64)?;
    ReflinkBlockBuilder::new(
        &source_file,
        &dest_file,
        NonZeroU64::new(data_size as u64).unwrap(),
    )
    .reflink_block()?;

    dest_file.flush()?;
    drop(source_file);
    drop(dest_file);

    compare_files_eq(&from, &to)?;
    Ok(())
}

#[test]
#[ignore]
fn test_reflink_block_6gb() -> std::io::Result<()> {
    let data_size = 6u64 * 1024 * 1024 * 1024;
    let from = make_subfolder(&refs2_dir(), line!())?.join(FILENAME);
    let to = make_subfolder(&refs2_dir(), line!())?.join(FILENAME);

    let mut source_file = File::create_new(&from)?;
    // The ReFS volume is much smaller than 6GB: on windows-latest, extending
    // a non-sparse file this much fails with "not enough space on the disk".
    set_sparse(&source_file)?;
    source_file.set_len(data_size as u64)?;
    // to make test faster, we don't write anything to the file
    source_file.flush()?;
    assert_eq!(source_file.metadata()?.len(), data_size as u64);

    let mut dest_file = File::create_new(&to)?;
    // A sparse source requires a sparse destination.
    set_sparse(&dest_file)?;

    dest_file.set_len(data_size as u64)?;
    ReflinkBlockBuilder::new(
        &source_file,
        &dest_file,
        NonZeroU64::new(data_size as u64).unwrap(),
    )
    .reflink_block()?;

    dest_file.flush()?;
    drop(source_file);
    drop(dest_file);

    compare_files_eq(&from, &to)?;
    Ok(())
}

fn set_sparse(file: &File) -> std::io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::{
        Foundation::HANDLE,
        System::{Ioctl::FSCTL_SET_SPARSE, IO::DeviceIoControl},
    };

    let mut bytes_returned = 0u32;
    let ret = unsafe {
        DeviceIoControl(
            file.as_raw_handle() as HANDLE,
            FSCTL_SET_SPARSE,
            std::ptr::null(),
            0,
            std::ptr::null_mut(),
            0,
            &mut bytes_returned,
            std::ptr::null_mut(),
        )
    };
    if ret == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[test]
#[ignore]
fn test_reflink_unaligned_file() -> std::io::Result<()> {
    let num_clusters = 3;
    let data_size = (CLUSTER_SIZE * num_clusters + 1) as u64;
    let aligned_data_size = (CLUSTER_SIZE * num_clusters + CLUSTER_SIZE) as u64;

    let from = make_subfolder(&refs2_dir(), line!())?.join(FILENAME);
    let to = make_subfolder(&refs2_dir(), line!())?.join(FILENAME);

    let mut source_file = File::create_new(&from)?;

    let data: Vec<u8> = (1..=num_clusters)
        .flat_map(|i| vec![i as u8; CLUSTER_SIZE])
        .collect();
    source_file.write_all(&data)?;
    source_file.write("+".as_bytes())?;
    source_file.flush()?;
    assert_eq!(source_file.metadata()?.len(), data_size);

    let mut dest_file = File::create_new(&to)?;
    dest_file.set_len(data_size)?;
    println!(
        "reflink {}:0 -> {}:0, block {data_size}",
        from.display(),
        to.display()
    );

    ReflinkBlockBuilder::new(
        &source_file,
        &dest_file,
        NonZeroU64::new(aligned_data_size as u64).unwrap(),
    )
    .reflink_block()?;

    dest_file.flush()?;
    drop(source_file);
    drop(dest_file);

    compare_files_eq(&from, &to)?;
    Ok(())
}

#[test]
#[ignore]
fn test_reflink_source_file() -> std::io::Result<()> {
    let num_clusters = 3;
    let data_size = (CLUSTER_SIZE * num_clusters) as u64;

    let from = make_subfolder(&refs2_dir(), line!())?.join(FILENAME);
    let mut source_file = File::create_new(&from)?;

    let data: Vec<u8> = (1..=num_clusters)
        .flat_map(|i| vec![i as u8; CLUSTER_SIZE])
        .collect();
    source_file.write_all(&data)?;
    source_file.flush()?;
    assert_eq!(source_file.metadata()?.len(), data_size);

    source_file.set_len(data_size * 2)?;
    println!(
        "reflink {}:0 -> {}:{data_size}, block {data_size}",
        from.display(),
        from.display()
    );
    ReflinkBlockBuilder::new(
        &source_file,
        &source_file,
        NonZeroU64::new(data_size as u64).unwrap(),
    )
    .to_offset(data_size as u64)
    .reflink_block()?;
    source_file.flush()?;
    assert_eq!(source_file.metadata()?.len(), data_size * 2);
    drop(source_file);

    let mut file = File::open(from)?;
    let mut buffer1 = vec![0u8; data_size as usize];
    let mut buffer2 = vec![0u8; data_size as usize];
    file.read_exact(buffer1.as_mut_slice())?;
    file.read_exact(buffer2.as_mut_slice())?;
    assert_eq!(buffer1, buffer2);
    Ok(())
}

#[test]
#[ignore]
fn test_reflink_block_reverse() -> std::io::Result<()> {
    let num_clusters = 3;
    let data_size = CLUSTER_SIZE * num_clusters;

    let from = make_subfolder(&refs2_dir(), line!())?.join(FILENAME);
    let to = make_subfolder(&refs2_dir(), line!())?.join(FILENAME);

    let mut source_file = File::create_new(&from)?;

    let data: Vec<Vec<u8>> = (1..=num_clusters)
        .map(|i| vec![i as u8; CLUSTER_SIZE])
        .collect();
    for cluster in &data {
        source_file.write_all(&cluster)?;
    }
    source_file.flush()?;
    assert_eq!(source_file.metadata()?.len(), data_size as u64);

    let mut dest_file = File::create_new(&to)?;

    dest_file.set_len(data_size as u64)?;

    for i in 0..num_clusters {
        let r = num_clusters - 1 - i;
        let from_offset = i * CLUSTER_SIZE;
        let to_offset = r * CLUSTER_SIZE;
        println!(
            "reflink {}:{from_offset} -> {}:{to_offset}, block {CLUSTER_SIZE}",
            from.display(),
            to.display()
        );
        ReflinkBlockBuilder::new(
            &source_file,
            &dest_file,
            NonZeroU64::new(CLUSTER_SIZE as u64).unwrap(),
        )
        .from_offset(from_offset as u64)
        .to_offset(to_offset as u64)
        .reflink_block()?;
    }
    dest_file.flush()?;
    drop(source_file);
    drop(dest_file);

    let mut dest_file = std::fs::OpenOptions::new().read(true).open(&to)?;

    let mut buf = vec![0; CLUSTER_SIZE];
    for i in num_clusters - 1..=0 {
        dest_file.read(buf.as_mut_slice())?;
        assert_eq!(buf, data[i as usize]);
    }

    Ok(())
}
