use super::surface::*;
use crate::{icon, ui::side_panel::templates::formatting_bar};
use iced::{
    Alignment::Center,
    Border, Color, ContentFit, Element, Font,
    Length::Fill,
    Padding, Point, Rectangle,
    widget::{
        Space, button, column, container, image, mouse_area, opaque, pick_list, pin, row,
        scrollable, stack, text, text_editor, text_input,
    },
};
use serde_json::Value;
type View<'a> = Element<'a, Action>;
type Glyph<'a> = fn() -> iced::widget::Text<'a>;
const WHITE: Color = Color::WHITE;
const BLUE: Color = Color::from_rgb8(16, 105, 232);
const INK: Color = Color::from_rgb8(23, 36, 59);
const GRAY: Color = Color::from_rgb8(85, 104, 134);
const LIGHT: Color = Color::from_rgb8(247, 249, 253);
const LINE: Color = Color::from_rgb8(219, 227, 239);
const PALE: Color = Color::from_rgb8(236, 241, 249);
// Crop the existing rendered tiles on the GPU. A photo may cross tile boundaries.
fn rendered_slice(page: &Painting, source: Rectangle, target: Rectangle) -> View<'static> {
    let mut pieces = column![].width(target.width);
    let mut top = 0.;
    for (handle, height) in &page.tiles {
        let tile = Rectangle {
            x: 0.,
            y: top,
            width: page.width,
            height: *height,
        };
        if let Some(mut region) = source.intersection(&tile) {
            region.y -= top;
            if let Some(crop) = (region * page.scale).snap() {
                pieces = pieces.push(
                    image(handle.clone())
                        .crop(crop)
                        .width(target.width)
                        .height(target.height * region.height / source.height)
                        .content_fit(ContentFit::Fill),
                );
            }
        }
        top += height;
        if top >= source.y + source.height {
            break;
        }
    }
    pieces.into()
}

