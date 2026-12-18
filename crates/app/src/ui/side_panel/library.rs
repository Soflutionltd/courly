//! The signed catalog and the local installation are separate sources:
//! installed extensions remain manageable even when the network is down.
use super::{
    SidePanelMessage,
    extensions::{self, Status},
};
use crate::{
    Message,
    extension_store::{Action, Manifest, TEMPLATES},
    icon,
    ui::{
        layout::*,
        settings::{Settings, SettingsMessage},
        theme::{self, ButtonClass, azur},
        widgets,
    },
};
use iced::widget::{
    Space, button, checkbox, column, container, responsive, row, scrollable, svg, text, text_input,
};
use iced::{Alignment, Element, Length};
use rust_i18n::t;
use std::collections::BTreeMap;

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    Installed,
    Updates,
    Writing,
    Other,
}
#[derive(Default)]
pub struct Browser {
    query: String,
    filter: Filter,
    list: bool,
    details: Option<String>,
}
#[derive(Debug, Clone)]
pub enum Event {
    Search(String),
    Select(Filter),
    List(bool),
    Details(String),
}
#[derive(Debug, PartialEq, Eq)]
enum Banner {
    Artwork,
    TemplateDetails,
}

impl Browser {
    fn banner(&self) -> Option<Banner> {
        match self.details.as_deref() {
            None if self.filter == Filter::All && self.query.trim().is_empty() => {
                Some(Banner::Artwork)
            }
            Some(TEMPLATES) if self.filter != Filter::Updates => Some(Banner::TemplateDetails),
            _ => None,
        }
    }

