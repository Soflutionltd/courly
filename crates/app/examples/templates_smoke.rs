//! Invisible Iced integration exercise. No user account is opened.
fn main() -> iced::Result {
    let mut args = std::env::args_os().skip(1);
    let source = match args.next().as_deref().and_then(|v| v.to_str()) {
        Some("--github") => None,
        Some("--channel") => Some(std::path::PathBuf::from(
            args.next().expect("signed channel directory"),
        )),
        None => {
            return preview(
                std::fs::read_to_string(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../extensions/templates/studio.json"
                ))
                .expect("native editor description"),
            );
        }
        _ => panic!("Use --channel <directory> or --github"),
    };
    let description = std::thread::spawn(move || {
        tokio::runtime::Runtime::new()
            .expect("runtime")
            .block_on(app::verify_template_channel(source))
    })
    .join()
    .expect("channel check")
    .expect("signed package");
    preview(description)
}
fn preview(description: String) -> iced::Result {
    let folder = std::path::PathBuf::from("target/studio-iced-check");
    std::fs::create_dir_all(&folder).expect("capture folder");
    app::run_template_preview(description, folder)
}
