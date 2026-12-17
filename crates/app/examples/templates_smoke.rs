//! Invisible Iced integration exercise. No user account is opened.
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let source = match args.next().as_deref().and_then(|v| v.to_str()) {
        Some("--github") => None,
        Some("--channel") => Some(std::path::PathBuf::from(
            args.next().ok_or("missing signed channel directory")?,
        )),
        None => {
            return preview(std::fs::read_to_string(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../extensions/templates/studio.json"
            ))?);
        }
        _ => return Err("Use --channel <directory> or --github".into()),
    };
    let description = std::thread::spawn(move || {
        tokio::runtime::Runtime::new()
            .map_err(|error| error.to_string())?
            .block_on(app::verify_template_channel(source))
    })
    .join()
    .map_err(|_| "channel check panicked")??;
    preview(description)
}
fn preview(description: String) -> Result<(), Box<dyn std::error::Error>> {
    let folder = std::path::PathBuf::from("target/studio-iced-check");
    std::fs::create_dir_all(&folder)?;
    app::run_template_preview(description, folder)?;
    Ok(())
}