    pub fn update(&mut self, event: Event) {
        match event {
            Event::Search(value) => {
                self.query = value;
                self.details = None;
            }
            Event::Select(filter) => {
                self.filter = filter;
                self.query.clear();
                self.details = None;
            }
            Event::List(list) => self.list = list,
            Event::Details(id) => self.details = (self.details.as_ref() != Some(&id)).then_some(id),
        }
    }
}
fn browse(event: Event) -> Message {
    Message::SidePanel(SidePanelMessage::Browse(event))
}
fn market(action: Action) -> Message {
    Message::Settings(SettingsMessage::Market(action))
}
pub fn search(state: &Browser) -> Element<'_, Message> {
    let field = text_input(t!("azur.find_ext"), &state.query)
        .size(TEXT_LG)
        .padding(PAD_INPUT)
        .id("extension-search")
        .on_input(|input| browse(Event::Search(input)))
        .style(theme::TextInputClass::TitleSearch.style());
    let suffix: Element<'_, Message> = if state.query.is_empty() {
        text(if cfg!(target_os = "macos") {
            "⌘ K"
        } else {
            "Ctrl K"
        })
        .size(TEXT_SM)
        .style(text::secondary)
        .into()
    } else {
        widgets::nav_icon_button(icon::x(), false, browse(Event::Search(String::new())))
    };
    container(
        row![
            icon::search().size(ICON_XL).style(text::secondary),
            field,
            suffix
        ]
        .align_y(Alignment::Center),
    )
    .padding([0., SPACE_SM])
    .style(theme::ContainerClass::TitleSearchField.style())
    .into()
}
fn section<'a>(name: &str) -> Element<'a, Message> {
    container(
        text(name.to_uppercase())
            .size(TEXT_SM)
            .font(crate::font::text_semibold())
            .style(text::secondary),
    )
    .padding([SPACE_XS, SPACE_XS])
    .into()
}
fn small_label<'a>(name: impl text::IntoFragment<'a>) -> iced::widget::Text<'a> {
    text(name).size(TEXT_MD).font(crate::font::text_semibold())
}
fn sidebar<'a>(
    settings: &'a Settings,
    state: &Browser,
    composing: bool,
    has_other: bool,
) -> Element<'a, Message> {
    let registry = &settings.extensions;
    let back = if composing {
        t!("ext.back_editor")
    } else {
        t!("ext.back_mail")
    };
    let mut nav = column![
        button(
            container(
                row![icon::arrow_left().size(ICON_XL), small_label(back)]
                    .align_y(Alignment::Center)
                    .spacing(SPACE_XS)
            )
            .center_x(Length::Fill)
        )
        .on_press(Message::SidePanel(SidePanelMessage::BackToMail))
        .style(ButtonClass::Primary.style())
        .padding(PAD_BUTTON),
        Space::new().height(SPACE_XS),
        section(&t!("azur.library"))
    ];
    for (filter, label, glyph) in [
        (Filter::All, t!("azur.all"), icon::layout_template()),
        (Filter::Installed, t!("azur.installed"), icon::check()),
        (Filter::Updates, t!("azur.updates"), icon::refresh()),
        (Filter::Writing, t!("azur.writing"), icon::pencil()),
        (Filter::Other, t!("azur.other"), icon::folder()),
    ] {
        if filter == Filter::Writing {
            nav = nav
                .push(Space::new().height(SPACE_SM))
                .push(section(&t!("azur.categories")));
        }
        if filter == Filter::Other && !has_other {
            continue;
        }
        let mut face = row![glyph.size(ICON_XL), text(label).size(TEXT_LG)]
            .align_y(Alignment::Center)
            .spacing(SPACE_XS);
        if filter == Filter::Installed {
            face = face
                .push(Space::new().width(Length::Fill))
                .push(widgets::count_badge(
                    i64::try_from(registry.packages.len()).unwrap_or(i64::MAX),
                ));
        }
        nav = nav.push(
            button(container(face).width(Length::Fill))
                .padding([SPACE_XS, SPACE_XS])
                .style(
                    ButtonClass::Nav {
                        active: state.filter == filter,
                    }
                    .style(),
                )
                .on_press(browse(Event::Select(filter))),
        );
    }
    let check = button(
        row![
            icon::refresh().size(ICON_MD),
            text(if settings.marketplace.busy {
                t!("ext.checking")
            } else {
                t!("ext.check")
            })
            .size(TEXT_MD)
        ]
        .spacing(SPACE_XS)
        .align_y(Alignment::Center),
    )
    .style(ButtonClass::Action.style())
    .on_press_maybe((!settings.marketplace.busy).then(|| market(Action::Check)));
    container(
        column![
            scrollable(nav).height(Length::Fill),
            widgets::divider(),
            check
        ]
        .spacing(SPACE_XS),
    )
    .width(AZUR_SIDEBAR)
    .height(Length::Fill)
    .padding(AZUR_SECTION)
    .style(azur::sidebar)
    .into()
}
fn rating<'a>(settings: &Settings, id: &str) -> Element<'a, Message> {
    let poll = settings
        .marketplace
        .catalog
        .as_ref()
        .and_then(|catalog| catalog.ratings.get(id));
    let score = poll.and_then(crate::extension_store::Rating::score);
    let filled = score.map_or(0.0, |(mean, _)| mean.round());
    let stars = (0..5).fold(row![].spacing(SPACE_XXS), |line, index| {
        if f64::from(index) < filled {
            line.push(
                svg(svg::Handle::from_memory(include_bytes!(
                    "../../../../../assets/azur/star.svg"
                )))
                .width(ICON_MD)
                .height(ICON_MD)
                .style(|_, _| svg::Style {
                    color: Some(iced::Color::from_rgb8(241, 155, 15)),
                }),
            )
        } else {
            line.push(icon::star().size(ICON_MD).style(text::secondary))
        }
    });
    let label = match score {
        Some((mean, total)) => {
            let number = format!("{mean:.1}");
            let localized = if rust_i18n::locale().starts_with("fr") {
                number.replace('.', ",")
            } else {
                number
            };
            format!("{localized}/5 ({total})")
        }
        None if poll.is_some() => t!("azur.no_reviews").into_owned(),
        None => t!("azur.unrated").into_owned(),
    };
    let mut line = row![stars, text(label).size(TEXT_SM).style(text::secondary)]
        .align_y(Alignment::Center)
        .spacing(SPACE_XS);
    if poll.is_some() {
        line = line.push(
            button(small_label(t!("azur.vote")))
                .style(ButtonClass::Action.style())
                .on_press_maybe(
                    (!settings.marketplace.busy).then(|| market(Action::Rate(id.to_owned()))),
                ),
        );
    }
    line.into()
}

