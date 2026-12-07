//! Hand-offs to the system: the file manager, the browser, the clipboard and the save panel.

use crate::CmdResult;

/// The command that opens `target` (a web link, a file) the way a double click would: `open` on
/// macOS, `xdg-open` on Linux, `explorer` on Windows.
pub(crate) fn opener(target: &str) -> std::process::Command {
    #[cfg(target_os = "macos")]
    let mut c = std::process::Command::new("/usr/bin/open");
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut c = std::process::Command::new("xdg-open");
    #[cfg(windows)]
    let mut c = std::process::Command::new("explorer");
    c.arg(target);
    c
}

/// Shows a file or folder in the file manager (selected, where the system can).
#[tauri::command]
pub(crate) async fn reveal(path: String) -> CmdResult<()> {
    #[cfg(target_os = "macos")]
    let cmd = {
        let mut c = std::process::Command::new("/usr/bin/open");
        c.arg("-R").arg(&path);
        c
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let cmd = {
        let p = std::path::Path::new(&path);
        let folder = if p.is_dir() { p } else { p.parent().unwrap_or(p) };
        opener(&folder.to_string_lossy())
    };
    #[cfg(windows)]
    let cmd = {
        use std::os::windows::process::CommandExt as _;
        let mut c = std::process::Command::new("explorer");
        c.raw_arg(format!("/select,\"{path}\""));
        c
    };
    run(cmd).await
}

/// Runs the hand-off off the main thread (a slow file manager must not freeze the window) and
/// waits for it, so it never stays behind as a zombie.
async fn run(mut cmd: std::process::Command) -> CmdResult<()> {
    crate::blocking(move || {
        cmd.status()?;
        Ok(())
    })
    .await
}

/// Opens a web link in the person's browser (links clicked in a terminal). Only http and https.
#[tauri::command]
pub(crate) async fn open_external(url: String) -> CmdResult<()> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err(format!("{url} is not a web link"));
    }
    run(opener(&url)).await
}

/// The bytes of a `data:` URL (what the image viewer holds).
fn data_bytes(url: &str) -> anyhow::Result<Vec<u8>> {
    use base64::Engine as _;
    let (_, b64) = url.split_once(";base64,").ok_or_else(|| anyhow::anyhow!("not a base64 data URL"))?;
    Ok(base64::engine::general_purpose::STANDARD.decode(b64)?)
}

/// The image viewer's Download: the save panel, then the image where the person put it.
/// False when the panel was cancelled.
#[tauri::command]
pub(crate) async fn save_image(app: tauri::AppHandle, data: String, name: String) -> CmdResult<bool> {
    use tauri_plugin_dialog::DialogExt;
    crate::blocking(move || {
        let bytes = data_bytes(&data)?;
        let Some(path) = app.dialog().file().set_file_name(&name).blocking_save_file() else {
            return Ok(false);
        };
        let path = path.into_path().map_err(|e| anyhow::anyhow!("{e}"))?;
        std::fs::write(&path, bytes)?;
        Ok(true)
    })
    .await
}

/// The image viewer's Copy, when the webview's clipboard refuses an image: a PNG put on the
/// pasteboard through AppleScript (macOS), `wl-copy` or `xclip` (Linux) or PowerShell (Windows),
/// from a temporary file removed right after.
#[tauri::command]
pub(crate) async fn copy_image(png: String) -> CmdResult<()> {
    crate::blocking(move || {
        let bytes = data_bytes(&png)?;
        let file = std::env::temp_dir().join(format!("pitlane-copy-{}.png", std::process::id()));
        std::fs::write(&file, bytes)?;
        let ok = copy_png_file(&file);
        let _ = std::fs::remove_file(&file);
        if !ok? {
            anyhow::bail!("the clipboard did not take the image");
        }
        Ok(())
    })
    .await
}

#[cfg(target_os = "macos")]
fn copy_png_file(file: &std::path::Path) -> std::io::Result<bool> {
    let script = format!("set the clipboard to (read (POSIX file \"{}\") as «class PNGf»)", file.display());
    std::process::Command::new("/usr/bin/osascript").args(["-e", &script]).status().map(|s| s.success())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn copy_png_file(file: &std::path::Path) -> std::io::Result<bool> {
    let wayland = std::process::Command::new("wl-copy").args(["--type", "image/png"]).stdin(std::fs::File::open(file)?).status();
    if wayland.as_ref().is_ok_and(|s| s.success()) {
        return Ok(true);
    }
    std::process::Command::new("xclip").args(["-selection", "clipboard", "-t", "image/png", "-i"]).arg(file).status().map(|s| s.success())
}

#[cfg(windows)]
fn copy_png_file(file: &std::path::Path) -> std::io::Result<bool> {
    use std::os::windows::process::CommandExt as _;
    let path = file.display().to_string().replace('\'', "''");
    let script = format!("Add-Type -AssemblyName System.Windows.Forms,System.Drawing; [System.Windows.Forms.Clipboard]::SetImage([System.Drawing.Image]::FromFile('{path}'))");
    std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-STA", "-Command", &script])
        .creation_flags(pit_core::sys::OWN_GROUP_FLAGS)
        .status()
        .map(|s| s.success())
}
