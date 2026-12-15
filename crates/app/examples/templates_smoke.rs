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