fn studio_preview<'a>() -> Element<'a, Message> {
    use iced::widget::image::Handle;
    use std::sync::LazyLock;
    // Keep each RGBA thumbnail below Iced's synchronous upload limit (2 MiB).
    fn decode(bytes: &[u8]) -> Handle {
        let pixels = image::load_from_memory(bytes)
            .expect("bundled Studio preview must be a valid PNG")
            .into_rgba8();
        Handle::from_rgba(pixels.width(), pixels.height(), pixels.into_raw())
    }
    static EN: LazyLock<Handle> =
        LazyLock::new(|| decode(include_bytes!("../../../../../assets/azur/studio.png")));
    static FR: LazyLock<Handle> =
        LazyLock::new(|| decode(include_bytes!("../../../../../assets/azur/studio-fr.png")));
    let preview = if rust_i18n::locale().starts_with("fr") {
        &*FR
    } else {
        &*EN
    };
    iced::widget::image(preview.clone())
        .width(Length::Fill)
        .height(AZUR_FEATURE * 2.0)
        .content_fit(iced::ContentFit::Contain)
        .into()
}

fn card_artwork<'a>(height: f32) -> Element<'a, Message> {
    svg(svg::Handle::from_memory(
        include_bytes!("../../../../../assets/azur/feature.svg").as_slice(),
    ))
    .width(Length::Fill)
    .height(height)
    .content_fit(iced::ContentFit::Contain)
    .into()
}

fn template_header<'a>(settings: &'a Settings, version: Option<&'a str>) -> Element<'a, Message> {
    responsive(move |size| {
        let mut actions = row![].align_y(Alignment::Center).spacing(SPACE_XS);
        if settings.extensions.enabled() {
            actions = actions.push(
                button(small_label(t!("ext.open")))
                    .padding(PAD_BUTTON)
                    .style(ButtonClass::Primary.style())
                    .on_press_maybe(
                        (!settings.marketplace.busy)
                            .then(|| market(Action::Launch(TEMPLATES.into()))),
                    ),
            );
        }
        actions = actions.push(
            button(small_label(t!("settings.common.back")))
                .style(ButtonClass::Secondary.style())
                .padding(PAD_BUTTON)
                .on_press(browse(Event::Details(TEMPLATES.into()))),
        );
        if let Some(version) = version {
            actions = actions.push(
                text(format!("v{version}"))
                    .size(TEXT_SM)
                    .style(text::secondary),
            );
        }
        let info = column![
            row![
                azur::templates(SPACE_XXL),
                column![
                    text(t!("azur.featured").to_uppercase())
                        .size(TEXT_SM)
                        .font(crate::font::text_semibold())
                        .style(theme::TextClass::Accent.style()),
                    text(t!("ext.name"))
                        .size(AZUR_SUBJECT)
                        .font(crate::font::text_bold())
                ]
                .spacing(SPACE_XXS)
            ]
            .spacing(SPACE_SM)
            .align_y(Alignment::Center),
            text(t!("azur.summary")).size(TEXT_XL),
            rating(settings, TEMPLATES),
            actions
        ]
        .spacing(SPACE_MD);
        let mut banner = row![
            container(info)
                .padding(SPACE_LG)
                .width(Length::FillPortion(1).max(u32::from(AZUR_FEATURE_ART)))
        ]
        .align_y(Alignment::Center);
        if size.width >= 2. * f32::from(AZUR_TILE) {
            banner =
                banner.push(container(card_artwork(AZUR_FEATURE)).width(Length::FillPortion(1)));
        }
        container(banner)
            .width(Length::Fill)
            .clip(true)
            .style(azur::feature)
    })
    .width(Length::Fill)
    .height(Length::Shrink)
    .into()
}
fn description(meta: &Manifest) -> &str {
    if rust_i18n::locale().starts_with("fr") && !meta.description_fr.is_empty() {
        &meta.description_fr
    } else {
        &meta.description
    }
}
fn grid_columns(width: f32) -> usize {
    let unit = f32::from(AZUR_TILE);
    if width >= 3. * unit {
        3
    } else if width >= 2. * unit {
        2
    } else {
        1
    }
}

