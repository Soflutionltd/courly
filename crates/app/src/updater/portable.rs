//! Signed portable ZIP. Read one known entry only, never extract arbitrary paths.
use std::io::{self, Cursor, Read, Write};
use std::path::Path;

mod swap;

pub(super) fn validate_url(version: &str, url: &str) -> Result<(), String> {
    let Some((major, minor, patch)) = super::parse_version(version) else {
        return Err("Invalid Windows update version".to_owned());
    };
    let expected = format!(
        "{}windows/courly-{version}-windows-x64-portable.zip",
        super::RELEASE_DOWNLOAD_PREFIX
    );
    if version != format!("{major}.{minor}.{patch}") || url != expected {
        return Err("Unexpected Windows update location".to_owned());
    }
    Ok(())
}

pub(super) fn replace(exe: &Path, archive: &[u8], version: &str) -> io::Result<()> {
    let parent = exe.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let mut zip = zip::ZipArchive::new(Cursor::new(archive))?;
    let name = format!("courly-{version}-windows-x64-portable/courly.exe");
    let file = zip.by_name(&name)?;
    let length = file.size();
    if !file.is_file() || !(2..=super::MAX_ARCHIVE_BYTES).contains(&length) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let stage = tempfile::tempdir_in(parent)?;
    let next = stage.path().join("courly.exe");
    let mut output = std::fs::File::create_new(&next)?;
    let mut input = file.take(length + 1);
    let mut magic = [0; 2];
    input.read_exact(&mut magic)?;
    if magic != *b"MZ" {
        return Err(io::ErrorKind::InvalidData.into());
    }
    output.write_all(&magic)?;
    if io::copy(&mut input, &mut output)? != length - 2 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    output.sync_all()?;
    drop(output);
    swap::activate(exe, &next)
}

#[cfg(windows)]
pub fn relaunch_after_exit() -> Result<(), String> {
    let exe = super::installed_bundle().ok_or_else(|| "No portable executable".to_owned())?;
    std::process::Command::new(exe)
        .arg("--wait-for-update-parent")
        .arg(std::process::id().to_string())
        .spawn()
        .map(|_| ())
        .map_err(|error| format!("relaunch: {error}"))
}

#[cfg(windows)]
pub(crate) fn wait_for_previous_process() {
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new("--wait-for-update-parent")) {
        return;
    }
    let Some(pid) = args.next().and_then(|v| v.to_str()?.parse::<u32>().ok()) else {
        return;
    };
    // SAFETY: this opens a wait-only handle to the previous process. The
    // old app may have exited already. Close our handle on every wait result.
    let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    if !handle.is_null() {
        // SAFETY: this handle is owned here and remains open until the wait ends.
        let status = unsafe { WaitForSingleObject(handle, 120_000) };
        // SAFETY: the handle has not been closed or transferred.
        unsafe { CloseHandle(handle) };
        if status != WAIT_OBJECT_0 {
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_expected_windows_release_is_accepted() {
        let url = "https://github.com/Soflutionltd/courly/releases/download/windows/courly-0.2.28-windows-x64-portable.zip";
        assert!(validate_url("0.2.28", url).is_ok());
        assert!(validate_url("0.2.29", url).is_err());
        assert!(validate_url("0.2.28", &url.replace("windows/", "other/")).is_err());
        assert!(validate_url("0.2.28", &format!("{url}?redirect")).is_err());
        assert!(validate_url("../1", url).is_err());
    }

    #[test]
    fn portable_swap_requires_a_valid_matching_payload() {
        let root = tempfile::tempdir().expect("stage");
        let exe = root.path().join("courly.exe");
        std::fs::write(&exe, b"old").expect("old");
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file(
            "courly-1.0.0-windows-x64-portable/courly.exe",
            zip::write::SimpleFileOptions::default(),
        )
        .expect("zip");
        zip.write_all(b"MZnew").expect("payload");
        let bytes = zip.finish().expect("finish").into_inner();
        assert!(replace(&exe, &bytes, "2.0.0").is_err());
        assert!(replace(&exe, b"broken", "1.0.0").is_err());
        assert_eq!(std::fs::read(&exe).expect("old"), b"old");
        replace(&exe, &bytes, "1.0.0").expect("replace");
        assert_eq!(std::fs::read(&exe).expect("new"), b"MZnew");
        assert_eq!(
            std::fs::read(root.path().join("courly.exe.previous")).expect("backup"),
            b"old"
        );
    }
}
