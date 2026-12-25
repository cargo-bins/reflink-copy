use std::{
    collections::hash_map::RandomState,
    fs,
    hash::{BuildHasher, Hasher},
    io,
    path::Path,
};

/// Creates a new file next to `to` using `create`, then renames it to `to`.
pub(crate) fn overwrite<T>(
    from: &Path,
    to: &Path,
    create: fn(&Path, &Path) -> io::Result<T>,
) -> io::Result<T> {
    // On Apple platforms a directory can be reflinked, but it can't replace a
    // file, and removing it on failure would have to be recursive.
    if !from.metadata()?.is_file() {
        return Err(crate::NotRegularFile(None).into());
    }
    if to.file_name().is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the destination has no file name",
        ));
    }

    // The name is only taken if somebody else uses the same scheme, so one try
    // is nearly always enough.
    let mut tries = 16;
    let (temp, res) = loop {
        let temp = to.with_file_name(format!(".reflink-{:016x}", random()));
        match create(from, &temp) {
            Ok(res) => break (temp, res),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists && tries > 1 => tries -= 1,
            Err(err) => return Err(err),
        }
    };

    if let Err(err) = fs::rename(&temp, to) {
        let _ = fs::remove_file(&temp);
        return Err(err);
    }
    Ok(res)
}

/// The keys of every [`RandomState`] are different, and random per thread.
fn random() -> u64 {
    RandomState::new().build_hasher().finish()
}
