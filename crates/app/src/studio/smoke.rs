//! Offline integration check. No real mail, storage, network, or foreground window.
use super::{surface::*, *};
use crate::{
    component::Component,
    ui::sidebar::{FolderZone, Sidebar, SidebarMessage, order::SidebarEntry},
};
use iced::{Element, Size};
use rtsk::{
    db::{queries_extra::navigation::NavigationState, types::AccountScope},
    scope::ViewScope,
};
fn folder_sample() -> Sidebar {
    let mut sidebar = Sidebar::new();
    sidebar.selected_scope = ViewScope::Account("demo".into());
    let folder = |id: &str, name: &str, parent: Option<&str>| {
        serde_json::from_value(json!({"id":id,"name":name,"folderKind":"AccountFolder","unreadCount":{"general":0},"accountId":"demo","parentId":parent,"query":null})).expect("folder")
    };
    sidebar.nav_state = Some(NavigationState {
        scope: AccountScope::Single("demo".into()),
        folders: vec![
            folder("a", "Documents", None),
            folder("b", "Projets", None),
            folder("c", "Archives 2025", Some("b")),
            folder("d", "Voyages", None),
        ],
    });
    sidebar
}

struct Preview {
    id: window::Id,
    editor: Workspace,
    sidebar: Sidebar,
    step: usize,
    folder: std::path::PathBuf,
}
#[derive(Clone, Debug)]
enum Tick {
    Ready,
    Settled,
    Frame(window::Screenshot),
    Timeout,
}
pub fn run_template_preview(description: String, folder: std::path::PathBuf) -> iced::Result {
    rust_i18n::set_locale("fr");
    let boot = move || {
        let ui: Value = serde_json::from_str(&description).expect("native package");
        assert_eq!(ui["component"], "studio-azur-v1");
        let (editor, _) = Workspace::new(
            json!({"mode":"library","locale":"fr","accounts":[],"templates":[],"favorites":[]}),
            ui,
        );
        let (id, task) = window::open(window::Settings {
            visible: false,
            size: Size::new(1500., 960.),
            ..Default::default()
        });
        (
            Preview {
                id,
                editor,
                sidebar: folder_sample(),
                step: 0,
                folder: folder.clone(),
            },
            Task::batch([
                task.map(|_| Tick::Ready),
                Task::perform(
                    async { tokio::time::sleep(std::time::Duration::from_secs(30)).await },
                    |_| Tick::Timeout,
                ),
            ]),
        )
    };
    let mut app = iced::daemon(boot, update, view)
        .theme(|_: &Preview, _| crate::ui::theme::light_theme())
        .default_font(crate::font::text());
    for font in crate::font::load() {
        app = app.font(font);
    }
    app.run()
}
fn update(state: &mut Preview, event: Tick) -> Task<Tick> {
    let id = state.id;
    match event {
        // An invisible window needs one frame for uploads, then a fresh layout.
        Tick::Ready => Task::perform(
            async { tokio::time::sleep(std::time::Duration::from_millis(450)).await },
            std::convert::identity,
        )
        .then(move |()| window::screenshot(id))
        .map(|_| Tick::Settled),
        Tick::Settled => Task::perform(
            async { tokio::time::sleep(std::time::Duration::from_millis(450)).await },
            std::convert::identity,
        )
        .then(move |()| window::screenshot(id))
        .map(Tick::Frame),
        Tick::Timeout => panic!("Native editor timeout"),
        Tick::Frame(frame) => {
            let names = [
                "library", "studio", "image", "rich", "mobile", "exit", "folders", "inside", "edge",
            ];
            assert!(
                frame
                    .rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|p| p[0] < 180 && p[3] > 0)
            );
            let pixels = image::RgbaImage::from_raw(
                frame.size.width,
                frame.size.height,
                frame.rgba.to_vec(),
            )
            .expect("pixels");
            let pixels = image::DynamicImage::ImageRgba8(pixels).thumbnail(1500, 960);
            pixels
                .save(state.folder.join(format!("{}.png", names[state.step])))
                .expect("capture");
            if matches!(state.step, 1 | 2 | 4) {
                let artwork = pixels.crop_imm(650, 310, 120, 55).to_rgb8();
                assert!(
                    artwork
                        .pixels()
                        .filter(|pixel| pixel[0].abs_diff(pixel[2]) > 25)
                        .count()
                        > 900,
                    "Missing artwork in {}",
                    names[state.step]
                );
            }
            let editor = &mut state.editor;
            match state.step {
                0 => {
                    let _task = editor.update(Action::Open(1, 0));
                    assert!(!editor.draft.name.is_empty());
                    editor.render_now();
                    let _task = editor.update(Action::Select(
                        editor
                            .nodes
                            .iter()
                            .position(|node| node.tag == "p")
                            .expect("paragraph in starter"),
                    ));
                    let _task = editor.update(Action::EndEdit);
                }
                1 => {
                    let _task = editor.update(Action::Select(
                        editor
                            .nodes
                            .iter()
                            .position(super::document::Node::image)
                            .expect("photograph in starter"),
                    ));
                    assert!(editor.area().is_some_and(|area| area.width >= 639.));
                }
                2 => {
                    let _task = editor.update(Action::Mode(Mode::Rich));
                }
                3 => {
                    let _task = editor.update(Action::Mobile(true));
                    let _task = editor.update(Action::Preview);
                    editor.render_now();
                }
                4 => {
                    let _task = editor.update(Action::Preview);
                    let _task = editor.update(Action::Name("Essai".into()));
                    let _task = editor.update(Action::Exit(true));
                    assert!(editor.exit == Some(true));
                }
                5 => {}
                6 => {
                    let scope = state.sidebar.selected_scope.clone();
                    let _ = state.sidebar.update(SidebarMessage::RowPress(
                        scope.clone(),
                        SidebarEntry::Folder("d".into()),
                    ));
                    let _ = state.sidebar.update(SidebarMessage::FolderZoneEnter(
                        scope,
                        "b".into(),
                        FolderZone::Inside,
                    ));
                }
                7 => {
                    let _ = state.sidebar.update(SidebarMessage::FolderZoneEnter(
                        state.sidebar.selected_scope.clone(),
                        "b".into(),
                        FolderZone::Before,
                    ));
                }
                _ => {
                    return window::resize(id, Size::new(900., 640.))
                        .chain(window::close(id))
                        .chain(iced::exit());
                }
            }
            state.step += 1;
            Task::done(Tick::Ready)
        }
    }
}
fn view(state: &Preview, _: window::Id) -> Element<'_, Tick> {
    use crate::ui::{chrome, search_scope};
    let scope = search_scope::scope_button(
        &search_scope::SearchScopeState::default(),
        &search_scope::SearchScopeChoice::AllMailboxes,
        &[],
        true,
    );
    let search = search_scope::field(
        scope,
        None,
        iced::widget::text_input("Rechercher", "")
            .size(crate::ui::layout::TEXT_MD)
            .padding(crate::ui::layout::PAD_INPUT)
            .style(crate::ui::theme::TextInputClass::TitleSearch.style())
            .on_input(|_| Message::SearchClear)
            .into(),
        false,
    );
    let bar = chrome::workspace_bar(
        crate::app::AppMode::Mail,
        false,
        ("Courrier", false),
        Some((state.step < 6, "Studio Azur")),
        search,
        Some("Demo"),
        None,
    )
    .map(|_| Tick::Ready);
    if state.step >= 6 {
        let sidebar = chrome::folders(
            state.sidebar.account_switcher().map(Message::Sidebar),
            state.sidebar.folder_content(true).map(Message::Sidebar),
            "",
        )
        .map(|_| Tick::Ready);
        return iced::widget::column![bar, iced::widget::container(sidebar).width(240)].into();
    }
    iced::widget::column![bar, state.editor.view(1500.).map(|_| Tick::Ready)].into()
}
