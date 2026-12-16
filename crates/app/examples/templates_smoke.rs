//! Offline, invisible integration check for the editor bridge.
#[cfg(any(target_os = "macos", target_os = "windows"))]
use iced::{Task, window};
#[cfg(any(target_os = "macos", target_os = "windows"))]
use serde_json::{Value, json};
#[cfg(any(target_os = "macos", target_os = "windows"))]
const MAX_SIZE: usize = 2 * 1024 * 1024;
#[cfg(any(target_os = "macos", target_os = "windows"))]
#[path = "../src/studio/surface.rs"]
mod surface;
#[cfg(any(target_os = "macos", target_os = "windows"))]
#[derive(Debug, Clone)]
enum Event {
    Request(String),
    Failed(String),
    Launch(window::Id),
    Timeout,
}
#[cfg(any(target_os = "macos", target_os = "windows"))]
type Message = Event;
#[cfg(any(target_os = "macos", target_os = "windows"))]
fn message(evt: Event) -> Message {
    evt
}
#[cfg(any(target_os = "macos", target_os = "windows"))]
fn main() -> iced::Result {
    fn editor_html() -> String {
        let mut args = std::env::args_os().skip(1);
        let source = match args.next().as_deref().and_then(|v| v.to_str()) {
            Some("--github") => None,
            Some("--channel") => Some(std::path::PathBuf::from(
                args.next().expect("signed channel directory"),
            )),
            None => {
                return std::fs::read_to_string(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../extensions/templates/index.html"
                ))
                .expect("local editor");
            }
            _ => panic!("Use --channel <directory> or --github"),
        };
        std::thread::spawn(move || {
            tokio::runtime::Runtime::new()
                .expect("runtime")
                .block_on(app::verify_template_channel(source))
        })
        .join()
        .expect("channel check")
        .expect("signed package")
    }
    fn boot() -> (window::Id, Task<Message>) {
        let (id, task) = window::open(window::Settings {
            visible: false,
            ..Default::default()
        });
        (
            id,
            Task::batch([
                task.map(Event::Launch),
                Task::perform(
                    async { tokio::time::sleep(std::time::Duration::from_secs(20)).await },
                    |_| Event::Timeout,
                ),
            ]),
        )
    }
    fn update(id: &mut window::Id, event: Event) -> Task<Message> {
        match event {
            Event::Launch(host) => surface::open(
                host,
                json!({"locale":"fr","mode":"new","accounts":[],"templates":[],"favorites":[]}),
                editor_html(),
                false,
            ),
            Event::Request(body) => {
                assert_eq!(body, "{\"action\":\"loaded\"}");
                eprintln!("Templates host ready");
                surface::resize(*id, iced::Size::new(900.0, 640.0))
                    .chain(surface::close(*id))
                    .chain(iced::exit())
            }
            Event::Failed(reason) => panic!("{reason}"),
            Event::Timeout => panic!("No editor acknowledgement"),
        }
    }
    fn view(_: &window::Id, _: window::Id) -> iced::Element<'_, Message> {
        iced::widget::Space::new().into()
    }
    iced::daemon(boot, update, view).run()
}
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn main() {
    eprintln!("Templates host requires macOS or Windows.")
}
