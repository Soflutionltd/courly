use super::{
    Action::*,
    document::{FONTS, asset_bytes, bounds},
    *,
};
use crate::{font, icon};
use iced::{
    Alignment::Center,
    Border, Color, ContentFit, Element,
    Length::Fill,
    widget::{
        Space, button, column, container, image, mouse_area, opaque, pick_list, row, scrollable,
        slider, stack, text, text_input, toggler,
    },
};
type View<'a> = Element<'a, Action>;
type Glyph = fn() -> iced::widget::Text<'static>;
const WHITE: Color = Color::WHITE;
const INK: Color = Color::from_rgb8(22, 35, 57);
const BLUE: Color = Color::from_rgb8(16, 105, 232);
const LIGHT: Color = Color::from_rgb8(236, 244, 255);
const LINE: Color = Color::from_rgb8(218, 227, 239);
fn space() -> Space {
    Space::new().width(Fill)
}
fn label<'a>(s: impl Into<String>, size: u32) -> iced::widget::Text<'a> {
    text(s.into()).size(size).font(font::text_semibold())
}
fn border(color: Color, radius: f32) -> Border {
    Border {
        color,
        width: 1.,
        radius: radius.into(),
    }
}
fn panel<'a>(
    body: impl Into<View<'a>>,
    bg: Color,
    radius: f32,
) -> iced::widget::Container<'a, Action> {
    container(body).style(move |_| container::Style {
        background: Some(bg.into()),
        text_color: Some(INK),
        border: border(LINE, radius),
        ..Default::default()
    })
}
fn ctl<'a>(
    body: impl Into<View<'a>>,
    action: Action,
    kind: u8,
) -> iced::widget::Button<'a, Action> {
    button(body)
        .padding([7, 9])
        .on_press(action)
        .style(move |_, status| {
            let hover = matches!(status, button::Status::Hovered | button::Status::Pressed);
            let (bg, fg, line) = match kind {
                1 => (BLUE, WHITE, BLUE),
                2 => (LIGHT, BLUE, BLUE),
                3 => (WHITE, BLUE, LINE),
                4 => (WHITE, INK, BLUE),
                5 if hover => (LIGHT, INK, LINE),
                5 => (WHITE, INK, LINE),
                _ if hover => (LIGHT, BLUE, LIGHT),
                _ => (WHITE, INK, WHITE),
            };
            button::Style {
                background: Some(bg.into()),
                text_color: fg,
                border: border(line, 7.),
                ..Default::default()
            }
        })
}
fn btn<'a>(glyph: Glyph, title: &str, action: Action, kind: u8) -> View<'a> {
    let mut content = row![glyph().size(16)].spacing(7).align_y(Center);
    if !title.is_empty() {
        content = content.push(label(title, 13));
    }
    ctl(content, action, kind).into()
}
fn azur_input<'a>(hint: &str, value: &str) -> iced::widget::TextInput<'a, Action> {
    text_input(hint.to_owned(), value.to_owned()).style(|_, status| {
        let mut style = text_input::default(&iced::Theme::Light, status);
        style.value = INK;
        style.background = WHITE.into();
        style.border = border(
            if matches!(status, text_input::Status::Focused { .. }) {
                BLUE
            } else {
                LINE
            },
            7.,
        );
        style
    })
}
fn flag<'a>(title: &str, key: &'static str, selected: bool) -> View<'a> {
    row![
        text(title.to_owned()).size(13),
        space(),
        toggler(selected)
            .size(18)
            .on_toggle(move |on| Field(key, if on { "yes" } else { "no" }.into()))
    ]
    .align_y(Center)
    .into()
}
pub(super) fn title(key: &str) -> &'static str {
    match key {
        "source" => "HTML",
        "identity" => tr("Identity", "Identité"),
        "photo" => tr("Photo", "Photo"),
        "logo" => "Logo",
        "banner" => tr("Banner", "Bannière"),
        "button" => tr("Button", "Bouton"),
        "social" => tr("Social media", "Réseaux sociaux"),
        "legal" => tr("Legal notice", "Mentions légales"),
        "hand" => tr("Handwritten signature", "Signature manuscrite"),
        "qr" => tr("QR code", "Code QR"),
        "note" => tr("Custom text", "Texte libre"),
        "eco" => tr("Environmental note", "Mention écologique"),
        "professional" => tr("Professional", "Professionnelle"),
        "personal" => tr("Personal", "Personnelle"),
        "compact" => tr("Short reply", "Réponse courte"),
        "stacked" => tr("Vertical", "Verticale"),
        "editorial" => tr("Editorial", "Éditoriale"),
        "minimal" => tr("Minimal", "Minimaliste"),
        _ => "",
    }
}
#[derive(Default)]
pub(super) struct Thumbnails(Vec<(std::sync::Weak<str>, image::Handle)>);
impl Thumbnails {
    fn get(&mut self, doc: &Design, key: &str) -> Option<image::Handle> {
        let src = doc.fields.get(key)?;
        let id = Arc::downgrade(src);
        self.0.retain(|(weak, _)| weak.strong_count() > 0);
        if let Some((_, handle)) = self.0.iter().find(|(weak, _)| weak.ptr_eq(&id)) {
            return Some(handle.clone());
        }
        let handle = image::Handle::from_bytes(asset_bytes(src)?);
        self.0.push((id, handle.clone()));
        Some(handle)
    }
}
impl Editor {
    fn preview_image(&self, doc: &Design, key: &str, width: f32, height: f32) -> View<'static> {
        if let Some(handle) = self.thumbnails.borrow_mut().get(doc, key) {
            return image(handle)
                .width(width)
                .height(height)
                .content_fit(ContentFit::Contain)
                .into();
        }
        container(icon::user().size(21).color(BLUE))
            .center_x(width)
            .center_y(height)
            .style(|_| container::Style {
                background: Some(LIGHT.into()),
                border: border(LIGHT, 21.),
                ..Default::default()
            })
            .into()
    }
    fn top(&self, width: f32) -> View<'_> {
        let full = width > 1230.;
        let mut bar = row![
            btn(
                icon::arrow_left,
                if full && self.from_settings {
                    tr("Back to settings", "Retour aux paramètres")
                } else if full {
                    tr("Return to mail", "Retour au courrier")
                } else {
                    ""
                },
                Navigate(Next::Close),
                0
            ),
            icon::pencil(),
            label("Signatures", 16),
            icon::chevron_right(),
            azur_input(
                tr("Signature name", "Nom de la signature"),
                &self.draft.name
            )
            .on_input(|s| Field("signature", s))
            .padding(8)
            .size(14)
            .width(if full { 220. } else { 145. }),
        ]
        .spacing(7)
        .align_y(Center);
        if self.dirty() {
            bar = bar.push(text("●").size(11).color(BLUE));
        }
        bar = bar
            .push(space())
            .push(ctl(
                text("HTML").size(13),
                Section("source"),
                if self.section == "source" && self.tab == 0 {
                    2
                } else {
                    0
                },
            ))
            .push(btn(icon::undo, "", Undo(false), 0))
            .push(btn(icon::redo, "", Undo(true), 0))
            .push(btn(
                icon::upload,
                if full { tr("Import", "Importer") } else { "" },
                Navigate(Next::Import),
                0,
            ))
            .push(btn(
                icon::download,
                if full { tr("Export", "Exporter") } else { "" },
                Tab(4),
                0,
            ))
            .push(btn(
                icon::copy,
                if full { tr("Copy", "Copier") } else { "" },
                CopyBody,
                3,
            ))
            .push(btn(
                icon::send,
                if full { tr("Use", "Utiliser") } else { "" },
                ApplyToDraft,
                3,
            ))
            .push(btn(
                icon::check,
                if width > 805. {
                    tr("Save", "Enregistrer")
                } else {
                    ""
                },
                Save,
                1,
            ));
        panel(bar.padding([10, 14]), WHITE, 0.).width(Fill).into()
    }
    fn left_panel(&self, width: f32) -> View<'_> {
        let mut list = column![
            row![
                label(tr("My signatures", "Mes signatures"), 16),
                space(),
                btn(icon::folder, "", FolderField, 0),
                btn(icon::plus, "", Navigate(Next::New), 0)
            ]
            .align_y(Center)
        ]
        .spacing(10);
        let addresses = self
            .accounts
            .iter()
            .map(|a| (a.id.clone(), a.email.clone()))
            .collect::<Vec<_>>();
        let current = addresses
            .iter()
            .find(|(id, _)| id == &self.draft.account)
            .cloned();
        list = list
            .push(
                pick_list(current, addresses, |a: &(String, String)| a.1.clone())
                    .on_select(|(id, _)| Navigate(Next::Account(id)))
                    .width(Fill)
                    .text_size(13),
            )
            .push(
                ctl(
                    row![
                        icon::layout_template().size(crate::ui::layout::ICON_XL),
                        text(tr("Browse templates", "Parcourir les modèles"))
                            .size(crate::ui::layout::TEXT_LG)
                            .font(font::text_semibold()),
                        space(),
                        icon::chevron_right().size(crate::ui::layout::ICON_MD)
                    ]
                    .spacing(crate::ui::layout::SPACE_XS)
                    .align_y(Center),
                    Tab(3),
                    if self.tab == 3 { 2 } else { 3 },
                )
                .width(Fill),
            )
            .push(
                azur_input(
                    tr("Search signatures", "Rechercher une signature"),
                    &self.query,
                )
                .on_input(Search)
                .padding(8)
                .size(13),
            );
        if self.editing_folder {
            list = list.push(self.field(
                "folder",
                tr("Folder for this signature", "Dossier de cette signature"),
            ));
            let folders: std::collections::BTreeSet<_> = self
                .list
                .iter()
                .filter(|d| d.account == self.draft.account)
                .map(|d| d.design.get("folder"))
                .filter(|v| !v.is_empty())
                .map(str::to_owned)
                .collect();
            for name in folders {
                list = list.push(btn(icon::folder, &name, Field("folder", name.clone()), 0));
            }
            list = list.push(btn(
                icon::x,
                tr("Remove from folder", "Sortir du dossier"),
                Field("folder", String::new()),
                0,
            ));
        }
        let mut cards: Vec<_> = self
            .list
            .iter()
            .enumerate()
            .filter(|(_, s)| s.account == self.draft.account)
            .map(|(i, s)| (Some(i), s))
            .collect();
        if self.draft.id.is_none() {
            cards.insert(0, (None, &self.draft));
        }
        let mut groups = std::collections::BTreeMap::new();
        let query = self.query.trim().to_lowercase();
        for (index, saved) in cards {
            let item = if saved.id == self.draft.id {
                &self.draft
            } else {
                saved
            };
            let folder = item.design.get("folder").trim();
            if ![folder, &item.name, item.design.get("name")]
                .iter()
                .any(|v| v.to_lowercase().contains(&query))
            {
                continue;
            }
            groups
                .entry(folder)
                .or_insert_with(Vec::new)
                .push((index, item));
        }
        for (folder, items) in groups {
            if !folder.is_empty() {
                let collapsed = self.collapsed.contains(folder) && query.is_empty();
                list = list.push(
                    ctl(
                        row![
                            if collapsed {
                                icon::chevron_right()
                            } else {
                                icon::chevron_down()
                            },
                            icon::folder(),
                            label(folder, 14),
                            space(),
                            text(items.len().to_string()).size(12)
                        ]
                        .spacing(7)
                        .align_y(Center),
                        ToggleFolder(folder.into()),
                        0,
                    )
                    .width(Fill),
                );
                if collapsed {
                    continue;
                }
            }
            for (index, item) in items {
                let active = item.id == self.draft.id;
                let doc = &item.design;
                let role = match (item.new_mail, item.replies) {
                    (true, true) => tr("New mail and replies", "Nouveaux messages et réponses"),
                    (true, false) => tr("New messages", "Nouveaux messages"),
                    (false, true) => tr("Replies", "Réponses"),
                    _ => tr("On demand", "À la demande"),
                };
                let media = if !doc.get("photo").is_empty() {
                    "photo"
                } else if !doc.get("logo").is_empty() {
                    "logo"
                } else {
                    "banner"
                };
                let mut line = row![
                    self.preview_image(doc, media, 42., 34.),
                    column![label(&item.name, 13), text(role).size(12)]
                        .spacing(3)
                        .width(Fill)
                ]
                .spacing(9)
                .align_y(Center);
                if active {
                    line = line.push(icon::check().color(BLUE));
                }
                list = list.push(
                    ctl(
                        line,
                        if active {
                            Tab(0)
                        } else {
                            index.map_or(Tab(0), |i| Navigate(Next::Load(i)))
                        },
                        if active { 2 } else { 0 },
                    )
                    .padding(9)
                    .width(Fill),
                );
            }
        }
        list = list
            .push(row![
                btn(icon::edit, tr("Edit", "Modifier"), Tab(0), 0),
                btn(icon::copy, tr("Duplicate", "Dupliquer"), Duplicate, 0)
            ])
            .push(btn(
                icon::folder,
                tr("Move to folder", "Ranger dans un dossier"),
                FolderField,
                0,
            ))
            .push(label(tr("Add an element", "Ajouter un élément"), 15));
        let tiles: [(&str, Glyph, Action); 6] = [
            ("note", icon::heading, Section("note")),
            ("photo", icon::image, Photo("photo")),
            ("logo", icon::layout_template, Photo("logo")),
            ("button", icon::external_link, Section("button")),
            ("social", icon::globe, Section("social")),
            ("banner", icon::image, Photo("banner")),
        ];
        for group in tiles.chunks(3) {
            let mut line = row![].spacing(6);
            for (key, glyph, action) in group {
                line = line.push(
                    ctl(
                        column![glyph().size(20), text(title(key)).size(11)]
                            .spacing(6)
                            .align_x(Center)
                            .width(Fill),
                        action.clone(),
                        3,
                    )
                    .width(Fill)
                    .padding([11, 1]),
                );
            }
            list = list.push(line);
        }
        panel(scrollable(list.padding(13)).height(Fill), WHITE, 0.)
            .width(width)
            .height(Fill)
            .into()
    }
    fn field(&self, key: &'static str, caption: &str) -> View<'_> {
        column![
            text(caption.to_owned()).size(12),
            azur_input("", self.draft.design.get(key))
                .size(13)
                .padding(8)
                .on_input(move |s| Field(key, s))
        ]
        .spacing(5)
        .into()
    }
    fn size_field(&self, key: &'static str, caption: &str) -> View<'_> {
        let value = if key == "note_size" {
            self.draft.design.note_size()
        } else if key == "social_size" {
            self.draft.design.icon_size()
        } else {
            self.draft.design.size(key)
        };
        let (min, max) = bounds(key);
        let unit = if matches!(key, "radius" | "banner_size") {
            "%"
        } else {
            "px"
        };
        column![
            row![
                text(caption.to_owned()).size(12),
                space(),
                label(format!("{value} {unit}"), 12)
            ],
            slider(min..=max, value, move |v| Size(key, v))
        ]
        .spacing(4)
        .into()
    }
    fn media(&self, key: &'static str) -> View<'_> {
        let doc = &self.draft.design;
        let (size, alt) = match key {
            "banner" => ("banner_size", "banner_alt"),
            "logo" => ("logo_size", "logo_alt"),
            "hand" => ("hand_size", "hand_alt"),
            _ => ("photo_size", "photo_alt"),
        };
        let mut line = row![
            self.preview_image(doc, key, 56., 56.),
            btn(
                icon::image,
                if doc.get(key).is_empty() {
                    tr("Choose", "Choisir")
                } else {
                    if key == "photo" {
                        tr("Replace photo", "Remplacer la photo")
                    } else {
                        tr("Replace", "Remplacer")
                    }
                },
                Photo(key),
                3
            )
        ]
        .spacing(8)
        .align_y(Center);
        if !doc.get(key).is_empty() {
            if key == "photo" {
                line = line.push(btn(
                    icon::settings,
                    "",
                    Section(if self.section == "photo" {
                        "identity"
                    } else {
                        "photo"
                    }),
                    0,
                ));
            }
            line = line.push(btn(icon::trash, "", Field(key, String::new()), 0));
        }
        let mut group = column![line].spacing(9);
        if !doc.get(key).is_empty() && (key != "photo" || self.section == "photo") {
            group = group
                .push(self.field(alt, tr("Alternative text", "Texte alternatif")))
                .push(self.size_field(size, tr("Width", "Largeur")));
            if key == "photo" {
                group = group.push(self.size_field("radius", tr("Corners", "Arrondi")));
            }
        }
        group.into()
    }
    fn content(&self) -> View<'_> {
        let mut form = column![].spacing(10);
        for key in [
            "source", "identity", "logo", "hand", "social", "banner", "button", "qr", "note",
            "eco", "legal",
        ] {
            let active = self.section == key || key == "identity" && self.section == "photo";
            form = form.push(
                ctl(
                    row![
                        label(title(key), 14),
                        space(),
                        if active {
                            icon::chevron_up()
                        } else {
                            icon::chevron_down()
                        }
                    ]
                    .align_y(Center),
                    Section(if active { "" } else { key }),
                    0,
                )
                .width(Fill)
                .padding([6, 0]),
            );
            if !active {
                continue;
            }
            match key {
                "source" => {
                    form = form.push(text(tr("Paste a signature fragment above the visual blocks, or convert the whole signature to edit its HTML.", "Collez du HTML au-dessus des blocs visuels ou convertissez toute la signature pour modifier son code.")).size(12))
                        .push(iced::widget::text_editor(&self.html).font(iced::Font::MONOSPACE).size(12).padding(8).height(230).on_action(Html));
                    if self.draft.design.get("source").is_empty() {
                        form = form.push(btn(
                            icon::file_text,
                            tr("Convert blocks to HTML", "Convertir les blocs en HTML"),
                            ConvertHtml,
                            3,
                        ));
                    }
                }
                "identity" => {
                    form = form
                        .push(self.media("photo"))
                        .push(self.field("name", tr("Full name", "Nom complet")))
                        .push(self.field("title", tr("Job title", "Fonction")))
                        .push(self.field("company", tr("Company", "Entreprise")))
                        .push(label(tr("Contact details", "Coordonnées"), 15));
                    for (field, glyph, hint) in [
                        ("email", icon::mail as Glyph, tr("Email", "Adresse e-mail")),
                        ("phone", icon::smartphone as Glyph, tr("Phone", "Téléphone")),
                        ("site", icon::globe as Glyph, "https://"),
                        ("address", icon::pin as Glyph, tr("Address", "Adresse")),
                    ] {
                        form = form.push(
                            row![
                                glyph().color(INK),
                                azur_input(hint, self.draft.design.get(field))
                                    .on_input(move |s| Field(field, s))
                                    .padding(8)
                                    .size(13)
                            ]
                            .spacing(10)
                            .align_y(Center),
                        );
                    }
                    for (index, (name, value)) in self.draft.design.extra.iter().enumerate() {
                        form = form.push(
                            row![
                                azur_input(tr("Label", "Libellé"), name)
                                    .size(12)
                                    .padding(7)
                                    .on_input(move |s| Extra(index, false, s)),
                                azur_input(tr("Value", "Valeur"), value)
                                    .size(12)
                                    .padding(7)
                                    .on_input(move |s| Extra(index, true, s)),
                                btn(icon::trash, "", Remove(index), 0)
                            ]
                            .spacing(4),
                        );
                    }
                    if self.draft.design.extra.len() < 24 {
                        form =
                            form.push(btn(icon::plus, tr("Add field", "Ajouter un champ"), Add, 3));
                    }
                }
                "hand" | "logo" => form = form.push(self.media(key)),
                "banner" => {
                    form = form
                        .push(self.media(key))
                        .push(text(tr("Banner link", "Lien de la bannière")).size(12))
                        .push(
                            azur_input("https://", self.draft.design.banner_url())
                                .on_input(|v| Field("banner_url", v))
                                .size(13)
                                .padding(8),
                        );
                }
                "eco" => {
                    form=form.push(btn(icon::plus,tr("Save paper","Économiser le papier"),Field("eco",tr("Please consider the environment before printing this email.","Pensons à l’environnement. N’imprimez ce message que si nécessaire.").into()),3))
                    .push(self.field("eco",tr("Custom message","Message personnalisé")))
                    .push(btn(icon::trash,tr("Remove","Retirer"),Field("eco",String::new()),0));
                }
                "button" => {
                    form = form
                        .push(self.field("button", tr("Button label", "Libellé")))
                        .push(self.field("url", tr("Button link", "Lien du bouton")))
                        .push(self.size_field("round", tr("Corners", "Arrondi")));
                }
                "social" => {
                    let doc = &self.draft.design;
                    let mode = doc.get("social_mode");
                    for choices in [
                        [
                            ("brand", tr("Brand", "Original")),
                            ("black", tr("Black", "Noir")),
                            ("white", tr("White", "Blanc")),
                        ],
                        [
                            ("accent", tr("Accent", "Thème")),
                            ("text", tr("Text", "Texte")),
                            ("", ""),
                        ],
                    ] {
                        let mut controls = row![].spacing(4);
                        for (id, caption) in choices.into_iter().filter(|(id, _)| !id.is_empty()) {
                            controls = controls.push(ctl(
                                text(caption).size(12),
                                Field("social_mode", id.into()),
                                if mode == id || mode.is_empty() && id == "text" {
                                    2
                                } else {
                                    0
                                },
                            ));
                        }
                        form = form.push(controls);
                    }
                    let mut shapes = row![].spacing(4);
                    for (id, caption) in [
                        ("circle", tr("Round", "Rond")),
                        ("square", tr("Square", "Carré")),
                        ("plain", tr("Symbol", "Symbole")),
                    ] {
                        shapes = shapes.push(ctl(
                            text(caption).size(12),
                            Field("shape", id.into()),
                            if doc.get("shape") == id { 2 } else { 0 },
                        ));
                    }
                    form = form
                        .push(shapes)
                        .push(self.size_field("social_size", tr("Icon size", "Taille des icônes")));
                    for network in social::NETWORKS
                        .iter()
                        .filter(|n| doc.fields.contains_key(n.key))
                    {
                        let id = network.key;
                        form = form
                            .push(
                                row![
                                    label(network.name, 13),
                                    space(),
                                    btn(icon::trash, "", RemoveNetwork(id), 0)
                                ]
                                .align_y(Center),
                            )
                            .push(
                                azur_input("https://", doc.get(id))
                                    .on_input(move |v| Field(id, v))
                                    .padding(8)
                                    .size(13),
                            );
                        if mode == "brand" {
                            form = form.push(self.field(
                                network.color_key,
                                tr("Custom color (#RRGGBB)", "Couleur personnalisée (#RRGGBB)"),
                            ));
                        }
                    }
                    let available: Vec<_> = social::NETWORKS
                        .iter()
                        .filter(|n| !doc.fields.contains_key(n.key))
                        .map(|n| n.name)
                        .collect();
                    if !available.is_empty() {
                        form = form.push(
                            pick_list(None::<&str>, available, |name: &&str| (*name).to_owned())
                                .on_select(|name| {
                                    social::NETWORKS
                                        .iter()
                                        .find(|n| n.name == name)
                                        .map_or(Section("social"), |n| Field(n.key, String::new()))
                                })
                                .width(Fill)
                                .text_size(13)
                                .placeholder(tr("Add network", "Ajouter un réseau")),
                        );
                    }
                }
                "qr" => {
                    form = form
                        .push(self.field("qr", "URL (https://)"))
                        .push(self.size_field("qr_size", tr("Size", "Taille")));
                }
                _ => {
                    let doc = &self.draft.design;
                    for (i, line) in doc.get(key).split('\n').enumerate() {
                        form = form.push(
                            row![
                                azur_input(title(key), line)
                                    .size(13)
                                    .padding(8)
                                    .on_input(move |s| TextLine(key, i, Some(s))),
                                btn(icon::trash, "", TextLine(key, i, None), 0)
                            ]
                            .spacing(4)
                            .align_y(Center),
                        );
                    }
                    form = form.push(btn(
                        icon::plus,
                        tr("Add line", "Ajouter une ligne"),
                        TextLine(key, usize::MAX, Some(String::new())),
                        3,
                    ));
                    if key == "note" {
                        form = form
                            .push(self.size_field("note_size", tr("Text size", "Taille du texte")))
                            .push(self.field(
                                "note_color",
                                tr("Text color (#RRGGBB)", "Couleur du texte (#RRGGBB)"),
                            ))
                            .push(flag(
                                tr("Bold", "Gras"),
                                "note_bold",
                                doc.get("note_bold") == "yes",
                            ))
                            .push(flag(
                                tr("Italic", "Italique"),
                                "note_italic",
                                doc.get("note_italic") == "yes",
                            ));
                    }
                }
            }
        }
        form.into()
    }
    fn style_form(&self) -> View<'_> {
        let doc = &self.draft.design;
        let mut form = column![label(tr("Typography", "Typographie"), 15)].spacing(11);
        for (key, caption, size) in [
            ("title_font", tr("Name", "Nom"), "name_size"),
            ("font", tr("Details", "Coordonnées"), "size"),
        ] {
            form = form
                .push(text(caption).size(12))
                .push(
                    pick_list(
                        Some(doc.get(key).to_owned()),
                        FONTS.map(String::from),
                        String::clone,
                    )
                    .on_select(move |v| Field(key, v))
                    .width(Fill)
                    .text_size(13),
                )
                .push(self.size_field(size, tr("Size", "Taille")));
        }
        let mut formats = row![].spacing(4);
        for (key, glyph) in [
            ("bold", icon::bold as Glyph),
            ("italic", icon::italic as Glyph),
            ("underline", icon::underline as Glyph),
        ] {
            let on = if key == "bold" {
                doc.get(key) != "no"
            } else {
                doc.get(key) == "yes"
            };
            formats = formats.push(btn(
                glyph,
                "",
                Field(key, if on { "no" } else { "yes" }.into()),
                if on { 2 } else { 0 },
            ));
        }
        for (key, glyph) in [
            ("left", icon::align_left as Glyph),
            ("center", icon::align_center as Glyph),
            ("right", icon::align_right as Glyph),
        ] {
            formats = formats.push(btn(
                glyph,
                "",
                Field("align", key.into()),
                if doc.get("align") == key { 2 } else { 0 },
            ));
        }
        form = form.push(formats).push(label(tr("Colors", "Couleurs"), 15));
        for (key, caption) in [
            ("ink", tr("Text", "Texte")),
            ("accent", tr("Accent", "Accent")),
            ("background", tr("Background", "Fond")),
        ] {
            let mut palette = row![].spacing(6);
            for value in [
                "#103F43", "#167866", "#1069E8", "#6736AB", "#913652", "#AF602C", "#212936",
                "#FFFFFF",
            ] {
                let color = Color::from_rgb8(
                    u8::from_str_radix(&value[1..3], 16).expect("red"),
                    u8::from_str_radix(&value[3..5], 16).expect("green"),
                    u8::from_str_radix(&value[5..7], 16).expect("blue"),
                );
                palette = palette.push(
                    ctl(
                        panel(Space::new().width(18).height(18), color, 9.),
                        Field(key, value.to_owned()),
                        0,
                    )
                    .padding(2),
                );
            }
            form = form.push(self.field(key, caption)).push(palette);
        }
        form = form.push(label(tr("Layout", "Mise en page"), 15));
        for (key, caption) in [
            ("gap", tr("Spacing", "Espacement")),
            ("width", tr("Width", "Largeur")),
            ("border", tr("Border", "Bordure")),
        ] {
            form = form.push(self.size_field(key, caption));
        }
        form = form.push(flag(
            tr("Separators", "Séparateurs"),
            "divider",
            doc.get("divider") != "no",
        ));
        for (index, kind) in doc.order.iter().enumerate() {
            let mut line = row![icon::grip_vertical(), text(title(kind)).size(13), space()]
                .align_y(Center)
                .spacing(5);
            if index > 0 {
                line = line.push(btn(icon::arrow_up, "", Move(index, index - 1), 0));
            }
            if index + 1 < doc.order.len() {
                line = line.push(btn(icon::arrow_down, "", Move(index, index + 1), 0));
            }
            let item = mouse_area(
                panel(
                    line,
                    if self.drag == Some(index) {
                        LIGHT
                    } else {
                        WHITE
                    },
                    6.,
                )
                .padding(4),
            )
            .interaction(iced::mouse::Interaction::Grab)
            .on_press(StartDrag(Some(index)))
            .on_release(self.drag.map_or(StartDrag(None), |from| Move(from, index)));
            form = form.push(item);
        }
        form.into()
    }
    fn template_gallery(&self, width: f32) -> View<'_> {
        use crate::ui::layout::{SPACE_SM, SPACE_XS, TEXT_MD, TEXT_TITLE, TEXT_XL};
        let active = self.draft.design.get("collection");
        let mut layouts = column![
            text(tr("Templates", "Modèles"))
                .font(font::text_semibold())
                .size(TEXT_TITLE),
            text(tr(
                "Choose a design. Only your own details, links and buttons will appear.",
                "Choisissez un modèle. Seuls vos coordonnées, liens et boutons seront repris."
            ))
            .size(TEXT_MD)
            .color(INK),
        ]
        .spacing(SPACE_SM);
        for (index, template) in catalog::COLLECTION.iter().enumerate() {
            if self.loading_gallery && index >= self.gallery.len() {
                return layouts.into();
            }
            let selected = active == template.name;
            let mut heading = row![
                text(template.name)
                    .font(font::text_semibold())
                    .size(TEXT_XL),
                space()
            ]
            .align_y(Center);
            if selected {
                heading = heading.push(icon::check().color(BLUE));
            }
            let mut item = column![heading].spacing(SPACE_XS);
            if let Some(page) = self.gallery.get(index) {
                let scale = (width - 4. * SPACE_SM - 2. * SPACE_XS) / page.width;
                let mut tiles = column![];
                for (handle, height) in &page.tiles {
                    tiles = tiles.push(
                        image(handle.clone())
                            .width(page.width * scale)
                            .height(*height * scale)
                            .content_fit(ContentFit::Fill),
                    );
                }
                item = item.push(tiles);
            }
            layouts = layouts.push(
                ctl(item, Template(index), if selected { 2 } else { 5 })
                    .padding(SPACE_SM)
                    .width(Fill),
            );
        }
        layouts = layouts.push(label(tr("Basic layouts", "Dispositions simples"), 14));
        for layout in LAYOUTS {
            layouts = layouts.push(
                ctl(
                    row![icon::layout_template(), label(title(layout), 14)].spacing(SPACE_XS),
                    Layout(layout),
                    if active.is_empty() && self.draft.design.layout == layout {
                        2
                    } else {
                        3
                    },
                )
                .width(Fill)
                .padding(SPACE_SM),
            );
        }
        layouts.into()
    }

    fn inspector(&self, width: f32) -> View<'_> {
        let mut tabs = row![];
        for (index, title) in (0u8..).zip([
            tr("Content", "Contenu"),
            "Style",
            tr("Rules", "Règles"),
            tr("Templates", "Modèles"),
        ]) {
            let selected = self.tab == index;
            let line = if selected { BLUE } else { LINE };
            tabs = tabs.push(
                column![
                    ctl(
                        container(
                            text(title)
                                .size(crate::ui::layout::TEXT_LG)
                                .font(font::text_semibold())
                                .color(if selected { BLUE } else { INK })
                        )
                        .center_x(Fill),
                        Tab(index),
                        0
                    )
                    .padding([13, 1])
                    .width(Fill),
                    container(Space::new())
                        .width(Fill)
                        .height(3)
                        .style(move |_| container::Style {
                            background: Some(line.into()),
                            ..Default::default()
                        })
                ]
                .width(Fill),
            );
        }
        let body:View=match self.tab{
            0=>self.content(),1=>self.style_form(),
            2=>{
                let mut form=column![label(tr("Mailbox","Boîte mail"),15)].spacing(11);
                for account in &self.accounts{
                    form=form.push(ctl(text(&account.email).size(13),Navigate(Next::Account(account.id.clone())),if account.id==self.draft.account{2}else{3}).width(Fill));
                }
                if self.draft.rule.starts_with("hash:"){
                    form=form.push(text(tr("A recipient rule is active. Its address has not synced yet.","Une règle de destinataire est active. Son adresse n’est pas encore synchronisée.")).size(13))
                    .push(btn(icon::x,tr("Remove rule","Retirer la règle"),Field("rule",String::new()),3));
                }
                form.push(label(tr("Use by default","Par défaut"),15))
                    .push(flag(tr("New messages","Nouveaux messages"),"new",self.draft.new_mail))
                    .push(flag(tr("Replies","Réponses"),"reply",self.draft.replies))
                    .push(label(tr("Recipient","Destinataire"),15))
                    .push(azur_input("name@example.com / @example.com",if self.draft.rule.starts_with("hash:"){""}else{&self.draft.rule}).size(13).padding(8).on_input(|v|Field("rule",v)))
                    .push(text(if self.draft.rule.starts_with("hash:"){
                        tr("Use Remove rule to disable it.","Utilisez Retirer la règle pour la désactiver.")
                    }else if !self.draft.rule.is_empty() && (self.draft.new_mail||self.draft.replies){
                        tr("This signature is also a default for other recipients.","Cette signature s’applique aussi par défaut à d’autres destinataires.")
                    }else{
                        tr("Match a single recipient or an exact domain. Leave blank for no rule.","Pour un destinataire unique ou un domaine exact. Laissez vide pour désactiver la règle.")
                    }).size(12)).into()
            }
            3=>self.template_gallery(width),
            _=>column![
                label(tr("Export signature","Exporter la signature"),15),
                btn(icon::edit,tr("Editable Courly file","Fichier Courly modifiable"),Export(files::Format::Courly),3),
                btn(icon::file_text,"HTML",Export(files::Format::Html),3),
                btn(icon::file,tr("Plain text","Texte brut"),Export(files::Format::Text),3),
                label(tr("Team","Équipe"),15),
                text(tr("Keep the brand. Each person imports the layout with their own mailbox details.","Chaque personne importe la charte avec les coordonnées de sa boîte.")).size(13),
                btn(icon::users,tr("Team template","Modèle d'équipe"),Export(files::Format::Team),3)
            ].spacing(12).into()
        };
        panel(
            column![
                tabs,
                scrollable(container(body).width(Fill).padding(17))
                    .id("signature-inspector")
                    .height(Fill)
            ],
            WHITE,
            0.,
        )
        .width(width)
        .height(Fill)
        .into()
    }
    fn canvas(&self, compact: bool) -> View<'_> {
        let controls = row![
            btn(icon::panel_right_close, "", ToggleLeft(compact), 0),
            label(tr("Preview", "Aperçu"), 14),
            space(),
            btn(
                icon::monitor,
                "",
                Mobile(false),
                if self.mobile { 0 } else { 2 }
            ),
            btn(
                icon::smartphone,
                "",
                Mobile(true),
                if self.mobile { 2 } else { 0 }
            ),
            btn(if self.dark { icon::sun } else { icon::moon }, "", Dark, 0),
            space(),
            btn(icon::minus, "", Zoom(-1), 0),
            text(format!("{} %", i16::from(self.zoom) * 10)).size(13),
            btn(icon::plus, "", Zoom(1), 0),
            btn(icon::panel_right_open, "", ToggleRight(compact), 0)
        ]
        .align_y(Center)
        .spacing(4)
        .padding([8, 10]);
        let (width, zoom) = self.dimensions();
        let fg = if self.dark { WHITE } else { INK };
        let opening = iced::widget::text_editor(&self.opening)
            .on_action(Opening)
            .placeholder(tr("Add a sign-off…", "Ajouter une formule de politesse…"))
            .size(crate::ui::layout::TEXT_TITLE * zoom)
            .height(iced::Length::Shrink)
            .padding(0)
            .wrapping(iced::widget::text::Wrapping::WordOrGlyph)
            .style(move |_, _| text_editor::Style {
                background: Color::TRANSPARENT.into(),
                border: Border::default(),
                value: fg,
                placeholder: fg.scale_alpha(0.6),
                selection: BLUE.scale_alpha(0.28),
            });
        let mut content = column![opening]
            .spacing(crate::ui::layout::SPACE_XS * zoom)
            .width(width * zoom);
        if let Some(preview) = &self.preview {
            let mut signature = column![];
            for (handle, height) in &preview.tiles {
                signature = signature.push(
                    image(handle.clone())
                        .width(preview.width)
                        .height(*height)
                        .content_fit(ContentFit::Fill),
                );
            }
            let mut interactive = stack![signature]
                .width(preview.width)
                .height(preview.height);
            for &(id, rect) in &preview.areas {
                let Some(&key) = document::TARGETS.get(id) else {
                    continue;
                };
                if rect.width < 1. || rect.height < 1. {
                    continue;
                }
                let media = document::MEDIA.contains(&key) || key == "qr";
                let action = if media || key == "social" {
                    Section(key)
                } else if self.draft.design.get(key).contains('\n') {
                    Section(text_section(key))
                } else {
                    interactive = interactive.push(
                        iced::widget::pin(opaque(self.inline_input(key, rect)))
                            .position(rect.position()),
                    );
                    continue;
                };
                interactive = interactive.push(
                    iced::widget::pin(
                        mouse_area(Space::new().width(rect.width).height(rect.height))
                            .interaction(if media {
                                iced::mouse::Interaction::Pointer
                            } else {
                                iced::mouse::Interaction::Text
                            })
                            .on_press(action),
                    )
                    .position(rect.position()),
                );
                if media && self.section == key && self.tab == 0 {
                    let dimension = match key {
                        "banner" => "banner_size",
                        "hand" => "hand_size",
                        "logo" => "logo_size",
                        "qr" => "qr_size",
                        _ => "photo_size",
                    };
                    let units = f32::from(self.draft.design.size(dimension)) / rect.width;
                    let outline = container(Space::new())
                        .id("signature-selected-media")
                        .width(rect.width)
                        .height(rect.height)
                        .style(|_| container::Style {
                            border: border(BLUE, 2.),
                            ..Default::default()
                        });
                    interactive =
                        interactive.push(iced::widget::pin(outline).position(rect.position()));
                    for fraction in [0., 0.5, 1.] {
                        let handle = container(Space::new()).width(11).height(11).style(|_| {
                            container::Style {
                                background: Some(WHITE.into()),
                                border: border(BLUE, 3.),
                                ..Default::default()
                            }
                        });
                        interactive = interactive.push(
                            iced::widget::pin(
                                mouse_area(handle)
                                    .on_press(Resize(dimension, units))
                                    .interaction(iced::mouse::Interaction::Grabbing),
                            )
                            .position(iced::Point::new(
                                (rect.x + rect.width - 7.).min(preview.width - 11.).max(0.),
                                (rect.y + fraction * rect.height - 5.)
                                    .min(preview.height - 11.)
                                    .max(0.),
                            )),
                        );
                    }
                }
            }
            if let Some(key) = self.editing {
                let color = if key == "button" { WHITE } else { BLUE };
                for (rect, selected) in self.inline_marks(key) {
                    let mark = container(Space::new())
                        .width(rect.width)
                        .height(rect.height)
                        .style(move |_| container::Style {
                            background: Some(
                                if selected {
                                    color.scale_alpha(0.28)
                                } else {
                                    color
                                }
                                .into(),
                            ),
                            ..Default::default()
                        });
                    interactive =
                        interactive.push(iced::widget::pin(mark).position(rect.position()));
                }
            }
            content = content.push(interactive);
        }
        let sheet = panel(
            content,
            if self.dark {
                Color::from_rgb8(30, 39, 53)
            } else {
                WHITE
            },
            12.,
        )
        .padding(if self.mobile { 12 } else { 30 });
        let area = scrollable(
            mouse_area(container(sheet).padding([52, 25]).center_x(Fill)).on_press(Edit(None)),
        )
        .id("signature-preview")
        .direction(scrollable::Direction::Both {
            vertical: Default::default(),
            horizontal: Default::default(),
        })
        .height(Fill)
        .width(Fill);
        let gesture = mouse_area(area)
            .on_move(Pointer)
            .on_release(Release)
            .on_exit(Release);
        let mut canvas = column![panel(controls, WHITE, 0.).width(Fill)];
        let info = if !self.error.is_empty() {
            &self.error
        } else {
            &self.notice
        };
        if !info.is_empty() {
            canvas = canvas.push(panel(text(info).size(13), LIGHT, 0.).padding(8).width(Fill));
        }
        canvas
            .push(
                stack![
                    iced::widget::canvas(super::super::view::Grid)
                        .width(Fill)
                        .height(Fill),
                    gesture
                ]
                .height(Fill)
                .width(Fill),
            )
            .width(Fill)
            .into()
    }
    pub(crate) fn view(&self, width: f32) -> View<'_> {
        let mut panes = row![].height(Fill);
        if self.left && (width > 1010. || self.compact_left) {
            panes = panes.push(self.left_panel((width * 0.195).clamp(236., 320.)));
        }
        panes = panes.push(self.canvas(width <= 1010.));
        if self.right && (width > 1010. || !self.compact_left) {
            panes = panes.push(self.inspector((width * 0.235).clamp(295., 390.)));
        }
        let page = column![self.top(width), panes];
        if self.pending.is_some() || self.busy {
            let dialog: View = if self.busy {
                text(tr("Working...", "Opération en cours...")).into()
            } else {
                column![
                    label(tr("Save changes?", "Enregistrer les modifications ?"), 17),
                    row![
                        btn(icon::x, tr("Cancel", "Annuler"), Cancel, 0),
                        btn(
                            icon::trash,
                            tr("Don't save", "Ne pas enregistrer"),
                            Discard,
                            3
                        ),
                        btn(icon::check, tr("Save", "Enregistrer"), Save, 1)
                    ]
                    .spacing(8)
                ]
                .spacing(20)
                .into()
            };
            return stack![
                page,
                opaque(
                    container(panel(dialog, WHITE, 12.).padding(24))
                        .center_x(Fill)
                        .center_y(Fill)
                        .style(|_| container::Style {
                            background: Some(Color::from_rgba(0.06, 0.12, 0.22, 0.28).into()),
                            ..Default::default()
                        })
                )
            ]
            .into();
        }
        page.into()
    }
}