fn logo<'a>(id: &str) -> Element<'a, Message> {
    match id {
        TEMPLATES => azur::templates(SPACE_XXL),
        crate::extension_store::SIGNATURES => svg(svg::Handle::from_memory(include_bytes!(
            "../../../../../assets/azur/signatures.svg"
        )))
        .width(SPACE_XXL)
        .height(SPACE_XXL)
        .into(),
        _ => icon::puzzle()
            .size(ICON_HERO)
            .style(theme::TextClass::Accent.style())
            .into(),
    }
}

fn entry<'a>(
    settings: &'a Settings,
    meta: Option<&'a Manifest>,
    list: bool,
) -> Element<'a, Message> {
    // Templates can be known locally before a signed catalog is available.
    let id = meta.map_or(TEMPLATES, |manifest| manifest.id.as_str());
    let local = settings.extensions.packages.get(id);
    let (installed, enabled) = if id == TEMPLATES {
        (
            settings.extensions.templates != Status::Absent,
            settings.extensions.enabled(),
        )
    } else {
        (
            local.is_some(),
            local.is_some_and(|package| package.enabled),
        )
    };
    let idle = !settings.marketplace.busy;
    let details = || browse(Event::Details(id.to_owned()));
    let name = match meta {
        Some(manifest) if id != TEMPLATES => manifest.name.clone(),
        _ => t!("ext.name").into_owned(),
    };
    let mut heading = row![
        text(name)
            .size(TEXT_TITLE)
            .font(crate::font::text_semibold())
    ]
    .align_y(Alignment::Center)
    .spacing(SPACE_XS);
    if let Some(manifest) = meta {
        heading = heading.push(
            text(format!("v{}", manifest.version))
                .size(TEXT_SM)
                .style(text::secondary),
        );
    }
    let control = checkbox(enabled)
        .size(ICON_RAIL)
        .spacing(SPACE_XS)
        .on_toggle_maybe(idle.then_some(move |on| {
            if !installed {
                market(Action::Install(id.to_owned()))
            } else if id == TEMPLATES {
                Message::Settings(SettingsMessage::Extension(extensions::Change::Enable(on)))
            } else {
                market(Action::Toggle(id.to_owned(), on))
            }
        }));
    let control = iced::widget::tooltip(
        control,
        text(if installed {
            t!("ext.active")
        } else {
            t!("ext.add")
        })
        .size(TEXT_MD),
        iced::widget::tooltip::Position::Top,
    )
    .style(theme::ContainerClass::SelectMenu.style());
    let mut info = column![
        button(heading)
            .padding(0)
            .style(ButtonClass::Action.style())
            .on_press(details()),
        rating(settings, id)
    ]
    .spacing(SPACE_XS);
    if list {
        let summary = match meta {
            Some(manifest) if id != TEMPLATES => description(manifest).to_owned(),
            _ => t!("ext.description").into_owned(),
        };
        info = info.push(text(summary).size(TEXT_MD).style(text::secondary));
    }
    let mut actions = row![].spacing(SPACE_SM).align_y(Alignment::Center);
    if enabled {
        actions = actions.push(
            button(small_label(t!("ext.open")))
                .style(ButtonClass::Action.style())
                .padding(0)
                .on_press_maybe(idle.then(|| market(Action::Launch(id.to_owned())))),
        );
    } else if !installed {
        actions = actions.push(
            button(small_label(t!("ext.add")))
                .style(ButtonClass::Action.style())
                .padding(0)
                .on_press_maybe(idle.then(|| market(Action::Install(id.to_owned())))),
        );
    }
    actions = actions.push(
        button(small_label(t!("azur.details")))
            .style(ButtonClass::Action.style())
            .padding(0)
            .on_press(details()),
    );
    row![
        button(logo(id))
            .padding(0)
            .style(ButtonClass::Action.style())
            .on_press(details()),
        info.push(actions).width(Length::Fill),
        control
    ]
    .spacing(SPACE_SM)
    .width(Length::Fill)
    .into()
}

