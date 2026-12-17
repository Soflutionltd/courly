//! Use Iced for text input, but paint only the caret and selection over the
//! original signature. Both hit testing and highlighting use its shaped glyphs.
use super::{Action, Editor, Message, Task, document, invalid, text_editor};
use iced::{
    Border, Color, Point, Rectangle,
    advanced::{mouse::click::Kind, text::Position},
    widget::text_editor::{Action as Input, Cursor, Edit},
};
use std::sync::Arc;

struct Glyph {
    start: usize,
    end: usize,
    rect: Rectangle,
}

impl Editor {
    pub(super) fn label(&self, key: &str) -> &str {
        let value = self.draft.design.get(key);
        if matches!(key, "phone" | "email" | "site") {
            value.trim_start_matches("https://")
        } else {
            value
        }
    }

    pub(super) fn inline_input(
        &self,
        key: &'static str,
        rect: Rectangle,
    ) -> iced::Element<'_, Action> {
        let active = self.editing == Some(key);
        let mut input = iced::widget::text_editor(if active { &self.inline } else { &self.idle })
            .width(rect.width)
            .height(rect.height)
            .padding(0)
            .wrapping(iced::widget::text::Wrapping::None)
            .on_action(move |event| Action::Inline(key, event))
            .style(|_, _| text_editor::Style {
                background: Color::TRANSPARENT.into(),
                border: Border::default(),
                value: Color::TRANSPARENT,
                selection: Color::TRANSPARENT,
                placeholder: Color::TRANSPARENT,
            });
        if active {
            input = input.id("signature-field");
        }
        input.into()
    }

    fn glyphs(&self, key: &str) -> Vec<Glyph> {
        let Some(page) = &self.preview else {
            return Vec::new();
        };
        let Some((_, area)) = page
            .areas
            .iter()
            .find(|(id, _)| document::TARGETS.get(*id) == Some(&key))
        else {
            return Vec::new();
        };
        let label = self.label(key);
        let mut glyphs = Vec::new();
        let mut offset = 0;
        for line in &page.text {
            let middle = line.y + line.height * 0.5;
            if middle < area.y || middle >= area.y + area.height {
                continue;
            }
            for cell in &line.cells {
                if !area.contains(Point::new(cell.x + cell.width * 0.5, middle)) {
                    continue;
                }
                let cluster = &line.text[cell.start..cell.end];
                // Wrapped and collapsed whitespace need not appear in the painted text.
                let Some(skip) = label[offset..].find(cluster) else {
                    continue;
                };
                let start = offset + skip;
                offset = start + cluster.len();
                glyphs.push(Glyph {
                    start,
                    end: offset,
                    rect: Rectangle {
                        x: cell.x,
                        y: line.y,
                        width: cell.width,
                        height: line.height,
                    },
                });
            }
        }
        if glyphs.is_empty() {
            glyphs.push(Glyph {
                start: 0,
                end: 0,
                rect: Rectangle { width: 0., ..*area },
            });
        }
        for glyph in &mut glyphs {
            glyph.rect.x -= area.x;
            glyph.rect.y -= area.y;
        }
        glyphs
    }

    fn hit(&self, key: &str, point: Point) -> usize {
        let glyphs = self.glyphs(key);
        for glyph in &glyphs {
            let rect = glyph.rect;
            if point.y < rect.y || (point.y < rect.y + rect.height && point.x < rect.center_x()) {
                return glyph.start;
            }
        }
        self.label(key).len()
    }

    pub(super) fn inline_marks(&self, key: &str) -> Vec<(Rectangle, bool)> {
        let Some((_, area)) = self.preview.as_ref().and_then(|page| {
            page.areas
                .iter()
                .find(|(id, _)| document::TARGETS.get(*id) == Some(&key))
        }) else {
            return Vec::new();
        };
        let cursor = self.inline.cursor();
        let index = cursor.position.index;
        let anchor = cursor.selection.unwrap_or(cursor.position).index;
        let glyphs = self.glyphs(key);
        let mut marks: Vec<(Rectangle, bool)> = Vec::new();
        if index != anchor {
            for glyph in glyphs
                .iter()
                .filter(|g| g.start < index.max(anchor) && g.end > index.min(anchor))
            {
                let rect = glyph.rect;
                if let Some((last, _)) = marks.last_mut()
                    && (last.y - rect.y).abs() < 0.5
                    && (last.x + last.width - rect.x).abs() < 0.5
                {
                    last.width = rect.x + rect.width - last.x;
                } else {
                    marks.push((rect, true));
                }
            }
        } else if let Some(glyph) = glyphs
            .iter()
            .find(|g| g.end > index)
            .or_else(|| glyphs.last())
        {
            let mut rect = glyph.rect;
            if index >= glyph.end {
                rect.x += rect.width;
            }
            rect.x = rect.x.min((area.width - 1.5).max(0.));
            rect.width = 1.5;
            marks.push((rect, false));
        }
        for (rect, _) in &mut marks {
            rect.x += area.x;
            rect.y += area.y;
        }
        marks
    }

    pub(super) fn inline_action(&mut self, key: &'static str, action: Input) -> Task<Message> {
        let mut task = Task::none();
        if self.editing != Some(key) {
            if !matches!(
                action,
                Input::Click(..) | Input::MiddleClick(_) | Input::Drag(_)
            ) {
                return task;
            }
            let cleared = self
                .editing
                .is_some_and(|field| self.label(field).is_empty());
            task = self.change(Action::Edit(Some(key)));
            if cleared {
                task = Task::batch([task, self.paint()]);
            }
        }
        match action {
            Input::Click(point, _) | Input::MiddleClick(point) | Input::Drag(point) => {
                let cursor = self.inline.cursor();
                self.inline.move_to(Cursor {
                    position: Position {
                        line: 0,
                        index: self.hit(key, point),
                    },
                    selection: matches!(action, Input::Drag(_))
                        .then_some(cursor.selection.unwrap_or(cursor.position)),
                });
                match action {
                    Input::Click(_, Kind::Double) => {
                        // Iced's word selection reports both endpoints at the click.
                        // Convert the selected word to an explicit byte range.
                        self.inline.perform(Input::SelectWord);
                        let index = self.inline.cursor().position.index;
                        if let Some(word) = self.inline.selection()
                            && let Some((start, _)) = self
                                .label(key)
                                .match_indices(&word)
                                .find(|(start, _)| *start <= index && index <= *start + word.len())
                        {
                            self.inline.move_to(Cursor {
                                position: Position {
                                    line: 0,
                                    index: start + word.len(),
                                },
                                selection: Some(Position {
                                    line: 0,
                                    index: start,
                                }),
                            });
                        }
                    }
                    Input::Click(_, Kind::Triple) => self.inline.perform(Input::SelectAll),
                    _ => {}
                }
                return task;
            }
            Input::Edit(Edit::Enter) => return self.change(Action::Edit(None)),
            Input::Edit(Edit::Paste(value)) => {
                if value.len() > document::FIELD_LIMIT {
                    self.notice = invalid();
                    return task;
                }
                let text = value.lines().collect::<Vec<_>>().join(" ");
                self.inline
                    .perform(Input::Edit(Edit::Paste(Arc::new(text))));
            }
            other if other.is_edit() => self.inline.perform(other),
            other => {
                self.inline.perform(other);
                return task;
            }
        }
        let mut value = self.inline.text();
        if key == "site" {
            const PREFIX: &str = "https://";
            if value.starts_with(PREFIX) {
                value.drain(..PREFIX.len());
                let index = self
                    .inline
                    .cursor()
                    .position
                    .index
                    .saturating_sub(PREFIX.len());
                self.inline = text_editor::Content::with_text(&value);
                self.inline.move_to(Cursor {
                    position: Position { line: 0, index },
                    selection: None,
                });
            }
            if value
                .split_once("://")
                .is_some_and(|(scheme, _)| !scheme.contains(['/', '?', '#']))
            {
                self.inline = text_editor::Content::with_text(self.label(key));
                self.notice = invalid();
                return task;
            }
            if !value.is_empty() {
                value.insert_str(0, PREFIX);
            }
        }
        if value.len() > document::FIELD_LIMIT {
            self.inline = text_editor::Content::with_text(self.label(key));
            self.notice = invalid();
            return task;
        }
        if value == self.draft.design.get(key) {
            return task;
        }
        self.remember();
        self.draft.design.put(key, value);
        self.render = super::surface::generation();
        // Coalesce bursts: one rasterization in flight, then the latest draft.
        if self.inline_frame.is_some() {
            return Task::none();
        }
        self.inline_frame = Some(self.render);
        self.render_now(self.render)
    }
}