fn edge(color: Color, width: f32, radius: f32) -> Border {
    Border {
        color,
        width,
        radius: radius.into(),
    }
}
fn panel<'a>(
    content: impl Into<View<'a>>,
    background: Color,
    radius: f32,
) -> iced::widget::Container<'a, Action> {
    container(content).style(move |_| container::Style {
        background: Some(background.into()),
        text_color: Some(INK),
        border: edge(LINE, 1., radius),
        ..Default::default()
    })
}
fn space() -> Space {
    Space::new().width(Fill)
}
fn label<'a>(s: impl Into<String>, size: u32) -> iced::widget::Text<'a> {
    text(s.into()).size(size).font(Font {
        weight: iced::font::Weight::Semibold,
        ..Font::DEFAULT
    })
}
fn caption<'a>(s: impl Into<String>) -> iced::widget::Text<'a> {
    text(s.into()).size(12).color(GRAY)
}
fn ctl<'a>(
    content: impl Into<View<'a>>,
    action: Action,
    kind: u8,
) -> iced::widget::Button<'a, Action> {
    button(content)
        .padding([7, 10])
        .on_press(action)
        .style(move |_, status| {
            let hover = matches!(status, button::Status::Hovered | button::Status::Pressed);
            let (bg, fg, border) = match kind {
                1 => (
                    if hover {
                        Color::from_rgb8(14, 86, 199)
                    } else {
                        BLUE
                    },
                    WHITE,
                    0.,
                ),
                2 => (if hover { PALE } else { WHITE }, INK, 1.),
                3 => (Color::from_rgb8(221, 234, 254), BLUE, 0.),
                _ => (
                    if hover { PALE } else { Color::TRANSPARENT },
                    if kind == 4 { BLUE } else { INK },
                    0.,
                ),
            };
            button::Style {
                background: Some(bg.into()),
                text_color: fg,
                border: edge(LINE, border, 8.),
                ..Default::default()
            }
        })
}
fn btn<'a>(title: &str, action: Action, kind: u8) -> iced::widget::Button<'a, Action> {
    ctl(label(title, 13), action, kind)
}
fn tool<'a>(glyph: Glyph<'a>, action: Action) -> iced::widget::Button<'a, Action> {
    ctl(glyph().size(15), action, 0).padding(7)
}
fn named<'a>(
    glyph: Glyph<'a>,
    title: &str,
    action: Action,
    kind: u8,
) -> iced::widget::Button<'a, Action> {
    ctl(
        row![glyph().size(15), label(title, 13)]
            .align_y(Center)
            .spacing(7),
        action,
        kind,
    )
}
fn input<'a>(
    placeholder: &str,
    value: &str,
    change: impl Fn(String) -> Action + 'a,
) -> iced::widget::TextInput<'a, Action> {
    text_input(placeholder.to_owned(), value.to_owned())
        .size(13)
        .padding(8)
        .on_input(change)
        .style(|_, status| {
            let mut style = text_input::default(&iced::Theme::Light, status);
            style.background = WHITE.into();
            style.border = edge(
                if matches!(status, text_input::Status::Focused { .. }) {
                    BLUE
                } else {
                    LINE
                },
                1.,
                8.,
            );
            style.value = INK;
            style
        })
}
fn variable(key: &str) -> &str {
    match key {
        "first_name" => tr("First name", "Prénom"),
        "name" => tr("Name", "Nom"),
        "email" => tr("Email", "E-mail"),
        "company" => tr("Company", "Entreprise"),
        "project" => tr("Project", "Projet"),
        "domain" => tr("Domain", "Domaine"),
        "action" => tr("Button label", "Libellé du bouton"),
        "date" => "Date",
        "signature" => "Signature",
        "introduction" => "Introduction",
        _ => key,
    }
}
fn back<'a>() -> View<'a> {
    named(
        icon::arrow_left,
        tr("Back to mail", "Retour au courrier"),
        Action::Exit(true),
        4,
    )
    .into()
}
impl Workspace {
    pub(crate) fn view(&self, width: f32) -> View<'_> {
        if self.ui["component"] == "workspace-v1" {
            let pages = items(&self.ui["screens"]);
            let mut tabs = row![back()].spacing(8);
            for (i, page) in pages.iter().enumerate() {
                tabs = tabs.push(btn(
                    string(&page["title"]),
                    Action::Screen(i),
                    if i == self.screen { 3 } else { 0 },
                ));
            }
            let page = &pages[self.screen];
            return panel(
                column![
                    tabs,
                    label(string(&page["title"]), 24),
                    scrollable(text(string(&page["text"])))
                ]
                .spacing(20),
                LIGHT,
                0.,
            )
            .padding([26, 84])
            .width(Fill)
            .height(Fill)
            .into();
        }
        let mut root = column![];
        if self.mode == Mode::Library {
            root = root.push(
                panel(
                    row![
                        back(),
                        space(),
                        input(
                            tr("Search templates", "Rechercher un modèle"),
                            &self.query,
                            Action::Query
                        )
                        .width(310),
                        btn(tr("Import", "Importer"), Action::Host("import"), 2),
                        named(
                            icon::plus,
                            tr("New template", "Nouveau modèle"),
                            Action::New(Mode::Visual),
                            1
                        )
                    ]
                    .align_y(Center)
                    .spacing(10),
                    LIGHT,
                    0.,
                )
                .padding(Padding::new(12.).left(83.))
                .width(Fill)
                .height(60),
            );
        } else {
            root = root.push(self.header(width));
        }
        if !self.notice.is_empty() {
            root = root.push(
                panel(text(&self.notice).size(13), PALE, 0.)
                    .width(Fill)
                    .padding(7),
            );
        }
        if self.mode == Mode::Library {
            root = root.push(self.library(width));
        } else {
            let visual = self.mode == Mode::Visual && !self.preview;
            let mut main = row![];
            if visual && self.left && width >= 990. {
                main = main.push(self.toolbox(width));
            }
            let mut center = column![self.controls()];
            if !self.preview && matches!(self.mode, Mode::Rich | Mode::Visual) {
                center = center.push(
                    panel(
                        row![
                            container(
                                formatting_bar(&self.editor, self.mode != Mode::Rich)
                                    .map(|event| Action::Format(Box::new(event)))
                            )
                            .width(Fill),
                            btn(tr("Plain text", "Texte brut"), Action::Mode(Mode::Plain), 0)
                        ]
                        .spacing(4)
                        .align_y(Center),
                        WHITE,
                        0.,
                    )
                    .width(Fill)
                    .padding(4),
                );
            }
            center = center.push(self.canvas());
            if !self.preview {
                center = center.push(self.footer(width));
            }
            main = main.push(center.width(Fill).height(Fill));
            if visual && self.right && width >= 820. {
                main = main.push(self.properties(width));
            }
            root = root.push(main.height(Fill));
        }
        let base = panel(root.width(Fill).height(Fill), LIGHT, 0.);
        if self.exit.is_none() && self.fields.is_empty() {
            return base.into();
        }
        let dialog = self.dialog();
        stack![
            base,
            opaque(
                container(dialog)
                    .style(|_| container::Style {
                        background: Some(Color::from_rgba8(16, 32, 55, 0.32).into()),
                        ..Default::default()
                    })
                    .center(Fill)
            )
        ]
        .into()
    }
    fn header(&self, width: f32) -> View<'_> {
        let mut left = row![
            if width > 1290. {
                back()
            } else {
                tool(icon::arrow_left, Action::Exit(true)).into()
            },
            named(
                icon::folder,
                tr("Templates", "Modèles"),
                Action::Exit(false),
                0
            ),
            icon::chevron_right().size(12),
            input(
                tr("Template name", "Nom du modèle"),
                &self.draft.name,
                Action::Name
            )
            .width(if width > 1320. { 190 } else { 128 })
        ]
        .align_y(Center)
        .spacing(4);
        if self.dirty() {
            left = left.push(text("●").size(12).color(BLUE));
        }
        let mut modes = row![].align_y(Center);
        for (mode, title) in [
            (Mode::Visual, tr("Visual", "Visuel")),
            (Mode::Rich, tr("Rich text", "Texte enrichi")),
            (Mode::Code, "HTML"),
        ] {
            modes = modes.push(btn(
                title,
                Action::Mode(mode),
                if self.mode == mode { 2 } else { 0 },
            ));
        }
        let mut right = row![
            tool(icon::undo, Action::Undo(false)),
            tool(icon::redo, Action::Undo(true)),
            named(
                icon::eye,
                if self.preview {
                    tr("Edit", "Modifier")
                } else {
                    tr("Preview", "Aperçu")
                },
                Action::Preview,
                2
            )
        ]
        .align_y(Center)
        .spacing(5);
        if !self.replace {
            right = right.push(named(
                icon::check,
                tr("Save", "Enregistrer"),
                Action::Save,
                1,
            ));
        }
        right = right.push(tool(icon::send, Action::Use));
        panel(
            row![
                left,
                space(),
                panel(modes, PALE, 10.).padding(2),
                space(),
                right
            ]
            .align_y(Center),
            LIGHT,
            0.,
        )
        .padding(Padding::new(11.).left(82.))
        .height(60)
        .width(Fill)
        .into()
    }
    fn library(&self, width: f32) -> View<'_> {
        let titles = [
            tr("My templates", "Mes modèles"),
            tr("Favorites", "Favoris"),
            tr("Community", "Communauté"),
        ];
        let mut sidebar = column![caption(tr("LIBRARY", "BIBLIOTHÈQUE"))].spacing(8);
        let icons: [Glyph; 3] = [icon::folder, icon::star, icon::layout_template];
        for (index, title) in titles.iter().enumerate() {
            sidebar = sidebar.push(
                named(
                    icons[index],
                    title,
                    Action::Folder(index),
                    if self.folder == index { 3 } else { 0 },
                )
                .padding(11)
                .width(Fill),
            );
        }
        if self.folder == 2 {
            sidebar = sidebar.push(named(
                icon::upload,
                tr("Contribute", "Contribuer"),
                Action::Host("publish"),
                4,
            ));
        }
        let mut work = column![label(titles[self.folder], 30)]
            .spacing(22)
            .width(Fill.max(1120.));
        if self.db["recovery"].is_object() {
            work = work.push(named(
                icon::clock,
                tr("Recover unsaved changes", "Récupérer les modifications"),
                Action::Restore,
                3,
            ));
        }
        if self.folder == 0 {
            let mut starts = row![].spacing(12);
            for (mode, title, desc, glyph) in [
                (
                    Mode::Visual,
                    tr("Build with blocks", "Composer par blocs"),
                    tr("Start from scratch", "Partir d’une page blanche"),
                    icon::layout_template as Glyph,
                ),
                (
                    Mode::Rich,
                    tr("Write text", "Écrire un texte"),
                    tr("Fonts, styles and lists", "Polices, styles et listes"),
                    icon::baseline,
                ),
                (
                    Mode::Plain,
                    tr("Plain text", "Texte brut"),
                    tr("No formatting", "Commencer sans mise en forme"),
                    icon::file_text,
                ),
                (
                    Mode::Code,
                    tr("Paste HTML", "Coller du HTML"),
                    tr("Edit source code", "Modifier le code source"),
                    icon::file,
                ),
            ] {
                starts = starts.push(
                    ctl(
                        row![
                            glyph().size(16).color(BLUE),
                            column![label(title, 13), caption(desc)].spacing(4)
                        ]
                        .align_y(Center)
                        .spacing(10),
                        Action::New(mode),
                        2,
                    )
                    .width(Fill)
                    .padding(14),
                );
            }
            work = work.push(panel(starts, PALE, 14.).width(Fill).padding(19));
        }
        let mut count = 0;
        let cols = if width >= 1320. {
            4
        } else if width >= 1024. {
            3
        } else {
            2
        };
        for (group, title) in [
            (0, tr("Saved templates", "Modèles enregistrés")),
            (3, tr("Community templates", "Modèles de la communauté")),
            (1, tr("Illustrated newsletters", "Lettres illustrées")),
            (2, tr("Everyday replies", "Réponses du quotidien")),
        ] {
            if (group == 0 && self.folder == 2)
                || (group == 3 && self.folder != 2)
                || (group != 0 && self.folder == 1)
            {
                continue;
            }
            let mut cards = Vec::new();
            for (index, model) in self.group(group).iter().enumerate() {
                let favorite = items(&self.db["favorites"]).contains(&model["id"]);
                if self.folder == 1 && !favorite {
                    continue;
                }
                if !format!("{} {}", string(&model["name"]), string(&model["subject"]))
                    .to_lowercase()
                    .contains(&self.query.trim().to_lowercase())
                {
                    continue;
                }
                cards.push(self.card(group, index, model, favorite));
            }
            if cards.is_empty() {
                continue;
            }
            count += cards.len();
            work = work.push(label(title, 18));
            let mut cards = cards.into_iter();
            while cards.len() > 0 {
                let mut line = row![].spacing(16);
                for _ in 0..cols {
                    line = line.push(cards.next().unwrap_or_else(|| space().into()));
                }
                work = work.push(line);
            }
        }
        if count == 0 {
            work = work.push(caption(tr(
                "No matching templates",
                "Aucun modèle correspondant",
            )));
        }
        row![
            panel(sidebar, PALE, 0.)
                .width(230)
                .height(Fill)
                .padding([26, 14]),
            scrollable(container(work).center_x(Fill).padding(32))
                .height(Fill)
                .width(Fill)
        ]
        .height(Fill)
        .into()
    }
    fn card<'a>(
        &'a self,
        group: usize,
        index: usize,
        model: &'a Value,
        favorite: bool,
    ) -> View<'a> {
        let head: View = if let Some(art) = model["cover"]
            .as_u64()
            .and_then(|i| self.assets.get(usize::try_from(i).ok()?))
        {
            image(art.clone())
                .width(Fill)
                .height(154)
                .content_fit(ContentFit::Cover)
                .border_radius(10)
                .into()
        } else {
            let colors = [
                Color::from_rgb8(239, 248, 245),
                LIGHT,
                Color::from_rgb8(248, 245, 251),
                Color::from_rgb8(252, 245, 246),
            ];
            let glyph: Glyph = [
                icon::check as Glyph,
                icon::clock,
                icon::file_text,
                icon::star,
            ][index % 4];
            let html = string(&model["html"]);
            let summary = if html.len() < 16000 {
                rte::EditorState::from_html(html).document.flattened_text()
            } else {
                string(&model["subject"]).into()
            };
            panel(
                column![
                    glyph().color(BLUE).size(17),
                    caption(summary.chars().take(145).collect::<String>())
                ]
                .spacing(14),
                colors[index % 4],
                10.,
            )
            .padding(16)
            .width(Fill)
            .height(154)
            .clip(true)
            .into()
        };
        let face = column![
            head,
            container(
                column![
                    label(string(&model["name"]), 14),
                    caption(string(&model["subject"]))
                ]
                .spacing(6)
            )
            .width(Fill)
            .height(70)
            .padding(14)
            .clip(true)
        ];
        let mut actions = row![
            btn(
                tr("Use this template", "Utiliser ce modèle"),
                Action::Open(group, index),
                4
            ),
            space()
        ]
        .align_y(Center);
        if let Some(id) = model["id"].as_str() {
            actions = actions.push(ctl(
                icon::star().size(15),
                Action::Favorite(id.to_owned()),
                if favorite { 3 } else { 0 },
            ));
        }
        actions = actions.push(tool(icon::send, Action::Quick(group, index)));
        panel(
            column![
                ctl(face, Action::Open(group, index), 0)
                    .padding(0)
                    .width(Fill),
                container(actions).padding(5)
            ],
            WHITE,
            13.,
        )
        .width(Fill)
        .clip(true)
        .into()
    }
    fn controls(&self) -> View<'_> {
        let mut controls = row![].align_y(Center).spacing(6);
        if self.mode == Mode::Visual && !self.preview {
            controls = controls.push(tool(icon::panel_right_open, Action::Panel(true)));
        }
        let device_icon = |mobile: bool| {
            if mobile {
                icon::smartphone()
            } else {
                icon::monitor()
            }
        };
        controls = controls
            .push(device_icon(self.mobile).size(crate::ui::layout::ICON_XL))
            .push(caption(format!("{} px", self.width())))
            .push(space());
        for mobile in [false, true] {
            controls = controls.push(ctl(
                device_icon(mobile).size(16),
                Action::Mobile(mobile),
                if self.mobile == mobile { 2 } else { 0 },
            ));
        }
        controls = controls
            .push(space())
            .push(tool(icon::minus, Action::Zoom(-10)))
            .push(btn(&format!("{} %", self.zoom), Action::Zoom(0), 0))
            .push(tool(icon::plus, Action::Zoom(10)));
        if self.mode == Mode::Visual && !self.preview {
            controls = controls.push(tool(icon::panel_right_close, Action::Panel(false)));
        }
        panel(controls, LIGHT, 0.)
            .width(Fill)
            .padding([9, 14])
            .height(54)
            .into()
    }
    fn footer(&self, width: f32) -> View<'_> {
        let personal = tr("Personal", "Personnel");
        let mut scopes = vec![personal.to_string()];
        let mut selected = personal.to_string();
        for account in items(&self.db["accounts"]) {
            let label = string(&account["label"]).to_owned();
            if account["id"] == self.draft.account {
                selected = label.clone();
            }
            scopes.push(label);
        }
        let mut bar = row![input(
            tr("Subject", "Objet"),
            &self.draft.subject,
            Action::Subject
        )]
        .spacing(6)
        .align_y(Center);
        if self.mode == Mode::Rich {
            bar = bar
                .push(input("https://", &self.link, Action::Link).width(154))
                .push(tool(icon::link, Action::ApplyLink));
        }
        if !self.replace {
            bar = bar.push(
                pick_list(Some(selected), scopes, String::clone)
                    .on_select(Action::Scope)
                    .text_size(13)
                    .width(if width < 1200. { 136 } else { 210 }),
            );
        }
        panel(
            bar.push(tool(icon::download, Action::Host("export")))
                .push(tool(icon::external_link, Action::Host("share"))),
            WHITE,
            0.,
        )
        .width(Fill)
        .padding(10)
        .into()
    }
    fn toolbox(&self, width: f32) -> View<'_> {
        let mut tabs = row![].spacing(3);
        for (index, title) in [tr("Blocks", "Blocs"), "Sections", "Images"]
            .iter()
            .enumerate()
        {
            tabs = tabs.push(
                btn(
                    title,
                    Action::Tab(index),
                    if index == self.tab { 2 } else { 0 },
                )
                .padding(7)
                .width(Fill),
            );
        }
        let mut tools = column![
            row![
                label(tr("Content", "Contenu"), 16),
                space(),
                tool(icon::panel_right_close, Action::Panel(true))
            ]
            .align_y(Center),
            panel(tabs, PALE, 10.).padding(3)
        ]
        .spacing(14);
        let name = |key: &str| {
            items(&self.ui["catalog"]["blocks"])
                .iter()
                .find(|block| block[0] == key)
                .map_or("", |block| string(&block[1]))
        };
        let add = |key: &str| Action::Add(key.to_owned());
        if self.tab == 0 {
            let tiles: [(&str, Glyph); 9] = [
                ("title", icon::heading),
                ("text", icon::baseline),
                ("image", icon::image),
                ("button", icon::zap),
                ("gallery", icon::copy),
                ("separator", icon::minus),
                ("space", icon::indent_increase),
                ("social", icon::users),
                ("markup", icon::file),
            ];
            let colors = [
                BLUE,
                BLUE,
                Color::from_rgb8(7, 146, 111),
                Color::from_rgb8(129, 90, 244),
                Color::from_rgb8(242, 101, 46),
                BLUE,
                BLUE,
                Color::from_rgb8(208, 50, 95),
                BLUE,
            ];
            for (r, chunk) in tiles.chunks(3).enumerate() {
                let mut line = row![].spacing(7);
                for (c, &(key, glyph)) in chunk.iter().enumerate() {
                    let tile = column![
                        glyph().size(18).color(colors[r * 3 + c]),
                        text(name(key)).size(11)
                    ]
                    .align_x(Center)
                    .spacing(8);
                    line = line.push(
                        mouse_area(
                            panel(container(tile).center(Fill), WHITE, 11.)
                                .width(Fill)
                                .height(72),
                        )
                        .on_press(Action::Grab(key.into()))
                        .on_release(add(key))
                        .interaction(iced::mouse::Interaction::Grab),
                    );
                }
                tools = tools.push(line);
            }
            tools = tools.push(label(tr("Layout", "Mise en page"), 13));
            let mut layouts = row![].spacing(6);
            for (index, weights) in [vec![1], vec![1, 1], vec![1, 1, 1], vec![1, 2]]
                .iter()
                .enumerate()
            {
                let mut columns = row![].spacing(3);
                for &weight in weights {
                    columns = columns.push(
                        panel(Space::new(), PALE, 3.)
                            .width(iced::Length::FillPortion(weight))
                            .height(24),
                    );
                }
                layouts = layouts.push(
                    ctl(columns, add(&format!("layout{index}")), 2)
                        .width(Fill)
                        .padding(6),
                );
            }
            tools = tools.push(layouts).push(label("Variables", 13));
            let mut tokens = row![].spacing(5);
            for key in ["first_name", "name", "email", "company", "signature"] {
                tokens = tokens.push(
                    ctl(
                        row![text("{}").size(12).color(BLUE), caption(variable(key))].spacing(5),
                        Action::Variable(key.into()),
                        2,
                    )
                    .padding(6),
                );
            }
            tools = tools.push(tokens.wrap().vertical_spacing(6)).push(row![
                input(
                    tr("Custom field", "Champ libre"),
                    &self.custom,
                    Action::Custom
                ),
                tool(icon::plus, Action::Variable(self.custom.clone()))
            ]);
        }
        if self.tab != 2 {
            tools = tools.push(label(tr("Reusable sections", "Sections réutilisables"), 13));
            for (index, key) in ["signature", "intro", "columns", "footer"]
                .iter()
                .enumerate()
            {
                let mut section = row![].align_y(Center).spacing(9);
                if let Some(art) = self.assets.get((index + 2) % 4) {
                    section = section.push(
                        image(art.clone())
                            .width(57)
                            .height(41)
                            .content_fit(ContentFit::Cover)
                            .border_radius(6),
                    );
                }
                tools = tools.push(
                    ctl(
                        section
                            .push(label(name(key), 12))
                            .push(space())
                            .push(icon::grip_vertical().size(12)),
                        add(key),
                        2,
                    )
                    .width(Fill),
                );
            }
        } else {
            for key in ["image", "gallery", "logo"] {
                tools = tools.push(named(icon::upload, name(key), add(key), 2).width(Fill));
            }
            for (index, art) in self.assets.iter().enumerate() {
                tools = tools.push(
                    ctl(
                        image(art.clone())
                            .width(Fill)
                            .height(92)
                            .content_fit(ContentFit::Cover)
                            .border_radius(8),
                        add(&format!("photo{index}")),
                        0,
                    )
                    .width(Fill),
                );
            }
        }
        panel(
            column![
                scrollable(container(tools).padding(17))
                    .width(Fill)
                    .height(Fill),
                container(named(
                    icon::folder,
                    tr("My templates", "Mes modèles"),
                    Action::Exit(false),
                    0
                ))
                .padding(12)
            ],
            WHITE,
            0.,
        )
        .width(if width < 1350. { 245 } else { 293 })
        .height(Fill)
        .into()
    }
    fn properties(&self, width: f32) -> View<'_> {
        let tabs = row![
            btn(
                tr("Block", "Bloc"),
                Action::Properties(false),
                if self.model { 0 } else { 4 }
            ),
            btn(
                tr("Template", "Modèle"),
                Action::Properties(true),
                if self.model { 4 } else { 0 }
            )
        ];
        let mut controls = column![tabs].spacing(16);
        if let Some(n) = self.current().filter(|_| !self.model) {
            let dimensions = self
                .resized()
                .map(|(width, height)| (format!("{width}px"), format!("{height}px")));
            let field = |key: &'static str, title: &str| {
                let value = match (key, &dimensions) {
                    ("width", Some((width, _))) => width.as_str(),
                    ("height", Some((_, height))) => height.as_str(),
                    _ => key
                        .strip_prefix('@')
                        .map_or_else(|| n.css(key), |attr| n.attr(attr)),
                };
                column![
                    caption(title),
                    input("", value, move |s| Action::Field(key, s))
                ]
                .spacing(4)
                .width(Fill)
            };
            controls = controls.push(
                row![
                    label(
                        if n.image() {
                            "Image"
                        } else {
                            tr("Text", "Texte")
                        },
                        16
                    ),
                    space(),
                    block_tools()
                ]
                .align_y(Center),
            );
            if n.image() {
                controls = controls
                    .push(named(
                        icon::image,
                        tr("Replace image", "Remplacer l’image"),
                        Action::Pick("replace".into()),
                        2,
                    ))
                    .push(field("@alt", tr("Alternative text", "Texte alternatif")))
                    .push(btn(
                        tr("Keep proportions", "Conserver les proportions"),
                        Action::Lock,
                        if self.lock { 3 } else { 2 },
                    ))
                    .push(btn(tr("Full width", "Pleine largeur"), Action::Full, 2));
            } else {
                controls = controls
                    .push(label(tr("Typography", "Typographie"), 13))
                    .push(
                        row![
                            field("font-family", tr("Font", "Police")),
                            field("font-size", tr("Size", "Taille"))
                        ]
                        .spacing(6),
                    )
                    .push(
                        row![
                            field("line-height", tr("Line height", "Interligne")),
                            field("letter-spacing", tr("Letter spacing", "Interlettrage"))
                        ]
                        .spacing(6),
                    )
                    .push(field("color", tr("Text color", "Couleur du texte")));
                if n.editable(&self.draft.html) {
                    controls = controls.push(btn(
                        if self.editing {
                            tr("Done", "Terminé")
                        } else {
                            tr("Edit text", "Modifier le texte")
                        },
                        if self.editing {
                            Action::EndEdit
                        } else {
                            Action::Edit
                        },
                        2,
                    ));
                }
            }
            controls = controls.push(
                row![
                    input("https://", &self.link, Action::Link),
                    tool(icon::link, Action::ApplyLink)
                ]
                .align_y(Center),
            );
            let mut align = row![].spacing(4);
            for (value, glyph) in [
                ("left", icon::align_left as Glyph),
                ("center", icon::align_center),
                ("right", icon::align_right),
                ("justify", icon::align_justify),
            ] {
                align = align.push(
                    ctl(
                        glyph().size(15),
                        Action::Align(value),
                        if n.css("text-align") == value { 3 } else { 2 },
                    )
                    .width(Fill),
                );
            }
            controls = controls
                .push(label(tr("Alignment", "Alignement"), 13))
                .push(align)
                .push(label(tr("Padding", "Marges internes"), 13))
                .push(
                    row![
                        field("padding-top", tr("Top", "Haut")),
                        field("padding-bottom", tr("Bottom", "Bas"))
                    ]
                    .spacing(6),
                )
                .push(
                    row![
                        field("padding-left", tr("Left", "Gauche")),
                        field("padding-right", tr("Right", "Droite"))
                    ]
                    .spacing(6),
                )
                .push(label(tr("Appearance", "Apparence"), 13))
                .push(field("background-color", tr("Background", "Arrière-plan")))
                .push(
                    row![
                        field("width", tr("Width", "Largeur")),
                        field("height", tr("Height", "Hauteur"))
                    ]
                    .spacing(6),
                )
                .push(
                    row![
                        field("margin", tr("Margin", "Marges")),
                        field("border-radius", tr("Radius", "Arrondis"))
                    ]
                    .spacing(6),
                )
                .push(field("border", tr("Border", "Bordure")));
        } else {
            controls = controls
                .push(label(tr("Template", "Modèle"), 16))
                .push(input(tr("Name", "Nom"), &self.draft.name, Action::Name))
                .push(input(
                    tr("Subject", "Objet"),
                    &self.draft.subject,
                    Action::Subject,
                ))
                .push(caption(tr(
                    "Select an item to edit its style.",
                    "Sélectionnez un élément pour modifier son style.",
                )));
            for index in super::document::roots(&self.nodes) {
                controls = controls.push(
                    btn(
                        &format!("{}  ·  {}", index + 1, self.nodes[index].tag),
                        Action::Select(index),
                        2,
                    )
                    .width(Fill),
                );
            }
        }
        panel(
            scrollable(container(controls).padding(17))
                .width(Fill)
                .height(Fill),
            WHITE,
            0.,
        )
        .width(if width < 1350. { 254 } else { 315 })
        .height(Fill)
        .into()
    }
    fn canvas(&self) -> View<'_> {
        let page: View = if self.preview || self.mode == Mode::Visual {
            self.paper()
        } else {
            let body: View = if self.mode == Mode::Rich {
                rte::rich_text_editor(&self.editor.body)
                    .on_action(|a| {
                        Action::Format(Box::new(
                            crate::ui::side_panel::templates::TemplatesMessage::Body(a),
                        ))
                    })
                    .width(Fill)
                    .height(Fill)
                    .font(crate::ui::widgets::mail_font())
                    .into()
            } else {
                text_editor(&self.source)
                    .on_action(Action::Source)
                    .height(Fill)
                    .padding(18)
                    .font(if self.mode == Mode::Code {
                        Font::MONOSPACE
                    } else {
                        Font::DEFAULT
                    })
                    .size(15)
                    .into()
            };
            panel(body, WHITE, 10.)
                .width(self.width() * f32::from(self.zoom) / 100.)
                .height(665)
                .padding(8)
                .into()
        };
        let area = scrollable(container(page).padding([26, 38]).center_x(Fill))
            .direction(scrollable::Direction::Both {
                vertical: Default::default(),
                horizontal: Default::default(),
            })
            .height(Fill)
            .width(Fill);
        let canvas = stack![iced::widget::canvas(Grid).width(Fill).height(Fill), area]
            .width(Fill)
            .height(Fill);
        if self.mode != Mode::Visual || self.preview {
            return canvas.into();
        }
        // Blocks and tools capture their own presses. Include the margins in the
        // gesture surface so a resize can also finish outside the paper.
        let surface = mouse_area(canvas)
            .on_press(Action::Deselect)
            .on_move(Action::Pointer)
            .on_release(Action::Release);
        if self.sizing.is_some() {
            surface.on_exit(Action::Release).into()
        } else {
            surface.into()
        }
    }
    fn paper(&self) -> View<'_> {
        let width = self.width() * f32::from(self.zoom) / 100.;
        let Some(page) = &self.painting else {
            return panel(Space::new(), WHITE, 10.)
                .width(width)
                .height(640)
                .into();
        };
        let width = page.width.max(width);
        let mut height = page.height.max(600.);
        let mut content = column![].width(width);
        let photo = self
            .area()
            .zip(self.resize_preview())
            .filter(|_| !self.preview && self.current().is_some_and(super::document::Node::image));
        // Only move the following rows if the picture occupies a row of its own.
        let row_photo = photo.filter(|(source, _)| {
            source.x.abs() < 0.5
                && page.areas.iter().all(|(_, other)| {
                    other.x < 0.5
                        || other.y + other.height <= source.y + 0.5
                        || other.y >= source.y + source.height - 0.5
                })
        });
        if let Some((source, target)) = row_photo {
            let below = source.y + source.height;
            height = (page.height + target.height - source.height).max(600.);
            let top = Rectangle {
                x: 0.,
                y: 0.,
                width,
                height: source.y,
            };
            let bottom = Rectangle {
                x: 0.,
                y: below,
                width,
                height: page.height - below,
            };
            if top.height > 0. {
                content = content.push(rendered_slice(page, top, top));
            }
            content = content.push(rendered_slice(page, source, target));
            if bottom.height > 0. {
                content = content.push(rendered_slice(page, bottom, bottom));
            }
        } else {
            for (handle, h) in &page.tiles {
                content = content.push(
                    image(handle.clone())
                        .width(width)
                        .height(*h)
                        .content_fit(ContentFit::Fill),
                );
            }
        }
        let mut layers = stack![
            container(content)
                .style(|_| container::Style {
                    background: Some(WHITE.into()),
                    ..Default::default()
                })
                .width(width)
                .height(height)
        ];
        if self.preview {
            return layers.into();
        }
        if self.nodes.is_empty() {
            layers = layers.push(
                pin(btn(
                    tr("Add text", "Ajouter du texte"),
                    Action::Add("text".into()),
                    3,
                ))
                .position(Point::new(22., 22.)),
            );
        }
        for &(index, rect) in &page.areas {
            if rect.width < 1. || rect.height < 1. || index >= self.nodes.len() {
                continue;
            }
            let node = &self.nodes[index];
            if node.tag == "div"
                && self.nodes.get(index + 1).is_some_and(|child| {
                    child.image()
                        && self.draft.html[node.inner.clone()].trim()
                            == &self.draft.html[child.range.clone()]
                })
            {
                // The blank space beside a resized image belongs to its layout wrapper.
                continue;
            }
            let mut rect = rect;
            if let Some((source, target)) = photo {
                if Some(index) == self.selected {
                    rect = target;
                } else if row_photo.is_some() && rect.y >= source.y + source.height - 0.5 {
                    rect.y += target.height - source.height;
                }
            }
            layers = layers.push(
                pin(
                    mouse_area(Space::new().width(rect.width).height(rect.height))
                        .on_press(Action::Select(index))
                        .on_release(Action::Drop(index))
                        .interaction(iced::mouse::Interaction::Pointer),
                )
                .position(rect.position()),
            );
        }
        if let Some(mut rect) = self.area() {
            if let Some(target) = self.resize_preview() {
                if photo.is_some() && row_photo.is_none() {
                    let picture = container(rendered_slice(page, rect, target))
                        .width(rect.width.max(target.width))
                        .height(rect.height.max(target.height))
                        .style(|_| container::Style {
                            background: Some(WHITE.into()),
                            ..Default::default()
                        });
                    layers = layers.push(pin(picture).position(rect.position()));
                }
                rect = target;
            }
            let frame = container(Space::new())
                .width(rect.width)
                .height(rect.height)
                .style(|_| container::Style {
                    border: edge(BLUE, 2., 0.),
                    ..Default::default()
                });
            layers = layers.push(pin(frame).position(rect.position()));
            if self.editing {
                let height = rect.height.max(68.);
                let body = rte::rich_text_editor(&self.editor.body)
                    .on_action(|a| {
                        Action::Format(Box::new(
                            crate::ui::side_panel::templates::TemplatesMessage::Body(a),
                        ))
                    })
                    .width(Fill)
                    .height(Fill)
                    .font(crate::ui::widgets::mail_font());
                layers = layers.push(
                    pin(opaque(
                        panel(body, WHITE, 3.)
                            .width(rect.width.max(124.))
                            .height(height)
                            .padding(5),
                    ))
                    .position(rect.position()),
                );
            }
            let toolbar = if self.current().is_some_and(super::document::Node::image) {
                panel(
                    row![
                        named(
                            icon::image,
                            tr("Replace", "Remplacer"),
                            Action::Pick("replace".into()),
                            0
                        ),
                        btn(tr("Full width", "Pleine largeur"), Action::Full, 4),
                        block_tools()
                    ]
                    .align_y(Center),
                    WHITE,
                    8.,
                )
            } else {
                panel(block_tools(), WHITE, 8.)
            };
            if self.sizing.is_none() {
                layers = layers.push(
                    pin(opaque(toolbar)).position(Point::new(
                        (rect.x + rect.width
                            - if self.current().is_some_and(super::document::Node::image) {
                                380.
                            } else {
                                139.
                            })
                        .max(0.),
                        if rect.y < 34. {
                            rect.y + rect.height + 5.
                        } else {
                            rect.y - 34.
                        },
                    )),
                );
            }
            for (h, v) in [
                (-1, -1),
                (0, -1),
                (1, -1),
                (-1, 0),
                (1, 0),
                (-1, 1),
                (0, 1),
                (1, 1),
            ] {
                let point = Point::new(
                    (rect.x + (1. + f32::from(h)) * rect.width * 0.5 - 5.).clamp(0., width - 10.),
                    (rect.y + (1. + f32::from(v)) * rect.height * 0.5 - 5.).max(0.),
                );
                let handle =
                    container(Space::new())
                        .width(10)
                        .height(10)
                        .style(|_| container::Style {
                            background: Some(WHITE.into()),
                            border: edge(BLUE, 1., 3.),
                            ..Default::default()
                        });
                layers = layers.push(
                    pin(mouse_area(handle)
                        .on_press(Action::Resize(h, v))
                        .interaction(iced::mouse::Interaction::Grabbing))
                    .position(point),
                );
            }
        }
        layers.into()
    }
    fn dialog(&self) -> View<'_> {
        let mut body = column![].spacing(15);
        if self.exit.is_some() {
            body = body
                .push(label(
                    tr("Save changes?", "Enregistrer les modifications ?"),
                    20,
                ))
                .push(if self.replace {
                    caption(tr("Apply to the draft", "Appliquer au brouillon")).into()
                } else {
                    View::from(
                        input(
                            tr("Template name", "Nom du modèle"),
                            &self.draft.name,
                            Action::Name,
                        )
                        .on_submit(Action::Save),
                    )
                })
                .push(
                    row![
                        btn(tr("Don’t save", "Ne pas enregistrer"), Action::Discard, 0),
                        space(),
                        btn(tr("Cancel", "Annuler"), Action::Cancel, 2),
                        btn(tr("Save", "Enregistrer"), Action::Save, 1)
                    ]
                    .spacing(8),
                );
        } else {
            body = body.push(label(tr("Personalize", "Personnaliser"), 20));
            for (i, (key, value)) in self.fields.iter().enumerate() {
                body = body.push(
                    column![
                        caption(variable(key)),
                        input("", value, move |s| Action::Fill(i, s))
                    ]
                    .spacing(5),
                );
            }
            body = body.push(
                row![
                    space(),
                    btn(tr("Cancel", "Annuler"), Action::Cancel, 2),
                    btn(tr("Insert", "Insérer"), Action::Confirm, 1)
                ]
                .spacing(8),
            );
        }
        panel(scrollable(body), WHITE, 16.)
            .width(510)
            .height(iced::Length::Shrink.max(560.))
            .padding(24)
            .into()
    }
}
fn block_tools<'a>() -> View<'a> {
    row![
        tool(icon::arrow_up, Action::Block(Operation::Up)),
        tool(icon::arrow_down, Action::Block(Operation::Down)),
        tool(icon::copy, Action::Block(Operation::Duplicate)),
        tool(icon::trash, Action::Block(Operation::Remove))
    ]
    .into()
}
pub(super) struct Grid;
impl<M> iced::widget::canvas::Program<M> for Grid {
    type State = iced::widget::canvas::Cache;
    fn draw(
        &self,
        state: &Self::State,
        renderer: &iced::Renderer,
        _: &iced::Theme,
        bounds: Rectangle,
        _: iced::mouse::Cursor,
    ) -> Vec<iced::widget::canvas::Geometry> {
        vec![state.draw(renderer, bounds.size(), |frame| {
            frame.fill_rectangle(Point::ORIGIN, bounds.size(), PALE);
            let mut row = 0.;
            while row < bounds.height {
                let mut col = 0.;
                while col < bounds.width {
                    frame.fill_rectangle(
                        Point::new(col, row),
                        iced::Size::new(1.5, 1.5),
                        Color::from_rgb8(211, 222, 238),
                    );
                    col += 16.;
                }
                row += 16.;
            }
        })]
    }
}