pub fn view<'a>(
    settings: &'a Settings,
    state: &'a Browser,
    composing: bool,
) -> Element<'a, Message> {
    responsive(move |size| {
        let available = size.width - AZUR_SIDEBAR - 1. - 2. * AZUR_GUTTER;
        content(settings, state, composing, available)
    })
    .into()
}

fn content<'a>(
    settings: &'a Settings,
    state: &'a Browser,
    composing: bool,
    available: f32,
) -> Element<'a, Message> {
    let market_state = &settings.marketplace;
    let registry = &settings.extensions;
    let mut entries = BTreeMap::new();
    if let Some(catalog) = &market_state.catalog {
        for entry in &catalog.entries {
            entries.insert(entry.manifest.id.as_str(), &entry.manifest);
        }
    }
    for (id, local) in &registry.packages {
        entries.insert(id.as_str(), &local.current.manifest);
    }
    if let Ok(entry) = crate::extension_store::bundled_signatures() {
        entries
            .entry(crate::extension_store::SIGNATURES)
            .or_insert(&entry.manifest);
    }
    let template = entries.remove(TEMPLATES);
    let query = state.query.trim().to_lowercase();
    let installed = registry.templates != Status::Absent;
    let show_template = state.filter != Filter::Other
        && (state.filter != Filter::Installed || installed)
        && [
            t!("ext.name").as_ref(),
            t!("ext.description").as_ref(),
            "templates",
            "soflution",
        ]
        .iter()
        .any(|name| name.to_lowercase().contains(&query));
    let sidebar = sidebar(settings, state, composing, !entries.is_empty());
    let mut header = row![
        text(t!("ext.library"))
            .size(TEXT_LIBRARY_HEADING)
            .font(crate::font::text_bold()),
        Space::new().width(Length::Fill)
    ]
    .align_y(Alignment::Center)
    .spacing(SPACE_XXS);
    for (list, glyph, label) in [
        (false, icon::layout_template(), t!("azur.grid")),
        (true, icon::list(), t!("azur.list")),
    ] {
        header = header.push(
            iced::widget::tooltip(
                widgets::nav_icon_button(glyph, state.list == list, browse(Event::List(list))),
                text(label).size(TEXT_MD),
                iced::widget::tooltip::Position::Bottom,
            )
            .style(theme::ContainerClass::SelectMenu.style()),
        );
    }
    let mut body = column![header].spacing(SPACE_LG);
    match state.banner() {
        Some(Banner::Artwork) => {
            let width = available.clamp(0., f32::from(AZUR_FEATURE_ART));
            let height = width * AZUR_FEATURE / f32::from(AZUR_FEATURE_ART);
            body = body.push(
                container(card_artwork(height))
                    .width(Length::Fill)
                    .clip(true)
                    .style(azur::feature),
            );
        }
        Some(Banner::TemplateDetails) if show_template => {
            body = body.push(template_header(
                settings,
                template.map(|meta| meta.version.as_str()),
            ));
        }
        _ => {}
    }
    if let Some(id) = state.details.as_deref().filter(|id| *id != TEMPLATES)
        && let Some(meta) = entries.get(id)
    {
        let action = |label: std::borrow::Cow<'static, str>, act| {
            button(small_label(label))
                .padding(PAD_BUTTON)
                .style(ButtonClass::Secondary.style())
                .on_press_maybe((!market_state.busy).then(|| market(act)))
        };
        let mut detail = column![
            row![
                logo(id),
                text(&meta.name)
                    .size(TEXT_HEADING)
                    .font(crate::font::text_bold())
            ]
            .align_y(Alignment::Center)
            .spacing(SPACE_SM),
            rating(settings, id),
            text(description(meta)).size(TEXT_LG),
            text(format!("{} · v{}", meta.publisher, meta.version)).size(TEXT_MD),
            text(extensions::access_notice(&meta.id)).size(TEXT_MD)
        ]
        .spacing(SPACE_SM);
        if let Some(local) = registry.packages.get(id) {
            let key = id.to_owned();
            detail = detail.push(
                row![
                    text(t!("ext.active")),
                    checkbox(local.enabled)
                        .on_toggle(move |on| market(Action::Toggle(key.clone(), on)))
                ]
                .spacing(SPACE_XS),
            );
            if local.enabled {
                detail = detail.push(action(t!("ext.open"), Action::Launch(id.into())));
            }
            detail = detail.push(action(t!("ext.remove"), Action::Remove(id.into())));
        } else {
            detail = detail.push(action(t!("ext.add"), Action::Install(id.into())));
        }
        if let Some(note) = &market_state.note {
            detail = detail.push(text(note).size(TEXT_MD));
        }
        detail = detail.push(
            button(small_label(t!("azur.all")))
                .on_press(browse(Event::Select(Filter::All)))
                .style(ButtonClass::Action.style()),
        );
        body = body.push(
            container(detail)
                .width(Length::Fill)
                .padding(SPACE_LG)
                .style(azur::tile),
        );
    } else if state.details.as_deref() == Some(TEMPLATES) {
        body = body.push(
            container(studio_preview())
                .padding(SPACE_XS)
                .width(Length::Fill)
                .style(azur::tile),
        );
        body = body.push(
            container(
                extensions::catalog_content(settings, extensions::Surface::TemplateDetails)
                    .map(Message::Settings),
            )
            .padding(SPACE_LG)
            .width(Length::Fill)
            .style(azur::tile),
        );
    } else if state.filter == Filter::Updates {
        body = body.push(
            text(t!("azur.updates"))
                .size(TEXT_HEADING)
                .font(crate::font::text_semibold()),
        );
        if let Some(note) = &market_state.note {
            body = body.push(text(note).size(TEXT_MD));
        }
        if let Some(catalog) = &market_state.catalog {
            let mut shown = false;
            for entry in &catalog.entries {
                let meta = &entry.manifest;
                let Some(local) = registry
                    .packages
                    .get(&meta.id)
                    .filter(|installed| installed.enabled && installed.accepts(entry))
                else {
                    continue;
                };
                let name = if meta.id == TEMPLATES {
                    t!("ext.name").into_owned()
                } else {
                    meta.name.clone()
                };
                if ![
                    name.as_str(),
                    &meta.name,
                    &meta.publisher,
                    description(meta),
                ]
                .iter()
                .any(|field| field.to_lowercase().contains(&query))
                {
                    continue;
                }
                shown = true;
                let info = column![
                    small_label(name),
                    text(format!(
                        "v{} → v{}",
                        local.current.manifest.version, meta.version
                    ))
                    .size(TEXT_MD)
                ]
                .spacing(SPACE_XS);
                body = body.push(
                    container(info)
                        .padding(SPACE_MD)
                        .width(Length::Fill)
                        .style(azur::tile),
                );
            }
            if !shown && !market_state.busy {
                body = body.push(
                    text(if query.is_empty() {
                        t!("azur.up_to_date")
                    } else {
                        t!("azur.no_match")
                    })
                    .size(TEXT_LG),
                );
            }
        }
        body = body.push(
            button(small_label(if market_state.busy {
                t!("ext.checking")
            } else {
                t!("ext.check")
            }))
            .padding(PAD_BUTTON)
            .style(ButtonClass::Primary.style())
            .on_press_maybe((!market_state.busy).then(|| market(Action::Check))),
        );
    } else {
        let mut title = row![
            text(if state.filter == Filter::Installed {
                t!("azur.installed")
            } else {
                t!("azur.browse")
            })
            .font(crate::font::text_semibold())
            .size(TEXT_HEADING),
            Space::new().width(Length::Fill)
        ]
        .align_y(Alignment::Center);
        if market_state.catalog.is_some() {
            title = title
                .push(
                    icon::check()
                        .size(ICON_XL)
                        .style(theme::TextClass::Accent.style()),
                )
                .push(
                    text(t!("azur.verified"))
                        .size(TEXT_MD)
                        .style(text::secondary),
                );
        }
        body = body.push(title.spacing(SPACE_XS));
        // The title already reports a successful catalog check.
        if let Some(note) = &market_state.note
            && (market_state.catalog.is_none() || note != t!("ext.checked").as_ref())
        {
            body = body.push(text(note).size(TEXT_MD));
        }
        if settings.extension_save_failed {
            body = body.push(text(t!("ext.save_failed")).size(TEXT_LG));
        }
        let matching = entries
            .into_values()
            .filter(|meta| {
                (if meta.id == crate::extension_store::SIGNATURES {
                    state.filter != Filter::Other
                } else {
                    state.filter != Filter::Writing
                }) && (state.filter != Filter::Installed
                    || registry.packages.contains_key(&meta.id))
                    && [&meta.name, &meta.publisher, description(meta)]
                        .iter()
                        .any(|value| value.to_lowercase().contains(&query))
            })
            .map(Some);
        let visible: Vec<_> = show_template
            .then_some(template)
            .into_iter()
            .chain(matching)
            .collect();
        if visible.is_empty() {
            body = body.push(
                text(t!("azur.no_match"))
                    .size(TEXT_LG)
                    .style(text::secondary),
            );
        }
        let columns = if state.list {
            1
        } else {
            grid_columns(available)
        };
        for group in visible.chunks(columns) {
            let mut line = row![].spacing(SPACE_XL);
            for meta in group {
                line = line.push(entry(settings, *meta, state.list));
            }
            for _ in group.len()..columns {
                line = line.push(Space::new().width(Length::Fill));
            }
            body = body.push(line);
        }
    }
    let page = scrollable(
        container(body)
            .width(Length::Fill)
            .padding([SPACE_XL, AZUR_GUTTER]),
    )
    .height(Length::Fill);
    row![
        sidebar,
        container(Space::new())
            .width(1)
            .height(Length::Fill)
            .style(azur::line),
        container(page)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(azur::rail)
    ]
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog_artwork_never_promotes_a_specific_extension() {
        let mut browser = Browser::default();
        for list in [true, false] {
            browser.update(Event::List(list));
            assert_eq!(browser.banner(), Some(Banner::Artwork));
        }
        browser.update(Event::Search("temp".into()));
        assert_eq!(browser.banner(), None);
        browser.update(Event::Details(TEMPLATES.into()));
        assert_eq!(browser.banner(), Some(Banner::TemplateDetails));
        browser.update(Event::Details(TEMPLATES.into()));
        assert_eq!(browser.banner(), None);
        for filter in [
            Filter::Installed,
            Filter::Updates,
            Filter::Writing,
            Filter::Other,
        ] {
            browser.update(Event::Select(filter));
            assert_eq!(browser.banner(), None);
        }
        browser.update(Event::Select(Filter::All));
        browser.update(Event::Details(crate::extension_store::SIGNATURES.into()));
        assert_eq!(browser.banner(), None);
        browser.update(Event::Details(crate::extension_store::SIGNATURES.into()));
        assert_eq!(browser.banner(), Some(Banner::Artwork));
    }

    #[test]
    fn changing_library_views_never_keeps_stale_details() {
        let mut browser = Browser::default();
        browser.update(Event::List(true));
        browser.update(Event::Details(TEMPLATES.into()));
        assert_eq!(browser.details.as_deref(), Some(TEMPLATES));
        browser.update(Event::Search("demo".into()));
        assert!(browser.details.is_none());
        browser.update(Event::Details("demo".into()));
        browser.update(Event::Select(Filter::Installed));
        assert_eq!(browser.filter, Filter::Installed);
        assert!(browser.query.is_empty() && browser.details.is_none() && browser.list);
    }
    #[test]
    fn grid_tracks_available_width_and_caps_at_three_columns() {
        let unit = f32::from(AZUR_TILE);
        assert_eq!(grid_columns(unit * 2. - 1.), 1);
        assert_eq!(grid_columns(2. * unit), 2);
        assert_eq!(grid_columns(3. * unit), 3);
        assert_eq!(grid_columns(5. * unit), 3);
    }
    #[test]
    fn closing_details_returns_to_the_same_search() {
        let mut browser = Browser::default();
        browser.update(Event::Search("temp".into()));
        for _ in 0..2 {
            browser.update(Event::Details(TEMPLATES.into()));
        }
        assert!(browser.details.is_none());
        assert_eq!(browser.query, "temp");
    }
}
