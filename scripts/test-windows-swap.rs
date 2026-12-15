//! Exercise the real rename and rollback on Windows, including an open image.
#[path = "../crates/app/src/updater/portable/swap.rs"]
mod swap;

use std::{
    env, fs, io,
    io::{Read, Write},
    process::{Command, Stdio},
};

fn main() -> io::Result<()> {
    if env::args().nth(1).as_deref() == Some("wait") {
        io::stdout().write_all(b"R")?;
        io::stdout().flush()?;
        let mut line = String::new();
        io::stdin().read_line(&mut line)?;
        return Ok(());
    }
    let dir = env::current_dir()?.join(format!("target/windows-swap-{}", std::process::id()));
    fs::create_dir_all(&dir)?;
    let running = dir.join("courly.exe");
    let next = dir.join("next.exe");
    let image = env::current_exe()?;
    fs::copy(&image, &running)?;
    let mut child = Command::new(&running)
        .arg("wait")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut ready = [0];
    child
        .stdout
        .take()
        .expect("ready pipe")
        .read_exact(&mut ready)?;
    assert_eq!(ready, *b"R");
    assert!(swap::activate(&running, &next).is_err());
    assert_eq!(fs::read(&running)?, fs::read(&image)?);
    fs::copy(&image, &next)?;
    swap::activate(&running, &next)?;
    assert!(running.is_file());
    assert!(!next.exists());
    assert!(running.with_extension("exe.previous").is_file());
    let status = child.wait()?;
    assert!(status.success(), "{status}");
    assert!(
        Command::new(&running)
            .arg("wait")
            .stdin(Stdio::null())
            .status()?
            .success()
    );
    fs::remove_dir_all(dir)
}
