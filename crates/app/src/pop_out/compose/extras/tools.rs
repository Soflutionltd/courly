use super::{ComposeState, Event, Id, Message, footer, message};
use crate::{
    icon,
    ui::{
        layout::*,
        theme::{ButtonClass, ContainerClass},
        widgets::{self, Tool},
    },
};
use iced::{
    Alignment, Element, Length,
    widget::{button, column, container, mouse_area, row, scrollable, text},
};
use rust_i18n::t;
use std::{cell::RefCell, io, path::Path};

macro_rules! tools {
    ($($name:ident => $label:literal),+ $(,)?)=>{
        #[derive(Copy,Clone,Debug,Eq,PartialEq,serde::Serialize,serde::Deserialize)]
        pub enum Item { $($name),+ }
        impl Item {
            const ALL:&[Self]=&[$(Self::$name),+];
            fn label(self)->std::borrow::Cow<'static,str>{
                match self {$(Self::$name=>t!($label)),+}
            }
        }
    }
}

tools! {
    Undo=>"compose.format.undo",Redo=>"compose.format.redo", Paste=>"compose.paste",
    Font=>"compose.format.font",Size=>"compose.format.size",
    Bold=>"compose.format.bold", Italic=>"compose.format.italic", Underline=>"compose.format.underline",
    Color=>"compose.format.text_color",Highlight=>"compose.format.highlight",
    List=>"compose.format.bulleted_list",Ordered=>"compose.format.numbered_list",Alignment=>"compose.format.alignment",
    Link=>"compose.format.link",Image=>"compose.format.image",Emoji=>"compose.format.emoji",
    Painter=>"compose.format.paint",Sup=>"compose.format.superscript",Sub=>"compose.format.subscript",Quote=>"compose.format.quote",
    Block=>"compose.format.paragraph_style",Strike=>"compose.format.strikethrough",Line=>"compose.format.line_height",
    Outdent=>"compose.format.outdent",Indent=>"compose.format.indent",Smaller=>"compose.format.smaller",Larger=>"compose.format.larger",
    Table=>"compose.format.table",Clear=>"compose.format.clear",Translate=>"compose.format.translate",
}
use Item::*;

fn defaults() -> Vec<Item> {
    Item::ALL
        .iter()
        .copied()
        .take_while(|item| *item != Painter)
        .collect()
}

const FILE: &str = "compose-tools.json";
fn read(directory: &Path) -> io::Result<Vec<Item>> {
    let bytes = match std::fs::read(directory.join(FILE)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(defaults()),
        other => other?,
    };
    let items: Vec<Item> = serde_json::from_slice(&bytes)?;
    if items.len() > Item::ALL.len()
        || items
            .iter()
            .enumerate()
            .any(|(index, item)| items[..index].contains(item))
    {
        return Err(io::Error::from(io::ErrorKind::InvalidData));
    }
    Ok(items)
}
fn write(directory: &Path, items: &[Item]) -> io::Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    serde_json::to_writer(&mut file, items)?;
    file.as_file().sync_all()?;
    file.persist(directory.join(FILE))?;
    Ok(())
}

thread_local! {
    static PINNED:RefCell<io::Result<Vec<Item>>>=RefCell::new(crate::APP_DATA_DIR.get().map_or_else(||Ok(defaults()), |dir|read(dir)));
}

#[derive(Debug, Clone, Copy)]
pub enum Change {
    Open,
    Reset,
    Start(Item),
    Hover(Option<Item>),
    Drop(Item),
    End(bool),
    CancelDrag,
}

pub(super) struct Editor {
    items: Vec<Item>,
    dragging: Option<Item>,
    hover: Option<Item>,
    read_error: bool,
    save_error: bool,
}
impl Editor {
    fn drop_at(&mut self, before: Option<Item>, visible: bool) {
        let Some(item) = self.dragging.take() else {
            return;
        };
        self.hover = None;
        let was_visible = self.items.contains(&item);
        let pin = if before == Some(item) {
            !was_visible
        } else {
            visible
        };
        self.items.retain(|entry| *entry != item);
        if pin {
            let index = before
                .and_then(|target| self.items.iter().position(|entry| *entry == target))
                .unwrap_or(self.items.len());
            self.items.insert(index, item);
        }
    }
}
pub(super) fn update(state: &mut ComposeState, change: Change) {
    if matches!(change, Change::Open | Change::Reset) {
        state.format_bar.close();
        state.extras.editor = Some(PINNED.with_borrow(|saved| {
            let reset = matches!(change, Change::Reset);
            Editor {
                items: if reset {
                    defaults()
                } else {
                    saved.as_ref().cloned().unwrap_or_else(|_| defaults())
                },
                dragging: None,
                hover: None,
                read_error: !reset && saved.is_err(),
                save_error: false,
            }
        }));
        return;
    }
    let Some(editor) = &mut state.extras.editor else {
        return;
    };
    match change {
        Change::Start(item) => editor.dragging = Some(item),
        Change::Hover(target) => editor.hover = target,
        Change::Drop(target) => editor.drop_at(Some(target), editor.items.contains(&target)),
        Change::End(visible) => editor.drop_at(None, visible),
        Change::CancelDrag => {
            editor.dragging = None;
            editor.hover = None;
        }
        Change::Open | Change::Reset => {}
    }
}

pub(super) fn save(state: &mut ComposeState) {
    let Some(editor) = &mut state.extras.editor else {
        return;
    };
    if editor.read_error {
        return;
    }
    if crate::APP_DATA_DIR
        .get()
        .is_none_or(|directory| write(directory, &editor.items).is_err())
    {
        editor.save_error = true;
        return;
    }
    PINNED.with_borrow_mut(|items| *items = Ok(editor.items.clone()));
    state.extras.editor = None;
}

