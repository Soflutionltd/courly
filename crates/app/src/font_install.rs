//! Installing fonts for the writer: from font files they pick, copied into
//! their own fonts folder so every app sees them, or through the system's
//! font manager (Font Book on macOS, the Fonts settings on Windows).

use std::path::{Path, PathBuf};

use rust_i18n::t;

/// Largest font file taken (bytes): CJK families run to tens of
/// megabytes, nothing legitimate comes near this.
const MAX_FONT_BYTES: usize = 64 * 1024 * 1024;

/// The file extensions offered in the picker.
const FONT_EXTENSIONS: [&str; 3] = ["ttf", "otf", "ttc"];

/// A font file the writer picked, now installed.
#[derive(Debug, Clone)]
pub struct InstalledFont {
    /// The file name, shown in the confirmation.
    pub name: String,
    /// The file's bytes, for the app to load without a restart.
    pub bytes: Vec<u8>,
}

/// What came of installing the picked files: the fonts installed, and why
/// each of the others was not.
#[derive(Debug, Clone, Default)]
pub struct InstallOutcome {
    pub installed: Vec<InstalledFont>,
    pub errors: Vec<String>,
}

/// Let the writer pick font files and install each into their fonts
/// folder. Empty when the picker is cancelled. A file that fails does not
/// stop the others.
pub async fn pick_and_install() -> InstallOutcome {
    let Some(files) = rfd::AsyncFileDialog::new()
        .add_filter(t!("compose.format.font_files"), &FONT_EXTENSIONS)
        .pick_files()
        .await
    else {
        return InstallOutcome::default();
    };
    let Some(folder) = user_fonts_folder() else {
        return InstallOutcome {
            installed: Vec::new(),
            errors: vec![t!("compose.format.font_folder_missing").into_owned()],
        };
    };
    let mut outcome = InstallOutcome::default();
    for file in files {
        match install_file(&folder, &file).await {
            Ok(font) => outcome.installed.push(font),
            Err(error) => outcome.errors.push(error),
        }
    }
    outcome
}

/// Install the picked `file` into `folder`.
async fn install_file(folder: &Path, file: &rfd::FileHandle) -> Result<InstalledFont, String> {
    let name = file.file_name();
    let failed = |error: &dyn std::fmt::Display| {
        t!(
            "compose.format.font_install_failed",
            name = name,
            error = error
        )
        .into_owned()
    };
    // The size is checked before the file is read into memory.
    let size = tokio::fs::metadata(file.path())
        .await
        .map_err(|error| failed(&error))?
        .len();
    if usize::try_from(size).map_or(true, |size| size > MAX_FONT_BYTES) {
        return Err(t!("compose.format.font_too_large", name = name).into_owned());
    }
    let bytes = tokio::fs::read(file.path())
        .await
        .map_err(|error| failed(&error))?;
    check_font_file(&name, &bytes)?;
    let target = write_font(folder, &name, &bytes)
        .await
        .map_err(|error| failed(&error))?;
    register_font(&name, &target)?;
    Ok(InstalledFont { name, bytes })
}

/// Refuse what is not a font: the bytes must start the way TrueType,
/// OpenType and font collections do.
fn check_font_file(name: &str, bytes: &[u8]) -> Result<(), String> {
    if bytes.len() > MAX_FONT_BYTES {
        return Err(t!("compose.format.font_too_large", name = name).into_owned());
    }
    let is_font = matches!(
        bytes.get(..4),
        Some([0x00, 0x01, 0x00, 0x00] | b"true" | b"OTTO" | b"ttcf")
    );
    if !is_font {
        return Err(t!("compose.format.font_unreadable", name = name).into_owned());
    }
    Ok(())
}

/// Copy `bytes`, from the file `name`, into `folder`, and say where it
/// went. The same font already there under that name is left as it is,
/// since the system may hold it open; another file of that name is kept,
/// and this one goes under the first free name `stem (2).ext`, `stem
/// (3).ext`...
async fn write_font(folder: &Path, name: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
    tokio::fs::create_dir_all(folder).await?;
    let original = Path::new(name);
    let stem = original.file_stem().map_or_else(
        || name.to_owned(),
        |stem| stem.to_string_lossy().into_owned(),
    );
    let extension = original
        .extension()
        .map(|extension| format!(".{}", extension.to_string_lossy()))
        .unwrap_or_default();
    for attempt in 1u32.. {
        let target = if attempt == 1 {
            folder.join(name)
        } else {
            folder.join(format!("{stem} ({attempt}){extension}"))
        };
        match tokio::fs::read(&target).await {
            Ok(existing) if existing == bytes => return Ok(target),
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                tokio::fs::write(&target, bytes).await?;
                return Ok(target);
            }
            Err(error) => return Err(error),
        }
    }
    Err(std::io::Error::other("no free file name"))
}

