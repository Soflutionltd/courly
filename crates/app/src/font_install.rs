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

/// Let the writer pick font files and install each into their fonts
/// folder. Empty when the picker is cancelled; the first failure stops the
/// rest and says which file.
pub async fn pick_and_install() -> Result<Vec<InstalledFont>, String> {
    let Some(files) = rfd::AsyncFileDialog::new()
        .add_filter(t!("compose.format.font_files"), &FONT_EXTENSIONS)
        .pick_files()
        .await
    else {
        return Ok(Vec::new());
    };
    let folder =
        user_fonts_folder().ok_or_else(|| t!("compose.format.font_folder_missing").into_owned())?;
    let mut installed = Vec::with_capacity(files.len());
    for file in files {
        let name = file.file_name();
        let bytes = file.read().await;
        check_font_file(&name, &bytes)?;
        let target = folder.join(&name);
        write_font(&folder, &target, &bytes)
            .await
            .map_err(|error| {
                t!(
                    "compose.format.font_install_failed",
                    name = name,
                    error = error
                )
                .into_owned()
            })?;
        #[cfg(target_os = "windows")]
        register_font(&name, &target)?;
        installed.push(InstalledFont { name, bytes });
    }
    Ok(installed)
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

/// Copy `bytes` to `target`, in `folder`. A file of that name already
/// there is the same font installed before: it is left as it is, since
/// the system may hold it open.
async fn write_font(folder: &Path, target: &Path, bytes: &[u8]) -> std::io::Result<()> {
    tokio::fs::create_dir_all(folder).await?;
    if tokio::fs::try_exists(target).await? {
        return Ok(());
    }
    tokio::fs::write(target, bytes).await
}

/// Where fonts installed for this user alone go: no administrator rights
/// needed.
fn user_fonts_folder() -> Option<PathBuf> {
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

/// Whether this system has a font manager to open.
pub const HAS_FONT_MANAGER: bool = cfg!(any(target_os = "macos", target_os = "windows"));

/// Open the system's font manager: Font Book on macOS, the Fonts page of
/// the settings on Windows.
pub fn open_font_manager() -> Result<(), String> {
    let spawned = if cfg!(target_os = "macos") {
        std::process::Command::new("open")
            .args(["-a", "Font Book"])
            .spawn()
    } else if cfg!(target_os = "windows") {
        std::process::Command::new("explorer")
            .arg("ms-settings:fonts")
            .spawn()
    } else {
        return Err(t!("compose.format.font_manager_missing").into_owned());
    };
    spawned
        .map(drop)
        .map_err(|error| t!("compose.format.font_manager_failed", error = error).into_owned())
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
}