fn action(id: Id, change: Change) -> Message {
    message(id, Event::Tools(change))
}

pub(super) fn editor(id: Id, editor: &Editor) -> Element<'static, Message> {
    let group = |visible: bool| {
        let mut chips = row![].spacing(SPACE_XXS);
        let available: Vec<_> = Item::ALL
            .iter()
            .copied()
            .filter(|item| !editor.items.contains(item))
            .collect();
        for &item in if visible { &editor.items } else { &available } {
            let active = editor.dragging.is_some() && editor.hover == Some(item);
            let glyph = if visible { icon::x() } else { icon::plus() };
            let label = row![
                icon::grip_vertical().size(12),
                text(item.label()).size(TEXT_SM),
                glyph.size(12)
            ]
            .spacing(SPACE_XXS)
            .align_y(Alignment::Center);
            let chip = container(label).padding([SPACE_XS, SPACE_XS]).style(
                if active {
                    ContainerClass::DropTarget
                } else {
                    ContainerClass::AttachmentChip
                }
                .style(),
            );
            chips = chips.push(
                mouse_area(chip)
                    .interaction(iced::mouse::Interaction::Grab)
                    .on_press(action(id, Change::Start(item)))
                    .on_enter(action(id, Change::Hover(Some(item))))
                    .on_exit(action(id, Change::Hover(None)))
                    .on_release(action(id, Change::Drop(item))),
            );
        }
        let end = container(
            text(t!("compose.extra.end"))
                .style(text::secondary)
                .size(TEXT_SM),
        )
        .padding(SPACE_XS);
        mouse_area(chips.push(end).wrap()).on_release(action(id, Change::End(visible)))
    };
    let groups = column![
        text(t!("compose.extra.visible"))
            .font(crate::font::text_bold())
            .size(TEXT_MD),
        group(true),
        widgets::divider(),
        text(t!("compose.extra.hidden"))
            .font(crate::font::text_bold())
            .size(TEXT_MD),
        group(false)
    ]
    .spacing(SPACE_SM);
    let mut content = column![
        text(t!("compose.extra.customize"))
            .font(crate::font::text_bold())
            .size(TEXT_TITLE),
        text(t!("compose.extra.hint"))
            .size(TEXT_MD)
            .style(text::secondary),
        scrollable(groups).height(Length::Fill)
    ]
    .spacing(SPACE_SM);
    if editor.read_error || editor.save_error {
        content = content.push(
            text(if editor.read_error {
                t!("compose.extra.read_error")
            } else {
                t!("compose.extra.error")
            })
            .style(text::danger)
            .size(TEXT_MD),
        );
    }
    mouse_area(
        content.push(
            row![
                button(text(t!("compose.extra.reset")).size(TEXT_SM))
                    .style(ButtonClass::Ghost.style())
                    .on_press(action(id, Change::Reset)),
                footer(id, !editor.read_error)
            ]
            .align_y(Alignment::Center),
        ),
    )
    .on_release(action(id, Change::CancelDrag))
    .into()
}

pub(in crate::pop_out::compose) fn toolbar<'a>(
    id: Id,
    state: &'a ComposeState,
    mut tools: Vec<(Item, Tool<'a, Message>)>,
) -> Element<'a, Message> {
    let pinned = PINNED.with_borrow(|saved| saved.as_ref().cloned().unwrap_or_else(|_| defaults()));
    debug_assert!(Item::ALL.iter().all(|item| {
        tools
            .iter()
            .filter(|(candidate, _)| candidate == item)
            .count()
            == 1
    }));
    tools.sort_by_key(|(item, _)| {
        pinned
            .iter()
            .position(|candidate| candidate == item)
            .unwrap_or(usize::MAX)
    });
    let customize = button(
        row![
            icon::settings().size(ICON_SM),
            text(t!("compose.extra.customize")).size(TEXT_SM)
        ]
        .spacing(SPACE_XS)
        .align_y(Alignment::Center),
    )
    .width(Length::Fill)
    .style(ButtonClass::Ghost.style())
    .on_press(action(id, Change::Open));
    widgets::configurable_toolbar(
        tools.into_iter().map(|(_, tool)| tool).collect(),
        &state.format_bar,
        move |menu| {
            Message::PopOut(
                id,
                crate::pop_out::PopOutMessage::Compose(super::ComposeMessage::ToggleFormatMenu(
                    menu,
                )),
            )
        },
        pinned.len(),
        Some(
            column![widgets::divider(), customize]
                .spacing(SPACE_XXS)
                .into(),
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tools_can_be_moved_pinned_unpinned_and_restored() {
        let mut state = ComposeState::new(&[]);
        update(&mut state, Change::Open);
        for (item, target) in [(Quote, Bold), (Italic, Italic), (Paste, Undo)] {
            update(&mut state, Change::Start(item));
            update(&mut state, Change::Drop(target));
        }
        let items = &state.extras.editor.as_ref().expect("open").items;
        assert_eq!(items[0], Paste);
        assert!(!items.contains(&Italic));
        assert!(items.windows(2).any(|pair| pair == [Quote, Bold]));
        let directory = tempfile::tempdir().expect("isolated preferences");
        write(directory.path(), items).expect("save");
        assert_eq!(&read(directory.path()).expect("read"), items);
        write(directory.path(), &[]).expect("hide all");
        assert!(read(directory.path()).expect("read").is_empty());
        write(directory.path(), &[Link, Link]).expect("duplicate");
        assert!(read(directory.path()).is_err());
        update(&mut state, Change::Reset);
        assert_eq!(state.extras.editor.expect("open").items, defaults());
    }
}