/// Where fonts installed for this user alone go: no administrator rights
/// needed.
pub(crate) fn user_fonts_folder() -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        dirs::home_dir().map(|home| home.join("Library").join("Fonts"))
    } else if cfg!(target_os = "windows") {
        dirs::data_local_dir().map(|local| local.join("Microsoft").join("Windows").join("Fonts"))
    } else {
        dirs::data_dir().map(|data| data.join("fonts"))
    }
}

/// Windows lists a font installed for one user only once it is named in
/// that user's registry; macOS and Linux read the folder itself.
#[cfg(target_os = "windows")]
fn register_font(name: &str, target: &Path) -> Result<(), String> {
    let stem = Path::new(name).file_stem().map_or_else(
        || name.to_owned(),
        |stem| stem.to_string_lossy().into_owned(),
    );
    let kind = if name.to_lowercase().ends_with(".otf") {
        "OpenType"
    } else {
        "TrueType"
    };
    let status = std::process::Command::new("reg")
        .args([
            "add",
            r"HKCU\Software\Microsoft\Windows NT\CurrentVersion\Fonts",
            "/v",
            &format!("{stem} ({kind})"),
            "/t",
            "REG_SZ",
            "/d",
            &target.to_string_lossy(),
            "/f",
        ])
        .status()
        .map_err(|error| {
            t!(
                "compose.format.font_install_failed",
                name = name,
                error = error
            )
            .into_owned()
        })?;
    if status.success() {
        Ok(())
    } else {
        Err(t!(
            "compose.format.font_install_failed",
            name = name,
            error = status
        )
        .into_owned())
    }
}

/// macOS and Linux list a font as soon as it is in the folder.
#[cfg(not(target_os = "windows"))]
fn register_font(_name: &str, _target: &Path) -> Result<(), String> {
    Ok(())
}

/// Whether this system has a font manager to open.
pub const HAS_FONT_MANAGER: bool = cfg!(any(target_os = "macos", target_os = "windows"));

/// Open the system's font manager: Font Book on macOS, the Fonts page of
/// the settings on Windows. On macOS `open` says whether the app opened;
/// Windows' `explorer` gives no useful exit code, so only its start is
/// checked.
pub async fn open_font_manager() -> Result<(), String> {
    let failed = |error: &dyn std::fmt::Display| {
        t!("compose.format.font_manager_failed", error = error).into_owned()
    };
    if cfg!(target_os = "macos") {
        let status = tokio::process::Command::new("open")
            .args(["-a", "Font Book"])
            .status()
            .await
            .map_err(|error| failed(&error))?;
        if status.success() {
            Ok(())
        } else {
            Err(failed(&status))
        }
    } else if cfg!(target_os = "windows") {
        tokio::process::Command::new("explorer")
            .arg("ms-settings:fonts")
            .spawn()
            .map(drop)
            .map_err(|error| failed(&error))
    } else {
        Err(t!("compose.format.font_manager_missing").into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_font_files_are_taken() {
        assert!(check_font_file("a.ttf", &[0x00, 0x01, 0x00, 0x00, 0x00]).is_ok());
        assert!(check_font_file("a.otf", b"OTTO....").is_ok());
        assert!(check_font_file("a.ttc", b"ttcf....").is_ok());
        assert!(check_font_file("a.ttf", b"true....").is_ok());
        assert!(check_font_file("a.ttf", b"%PDF-1.7").is_err());
        assert!(check_font_file("a.ttf", b"").is_err());
    }

    #[tokio::test]
    async fn a_font_never_replaces_another_file_of_the_same_name() {
        let folder = tempfile::tempdir().expect("temporary folder");
        let first = write_font(folder.path(), "Sample.ttf", b"OTTOfirst")
            .await
            .expect("first copy");
        assert_eq!(first, folder.path().join("Sample.ttf"));

        // The same font again is left where it is.
        let again = write_font(folder.path(), "Sample.ttf", b"OTTOfirst")
            .await
            .expect("same copy");
        assert_eq!(again, first);

        // Another font under that name goes beside it.
        let other = write_font(folder.path(), "Sample.ttf", b"OTTOsecond")
            .await
            .expect("second copy");
        assert_eq!(other, folder.path().join("Sample (2).ttf"));
        assert_eq!(std::fs::read(&first).expect("first"), b"OTTOfirst");
        assert_eq!(std::fs::read(&other).expect("second"), b"OTTOsecond");
    }
}
