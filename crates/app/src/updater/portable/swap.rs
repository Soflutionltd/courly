use std::{fs, io, path::Path};

/// Windows permits moving a running executable, but not writing over it.
/// Keep one previous version beside it. Both renames stay on the same volume.
pub(super) fn activate(current: &Path, next: &Path) -> io::Result<()> {
    let previous = current.with_extension("exe.previous");
    fs::rename(current, &previous)?;
    if let Err(error) = fs::rename(next, current) {
        fs::rename(&previous, current).map_err(|restore| {
            io::Error::other(format!(
                "{error}. Restore {}: {restore}",
                previous.display()
            ))
        })?;
        return Err(error);
    }
    Ok(())
}
