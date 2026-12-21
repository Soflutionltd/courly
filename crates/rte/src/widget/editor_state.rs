//! Editor state: the application-owned mutable state for the rich text editor.
//!
//! Contains the document, selection, undo/redo history, and performs all
//! editing actions (insert, delete, paste, format toggle, movement, clipboard).
//! This module is renderer-agnostic - it has no dependency on iced's widget or
//! paragraph types.

use crate::autolink;
use crate::document::{
    Block, CellStep, DocPosition, DocSelection, DocSlice, Document, InlineStyle, RunFormat,
    StyledRun, Table, TableChange, text_len,
};
use crate::html_parse::from_html;
use crate::html_serialize::to_html;
use crate::normalize::{normalize, normalize_blocks};
use crate::operations::EditOp;
use crate::rules::{self, EditAction, PendingFormat};
use crate::undo::UndoStack;

use super::cursor::{CursorState, DragState};
use super::input::{self, MoveAction};

// ── Action (events emitted by the widget) ───────────────

/// An action emitted by the rich text editor widget to the application.
///
/// The application should call [`EditorState::perform`] in its `update` method
/// for each action received.
#[derive(Debug, Clone)]
pub enum Action {
    /// An editing action (text input, delete, format toggle, etc.).
    Edit(EditAction),
    /// A cursor movement (the selection should be collapsed to the new position).
    Move(MoveAction),
    /// A selection extension (move focus, keep anchor).
    Select(MoveAction),
    /// The caret goes to the line above or below, at a position the widget
    /// resolved from the laid out text; `extend` keeps the anchor.
    MoveToLine { position: DocPosition, extend: bool },
    /// A blank writing line below the document. Zero returns to its end.
    TrailingLine(u8),
    /// Select all text in the document.
    SelectAll,
    /// Undo the last action.
    Undo,
    /// Redo the last undone action.
    Redo,
    /// Copy the current selection to the clipboard.
    Copy,
    /// Cut the current selection to the clipboard.
    Cut,
    /// Paste text from the clipboard.
    Paste(String),
    /// A click at a document position (resolved by the widget via hit testing).
    Click(DocPosition),
    /// A double-click at a document position (select word).
    DoubleClick(DocPosition),
    /// A triple-click at a document position (select block/line).
    TripleClick(DocPosition),
    /// A drag to a document position (extends selection).
    Drag(DocPosition),
    /// A click on the image block at this index (selects it as a whole).
    SelectImage(usize),
    /// Start editing the table cell these steps lead to; no step goes back
    /// to the document. The click that follows places the caret in it.
    EnterCell(Vec<CellStep>),
    /// Move to the next (`forward`) or previous cell of the table.
    MoveCell { forward: bool },
    /// Stop editing the table cell: the table is selected as a whole.
    LeaveCell,
    /// A link was clicked.
    LinkClicked(String),
    /// The editor gained focus.
    Focus,
    /// The editor lost focus.
    Blur,
}

// ── Internal clipboard ───────────────────────────────────

/// A structured clipboard entry captured from an internal copy/cut operation.
///
/// Stores the `DocSlice` alongside the plain-text representation that was
/// written to the system clipboard. On paste, if the system clipboard text
/// still matches `plain_text`, the structured `slice` is used instead of
/// plain-text insertion -- preserving block structure and inline formatting.
#[derive(Debug, Clone)]
struct InternalClipboard {
    /// The structured document slice that was copied.
    slice: DocSlice,
    /// The plain-text that was written to the system clipboard at copy time.
    plain_text: String,
}

// ── EditorState (application-owned mutable state) ───────

/// The mutable state of a rich text editor, owned by the application.
///
/// The widget renders this state immutably; mutations happen in the app's
/// `update()` via [`EditorState::perform`].
#[derive(Debug, Clone)]
pub struct EditorState {
    source: Option<preserve::Source>,
    /// Visual only. Never serialize a blank line just because the user clicked.
    pub(super) trailing: u8,
    /// The document being edited.
    pub document: Document,
    /// Current cursor / selection.
    pub selection: DocSelection,
    /// Undo/redo history.
    pub undo_stack: UndoStack,
    /// Inline styles toggled at a collapsed caret before typing. Each one
    /// flips the style the typed text would take from the caret: bold
    /// toggled inside bold text types plain.
    pub pending_style: InlineStyle,
    /// Pending color, font and size, chosen at a collapsed caret for the
    /// text typed next.
    pub pending_format: PendingFormat,
    /// Visual cursor state (blink, focus).
    pub(super) cursor: CursorState,
    /// Active mouse drag state.
    pub(super) drag: Option<DragState>,
    /// Internal clipboard: stores a structured slice from the last copy/cut
    /// within this editor, enabling formatted paste.
    internal_clipboard: Option<InternalClipboard>,
    /// The table cell being edited: the steps leading to it from the
    /// document, none when the caret is in the document itself. The
    /// selection is relative to the blocks of that cell.
    scope: Vec<CellStep>,
    /// Whether this editor capitalizes the start of sentences, overriding
    /// the app-wide switch in [`crate::capitalize`].
    sentence_capitals: Option<bool>,
}

#[path = "preserve.rs"]
mod preserve;
impl EditorState {
    /// Create a new editor state with an empty document.
    pub fn new() -> Self {
        Self::from_document(Document::new())
    }

    /// Create an editor state from an existing document.
    pub fn from_document(doc: Document) -> Self {
        Self {
            source: None,
            trailing: 0,
            document: doc,
            selection: DocSelection::caret(DocPosition::zero()),
            undo_stack: UndoStack::default(),
            pending_style: InlineStyle::empty(),
            pending_format: PendingFormat::default(),
            cursor: CursorState::new(),
            drag: None,
            internal_clipboard: None,
            scope: Vec::new(),
            sentence_capitals: None,
        }
    }

    /// The table cell being edited: the steps leading to it from the
    /// document, none when the caret is in the document itself.
    pub fn scope(&self) -> &[CellStep] {
        &self.scope
    }

    /// The blocks the selection is relative to, as a document: those of the
    /// cell being edited, or the document itself.
    pub fn active_document(&self) -> std::borrow::Cow<'_, Document> {
        if self.scope.is_empty() {
            return std::borrow::Cow::Borrowed(&self.document);
        }
        match self.document.cell_document(&self.scope) {
            Some(cell) => std::borrow::Cow::Owned(cell),
            None => std::borrow::Cow::Borrowed(&self.document),
        }
    }

    fn set_scope(&mut self, scope: Vec<CellStep>) {
        self.undo_stack.set_scope(scope.clone());
        self.scope = scope;
    }

    /// Run `edit` with the blocks of the cell being edited standing in for
    /// the document, then put them back in their cell. With no cell being
    /// edited, `edit` runs on the document itself.
    ///
    /// This is what lets every rule written for a document work unchanged
    /// inside a table cell. While `edit` runs the scope is empty, so that
    /// the cell is, to everything it calls, the whole document.
    fn in_scope<R>(&mut self, edit: impl FnOnce(&mut Self) -> R) -> R {
        if self.scope.is_empty() {
            return edit(self);
        }
        let scope = std::mem::take(&mut self.scope);
        let Some(cell) = self.document.cell_document(&scope) else {
            // The cell is gone: the caret falls back on the document.
            self.undo_stack.set_scope(Vec::new());
            self.selection =
                DocSelection::caret(self.document.clamp_position(self.selection.focus));
            return edit(self);
        };
        let before = cell.clone();
        let root = std::mem::replace(&mut self.document, cell);
        let result = edit(self);
        let cell = std::mem::replace(&mut self.document, root);
        self.scope = scope;
        // Blocks left untouched keep the table as it is, and with it the
        // layout the widget holds for it.
        let untouched = cell.blocks.len() == before.blocks.len()
            && cell
                .blocks
                .iter()
                .zip(&before.blocks)
                .all(|(now, then)| std::sync::Arc::ptr_eq(now, then));
        if !untouched {
            self.document.set_cell_document(&self.scope, cell);
        }
        result
    }

    /// Start editing the cell `path` leads to, the caret at its start. An
    /// empty path goes back to the document. A path that leads nowhere is
    /// ignored.
    fn enter_cell(&mut self, path: Vec<CellStep>) {
        if self.document.cell_document(&path).is_none() {
            return;
        }
        self.set_scope(path);
        self.selection = DocSelection::caret(DocPosition::zero());
        self.drag = None;
        self.pending_style = InlineStyle::empty();
        self.pending_format = PendingFormat::default();
        self.cursor.focus();
        self.cursor.reset_blink();
        self.cursor.clear_target_x();
        self.cursor.clear_target_column();
    }

    /// Stop editing the cell: the table holding it is selected, among the
    /// blocks around it.
    fn leave_cell(&mut self) {
        let mut scope = self.scope.clone();
        let Some(step) = scope.pop() else {
            return;
        };
        self.enter_cell(scope);
        self.selection = DocSelection::range(
            DocPosition::new(step.block_index, 0),
            DocPosition::new(step.block_index, 1),
        );
    }

    /// The table holding the cell being edited, with the step leading to
    /// that cell and the steps leading to the blocks around the table.
    fn scoped_table(&self) -> Option<(std::sync::Arc<Table>, CellStep, Vec<CellStep>)> {
        let (step, parent) = self.scope.split_last()?;
        let around = self.document.cell_document(parent)?;
        match around.block(step.block_index)? {
            Block::Table(table) => Some((std::sync::Arc::clone(table), *step, parent.to_vec())),
            _ => None,
        }
    }

    /// Move to the next or previous cell of the table, its content selected.
    /// Past the last cell, a row is added.
    fn move_cell(&mut self, forward: bool) {
        let Some((table, step, mut scope)) = self.scoped_table() else {
            return;
        };
        let Some((row, column)) = table.neighbour(step.row, step.column, forward) else {
            if forward {
                self.change_table(TableChange::InsertRowBelow);
                if let Some(last) = self.scope.last().copied() {
                    let mut scope = self.scope.clone();
                    scope.pop();
                    scope.push(CellStep { column: 0, ..last });
                    self.enter_cell(scope);
                }
            }
            return;
        };
        scope.push(CellStep {
            block_index: step.block_index,
            row,
            column,
        });
        self.enter_cell(scope);
        let end = self.active_document().end_position();
        self.selection = DocSelection::range(DocPosition::zero(), end);
    }

    /// Add or remove a row or a column of the table whose cell is being
    /// edited, or remove that table, as one undo step made on the blocks
    /// around the table.
    fn change_table(&mut self, change: TableChange) {
        let Some((table, step, parent)) = self.scoped_table() else {
            return;
        };
        let index = step.block_index;
        let table_selected =
            DocSelection::range(DocPosition::new(index, 0), DocPosition::new(index, 1));
        let old = Block::Table(std::sync::Arc::clone(&table));
        let changed = change.apply(&table, step.row, step.column);

        // From here on the edit is made on the blocks around the table.
        self.enter_cell(parent.clone());
        let (op, cursor_after, target) = match changed {
            Some((new_table, target)) => (
                EditOp::ReplaceBlock {
                    index,
                    old,
                    new: Block::Table(std::sync::Arc::new(new_table)),
                },
                table_selected,
                Some(target),
            ),
            None => {
                let around = self.active_document();
                let op = if around.block_count() > 1 {
                    EditOp::RemoveBlock { index, saved: old }
                } else {
                    // A run of blocks is never empty: a line takes the
                    // place of its only block.
                    EditOp::ReplaceBlock {
                        index,
                        old,
                        new: Block::empty_paragraph(),
                    }
                };
                let caret = DocPosition::new(index.min(around.block_count().saturating_sub(2)), 0);
                (op, DocSelection::caret(caret), None)
            }
        };
        self.in_scope(|state| {
            op.apply(&mut state.document);
            state.undo_stack.break_group();
            state
                .undo_stack
                .push(vec![op], table_selected, cursor_after);
            state.undo_stack.break_group();
        });
        self.selection = cursor_after;
        if let Some((row, column)) = target {
            let mut scope = parent;
            scope.push(CellStep {
                block_index: index,
                row,
                column,
            });
            self.enter_cell(scope);
        } else {
            self.selection.anchor = self.active_document().clamp_position(self.selection.anchor);
            self.selection.focus = self.active_document().clamp_position(self.selection.focus);
        }
    }

    /// Create an editor state by parsing HTML.
    pub fn from_html(html: &str) -> Self {
        Self::from_document(from_html(html))
    }

    /// Serialize the document to HTML.
    pub fn to_html(&self) -> String {
        let projected = to_html(&self.document);
        self.restore_source(&projected).unwrap_or(projected)
    }

    /// The text a translation takes, as HTML: the selection when there is
    /// one, the whole text otherwise. The flag says which.
    pub fn translation_source(&self) -> (String, bool) {
        if self.selection.is_collapsed() {
            return (to_html(&self.active_document()), false);
        }
        let slice = self
            .active_document()
            .slice(self.selection.start(), self.selection.end());
        match slice {
            Some(slice) => (to_html(&Document::from_blocks(slice.blocks)), true),
            None => (to_html(&self.active_document()), false),
        }
    }

    /// Put `html`, the translation of what [`Self::translation_source`]
    /// gave, in its place, as one undo step: the selection when
    /// `selection_only`, the whole text otherwise.
    pub fn replace_with_translation(&mut self, html: &str, selection_only: bool) {
        if !selection_only {
            self.perform(Action::SelectAll);
        }
        self.insert_html(html);
        self.cursor.focus();
    }

    /// Insert parsed HTML at the caret, replacing any selection, as one
    /// undo step. A single paragraph goes inline; anything longer starts and
    /// ends on its own lines when text sits before or after the caret.
    pub fn insert_html(&mut self, html: &str) {
        self.in_scope(|state| state.insert_html_here(html));
    }

    fn insert_html_here(&mut self, html: &str) {
        let mut blocks: Vec<Block> = from_html(html)
            .blocks
            .iter()
            .map(|block| Block::clone(block))
            .collect();
        let single_paragraph = matches!(blocks.as_slice(), [Block::Paragraph { .. }]);
        if !single_paragraph {
            let start = self.selection.start();
            let end = self.selection.end();
            let end_len = self
                .document
                .block(end.block_index)
                .map_or(0, Block::char_len);
            let is_paragraph =
                |block: Option<&Block>| matches!(block, Some(Block::Paragraph { .. }));
            if (self.trailing == 0 && start.offset > 0) || !is_paragraph(blocks.first()) {
                blocks.insert(0, Block::paragraph(""));
            }
            if end.offset < end_len || !is_paragraph(blocks.last()) {
                blocks.push(Block::paragraph(""));
            }
        }
        self.paste_slice(&DocSlice {
            blocks,
            open_start: true,
            open_end: true,
        });
    }

    /// Put `text` in place of the characters `range` of the block at
    /// `block_index` in the document, as one undo step, as a spelling fix
    /// does. A caret or selection after the range keeps its place in the
    /// text; one inside it ends up after `text`. Returns false, changing
    /// nothing, while a table cell is edited or when the block does not
    /// hold `range`.
    pub fn replace_range(
        &mut self,
        block_index: usize,
        range: std::ops::Range<usize>,
        text: &str,
    ) -> bool {
        let holds_range = self
            .document
            .block(block_index)
            .is_some_and(|block| block.is_inline_block() && range.end <= block.char_len());
        if !self.scope.is_empty() || !holds_range || range.start > range.end {
            return false;
        }
        let before = self.selection;
        self.selection = DocSelection::range(
            DocPosition::new(block_index, range.start),
            DocPosition::new(block_index, range.end),
        );
        self.apply_action(EditAction::InsertText(text.to_owned()));
        let replaced_end = self.selection.focus;
        let shift = |position: DocPosition| {
            if position.block_index != block_index || position.offset < range.end {
                return if position.block_index == block_index && position.offset > range.start {
                    replaced_end
                } else {
                    position
                };
            }
            DocPosition::new(
                block_index,
                position.offset - range.end + replaced_end.offset,
            )
        };
        self.selection = DocSelection::range(shift(before.anchor), shift(before.focus));
        self.cursor.reset_blink();
        true
    }

    /// Get the plain text of the current selection, or an empty string
    /// if the selection is collapsed.
    pub fn selection_text(&self) -> String {
        if self.selection.is_collapsed() {
            return String::new();
        }
        let start = self.selection.start();
        let end = self.selection.end();
        self.active_document()
            .slice(start, end)
            .map_or_else(String::new, |slice| {
                let mut buf = String::new();
                for (i, block) in slice.blocks.iter().enumerate() {
                    if i > 0 {
                        buf.push('\n');
                    }
                    buf.push_str(&block.flattened_text());
                }
                buf
            })
    }

    /// The index of the image block the selection covers exactly, if any.
    pub fn selected_image(&self) -> Option<usize> {
        rules::selected_image(&self.active_document(), self.selection)
    }

    /// Select the image block at `block_index` as a whole.
    fn select_image(&mut self, block_index: usize) {
        self.cursor.focus();
        self.cursor.reset_blink();
        if matches!(self.document.block(block_index), Some(Block::Image { .. })) {
            self.selection = DocSelection::range(
                DocPosition::new(block_index, 0),
                DocPosition::new(block_index, 1),
            );
        }
        self.drag = None;
        self.pending_style = InlineStyle::empty();
        self.pending_format = PendingFormat::default();
    }

    /// The kind of the block holding the caret, for a toolbar to show.
    pub fn current_block_kind(&self) -> Option<crate::document::BlockKind> {
        self.active_document()
            .block(self.selection.focus.block_index)
            .map(Block::kind)
    }

    /// The alignment, indent and line height of the block holding the
    /// caret, for a toolbar to show.
    pub fn current_block_attrs(&self) -> crate::document::BlockAttrs {
        self.active_document()
            .block(self.selection.focus.block_index)
            .map(Block::attrs)
            .unwrap_or_default()
    }

    /// The bold, italic, underline and strikethrough a toolbar should show as
    /// on: those the next typed character takes at a caret, toggles chosen
    /// beforehand included, or those of the first selected character.
    pub fn current_style(&self) -> InlineStyle {
        let document = self.active_document();
        if self.selection.is_collapsed() {
            rules::resolve_style_at(&document, self.selection.focus)
                .symmetric_difference(self.pending_style)
        } else {
            rules::style_at_position(&document, self.selection.start())
        }
    }

    /// The color, font and size a toolbar should show as current: those of
    /// the character before the caret, with any pending choice over them,
    /// or those of the first selected character.
    pub fn current_format(&self) -> RunFormat {
        let collapsed = self.selection.is_collapsed();
        let position = self.selection.start();
        let document = self.active_document();
        let runs = document
            .block(position.block_index)
            .and_then(Block::runs)
            .unwrap_or(&[]);
        let mut run_start = 0;
        let mut format = runs
            .first()
            .map_or_else(RunFormat::default, |run| run.format);
        for run in runs {
            let run_end = run_start + run.char_len();
            // A caret takes after the character on its left; a selection
            // starts with the character on its right.
            let holds_position = if collapsed {
                position.offset > run_start && position.offset <= run_end
            } else {
                position.offset >= run_start && position.offset < run_end
            };
            if holds_position {
                format = run.format;
                break;
            }
            run_start = run_end;
        }
        if collapsed {
            self.pending_format.over(format)
        } else {
            format
        }
    }

    /// Set the selection explicitly.
    pub fn set_selection(&mut self, sel: DocSelection) {
        self.trailing = 0;
        self.selection = sel;
        self.cursor.reset_blink();
        self.cursor.clear_target_x();
        self.cursor.clear_target_column();
    }

    /// Whether the editor currently has focus.
    pub fn is_focused(&self) -> bool {
        self.cursor.is_focused()
    }

    /// How many times the editor has been asked to take the keyboard, by an
    /// edit, a move or a focus action.
    pub fn focus_requests(&self) -> u64 {
        self.cursor.focus_requests()
    }

    /// Perform an action (called by the app in its `update` method).
    pub fn perform(&mut self, action: Action) {
        match &action {
            Action::TrailingLine(n) if self.scope.is_empty() => {
                self.set_selection(DocSelection::caret(self.document.end_position()));
                self.trailing = (*n).min(2);
                self.drag = None;
                return;
            }
            Action::Edit(_) | Action::Paste(_) | Action::Focus | Action::Blur => {}
            _ => self.trailing = 0,
        }
        match action {
            Action::Edit(edit_action) => {
                // A letter typed at the start of a sentence gets its capital
                // once it is in, as an undo step of its own.
                let capital = match &edit_action {
                    EditAction::InsertText(typed)
                        if self
                            .sentence_capitals
                            .unwrap_or_else(crate::capitalize::enabled)
                            && self.selection.is_collapsed() =>
                    {
                        crate::capitalize::capital_of(typed)
                    }
                    _ => None,
                };
                self.apply_action(edit_action);
                if let Some(capital) = capital {
                    self.in_scope(|state| state.capitalize_typed_letter(capital));
                }
                // An edit asked for from outside the text, a toolbar button
                // above all, hands the keyboard back to the text: typing
                // goes on at once, in the style just chosen, as in Word.
                self.cursor.focus();
            }
            Action::Undo => self.undo(),
            Action::Redo => self.redo(),
            Action::EnterCell(path) => self.enter_cell(path),
            Action::MoveCell { forward } => self.move_cell(forward),
            Action::LeaveCell => self.leave_cell(),
            action => self.in_scope(|state| state.perform_here(action)),
        }
    }

    /// Perform an action on the blocks the selection is relative to, which
    /// [`EditorState::in_scope`] has made the document.
    fn perform_here(&mut self, action: Action) {
        match action {
            // Carried out by `perform`, on the document as a whole.
            Action::Edit(_)
            | Action::Undo
            | Action::Redo
            | Action::EnterCell(_)
            | Action::MoveCell { .. }
            | Action::TrailingLine(_)
            | Action::LeaveCell => {}
            Action::Move(move_action) => self.apply_move(move_action, false),
            Action::Select(move_action) => self.apply_move(move_action, true),
            Action::MoveToLine { position, extend } => {
                let position = self.document.clamp_position(position);
                self.selection = if extend {
                    DocSelection::range(self.selection.anchor, position)
                } else {
                    DocSelection::caret(position)
                };
                self.cursor.reset_blink();
            }
            Action::SelectAll => {
                let end = self.document.end_position();
                self.selection = DocSelection::range(DocPosition::zero(), end);
                self.cursor.reset_blink();
            }
            Action::Copy | Action::Cut => {
                // Capture the structured slice into the internal clipboard.
                if !self.selection.is_collapsed() {
                    let plain_text = self.selection_text();
                    let start = self.selection.start();
                    let end = self.selection.end();
                    if let Some(slice) = self.document.slice(start, end) {
                        self.internal_clipboard = Some(InternalClipboard { slice, plain_text });
                    }
                }
                // The widget's update() method writes to the system clipboard.
                // For Cut, also delete the selection.
                if matches!(action, Action::Cut) && !self.selection.is_collapsed() {
                    self.apply_action(EditAction::DeleteSelection);
                }
            }
            Action::Paste(text) => {
                // Check if we have a structured internal clipboard whose
                // plain text matches what came from the system clipboard.
                // If so, paste with structure preservation; otherwise fall
                // back to plain-text insertion.
                let structured_slice = self.internal_clipboard.as_ref().and_then(|ic| {
                    if ic.plain_text == text {
                        Some(ic.slice.clone())
                    } else {
                        None
                    }
                });
                if let Some(slice) = structured_slice {
                    self.paste_slice(&slice);
                } else {
                    self.paste_plain_text(&text);
                }
            }
            Action::Click(doc_pos) => {
                self.handle_click(doc_pos);
            }
            Action::DoubleClick(doc_pos) => {
                self.handle_double_click(doc_pos);
            }
            Action::TripleClick(doc_pos) => {
                self.handle_triple_click(doc_pos);
            }
            Action::Drag(doc_pos) => {
                self.handle_drag(doc_pos);
            }
            Action::SelectImage(block_index) => {
                self.select_image(block_index);
            }
            Action::LinkClicked(_) => {
                // The app handles this in its update() method.
            }
            Action::Focus => {
                self.cursor.focus();
            }
            Action::Blur => {
                self.cursor.unfocus();
                self.drag = None;
            }
        }
    }

    fn commit_trailing_lines(&mut self, ops: &mut Vec<EditOp>) {
        let count = std::mem::take(&mut self.trailing);
        if count == 0
            || !self.scope.is_empty()
            || self.selection != DocSelection::caret(self.document.end_position())
        {
            return;
        }
        for _ in 0..count {
            let op = EditOp::InsertBlock {
                index: self.document.block_count(),
                block: Block::empty_paragraph(),
            };
            op.apply(&mut self.document);
            ops.push(op);
        }
        self.selection = DocSelection::caret(self.document.end_position());
    }

    /// Apply a high-level edit action through the rules engine, in the
    /// table cell being edited if there is one.
    pub fn apply_action(&mut self, action: EditAction) {
        if let EditAction::ToggleInlineStyle(style) = &action
            && self.selection.is_collapsed()
            && style.intersects(InlineStyle::SUPERSCRIPT | InlineStyle::SUBSCRIPT)
        {
            let opposite = (InlineStyle::SUPERSCRIPT | InlineStyle::SUBSCRIPT) - *style;
            if self.current_style().contains(opposite) {
                self.pending_style.toggle(opposite);
            }
        }
        if self.trailing > 0 {
            match &action {
                EditAction::DeleteBackward => {
                    self.trailing -= 1;
                    return;
                }
                EditAction::DeleteForward | EditAction::DeleteSelection => return,
                EditAction::ToggleInlineStyle(style) => {
                    self.pending_style.toggle(*style);
                    return;
                }
                EditAction::SetFormat(change) => {
                    self.pending_format.set(*change);
                    return;
                }
                EditAction::ClearFormatting => {
                    self.pending_style = InlineStyle::empty();
                    self.pending_format = PendingFormat::default();
                    return;
                }
                EditAction::ResizeImage { .. } | EditAction::Table(_) => self.trailing = 0,
                _ => {}
            }
        }
        if let EditAction::Table(change) = action {
            self.change_table(change);
            return;
        }
        // A new table is entered: the caret goes to its first cell.
        if let Some(step) = self.in_scope(|state| state.apply_action_here(action)) {
            let mut scope = self.scope.clone();
            scope.push(step);
            self.enter_cell(scope);
        }
    }

    /// Apply an edit action to the document. Returns the step into the
    /// table the action inserted, if it inserted one.
    fn apply_action_here(&mut self, action: EditAction) -> Option<CellStep> {
        let cursor_before = self.selection;
        let mut prefix = Vec::new();
        self.commit_trailing_lines(&mut prefix);
        let collapsed_toggle = match &action {
            EditAction::ToggleInlineStyle(style) if self.selection.is_collapsed() => Some(*style),
            _ => None,
        };
        let collapsed_format = match &action {
            EditAction::SetFormat(change) if self.selection.is_collapsed() => Some(*change),
            _ => None,
        };
        let clears_formatting = matches!(action, EditAction::ClearFormatting);
        let inserted_len = match &action {
            EditAction::InsertText(text) => Some(text_len(text)),
            _ => None,
        };
        // A replacement starts on the selected side of a run boundary.
        // Capture its format before deleting the selection.
        let replacement_format = if inserted_len.is_some() && !self.selection.is_collapsed() {
            let start = self.selection.start();
            self.document.block(start.block_index).and_then(|block| {
                let (index, offset) = block.resolve_offset(start.offset)?;
                let run = block.runs()?.get(index)?;
                (offset < run.char_len() && run.format.image.is_none()).then_some(run.format)
            })
        } else {
            None
        };
        // A space or a line break after an address ends it: it is then
        // turned into a link.
        let ends_word = matches!(
            &action,
            EditAction::InsertText(text) if text.ends_with(char::is_whitespace)
        );

        let mut ops = rules::resolve(&self.document, self.selection, action, self.pending_style);

        // Special case: ToggleInlineStyle at a collapsed non-link caret toggles
        // pending style. The rules engine still gets first refusal so collapsed
        // toggles inside links can format the whole link span.
        if ops.is_empty() {
            if !prefix.is_empty() {
                self.undo_stack.push(prefix, cursor_before, self.selection);
            }
            if let Some(style) = collapsed_toggle {
                self.pending_style.toggle(style);
                self.undo_stack.break_group();
            }
            if let Some(change) = collapsed_format {
                self.pending_format.set(change);
                self.undo_stack.break_group();
            }
            // Nothing selected to clear: drop what was chosen for the next
            // typing instead.
            if clears_formatting {
                self.pending_style = InlineStyle::empty();
                self.pending_format = PendingFormat::default();
            }
            return None;
        }

        // Apply all ops.
        let mut dirty_blocks: Vec<usize> = Vec::new();
        for op in &ops {
            let pos_map = op.apply(&mut self.document);
            // Track dirty blocks for normalization.
            dirty_blocks.push(pos_map.block_index);
            // Map the selection through the edit.
            self.selection.anchor = pos_map.map(self.selection.anchor);
            self.selection.focus = pos_map.map(self.selection.focus);
        }

        // Compute cursor_after based on the operation type.
        // For insert: cursor moves past inserted text.
        // For delete: cursor collapses to start.
        // For split: cursor at start of new block.
        // For merge: cursor at merge point.
        self.update_cursor_after_ops(&ops);

        // A new image leaves the caret on the line under it; a new table
        // takes it into its first cell.
        let mut entered = None;
        match ops.first() {
            Some(EditOp::InsertBlock {
                index,
                block: Block::Image { .. },
            }) => {
                self.selection = DocSelection::caret(DocPosition::new(index + 1, 0));
            }
            Some(EditOp::InsertBlock {
                index,
                block: Block::Table(_),
            }) => {
                self.selection =
                    DocSelection::range(DocPosition::new(*index, 0), DocPosition::new(*index, 1));
                entered = Some(CellStep {
                    block_index: *index,
                    row: 0,
                    column: 0,
                });
            }
            _ => {}
        }

        // Typed text takes the format of the run it lands in. A format
        // chosen at the caret beforehand is laid over it here, as part of
        // the same undo step.
        if let Some(len) = inserted_len
            && (replacement_format.is_some() || !self.pending_format.is_empty())
        {
            let end = self.selection.focus;
            let start = DocPosition::new(end.block_index, end.offset.saturating_sub(len));
            let pending = self.pending_format;
            let format_ops = rules::format_range_ops(&self.document, start, end, |format| {
                pending.over(replacement_format.unwrap_or(format))
            });
            for op in &format_ops {
                op.apply(&mut self.document);
            }
            ops.extend(format_ops);
        }

        // Normalize dirty blocks.
        dirty_blocks.sort_unstable();
        dirty_blocks.dedup();
        normalize_blocks(&mut self.document, &dirty_blocks);

        // Clamp selection to valid bounds after normalization.
        self.selection.anchor = self.document.clamp_position(self.selection.anchor);
        self.selection.focus = self.document.clamp_position(self.selection.focus);

        let cursor_after = self.selection;

        // Where an address may have just been ended: by the space typed, or
        // by Enter, at the end of the line it split.
        let word_end = match (ends_word, inserted_len) {
            (true, Some(len)) => Some((
                cursor_after.focus.block_index,
                cursor_after.focus.offset.saturating_sub(len),
                cursor_after.focus.offset,
            )),
            _ => ops.iter().find_map(|op| match op {
                EditOp::SplitBlock { position } => {
                    Some((position.block_index, position.offset, position.offset))
                }
                _ => None,
            }),
        };

        // The blank lines and the first input are a single undo step.
        if !prefix.is_empty() {
            prefix.append(&mut ops);
            ops = prefix;
        }
        self.undo_stack.push(ops, cursor_before, cursor_after);

        if let Some(range) = word_end {
            self.link_addresses(&[range]);
        } else if inserted_len.is_some() {
            self.grow_link(cursor_after.focus);
        }

        // Clear pending style after any edit (it's consumed by the insertion).
        self.pending_style = InlineStyle::empty();
        self.pending_format = PendingFormat::default();

        // Reset blink on edit.
        self.cursor.reset_blink();
        self.cursor.clear_target_x();
        self.cursor.clear_target_column();

        entered
    }

    /// Turn the web and email addresses written in each `(block, start,
    /// end)` range into links, as an undo step of its own: undoing right
    /// after keeps the text and drops only the links.
    fn link_addresses(&mut self, ranges: &[(usize, usize, usize)]) {
        let mut ops = Vec::new();
        for &(block_index, start, end) in ranges {
            let block_ops = autolink::link_ops(&self.document, block_index, start, end);
            for op in &block_ops {
                op.apply(&mut self.document);
            }
            if !block_ops.is_empty() {
                normalize_blocks(&mut self.document, &[block_index]);
            }
            ops.extend(block_ops);
        }
        if ops.is_empty() {
            return;
        }
        let selection = self.selection;
        self.undo_stack.break_group();
        self.undo_stack.push(ops, selection, selection);
        self.undo_stack.break_group();
    }

    /// Put `capital` in place of the letter just typed before the caret
    /// when it starts a sentence, as an undo step of its own: undoing right
    /// after keeps the lowercase letter, as on macOS.
    fn capitalize_typed_letter(&mut self, capital: char) {
        let caret = self.selection.focus;
        if !self.selection.is_collapsed() || caret.offset == 0 {
            return;
        }
        let Some(block) = self.document.block(caret.block_index) else {
            return;
        };
        if block.runs().is_none() {
            return;
        }
        let before: String = block
            .flattened_text()
            .chars()
            .take(caret.offset - 1)
            .collect();
        if !crate::capitalize::starts_sentence(&before) {
            return;
        }
        let letter =
            DocSelection::range(DocPosition::new(caret.block_index, caret.offset - 1), caret);
        let ops = rules::resolve(
            &self.document,
            letter,
            EditAction::InsertText(capital.to_string()),
            InlineStyle::empty(),
        );
        if ops.is_empty() {
            return;
        }
        for op in &ops {
            op.apply(&mut self.document);
        }
        normalize_blocks(&mut self.document, &[caret.block_index]);
        self.selection = DocSelection::caret(caret);
        self.undo_stack.break_group();
        self.undo_stack.push(ops, self.selection, self.selection);
        self.undo_stack.break_group();
    }

    /// Keep the address link the caret at `at` just typed against whole,
    /// in the same undo step as the typing: undo takes back both.
    fn grow_link(&mut self, at: DocPosition) {
        let ops = autolink::grow_ops(&self.document, at.block_index, at.offset);
        if ops.is_empty() {
            return;
        }
        for op in &ops {
            op.apply(&mut self.document);
        }
        normalize_blocks(&mut self.document, &[at.block_index]);
        self.undo_stack.extend_last(ops, self.selection);
    }

    /// Insert `text` at the caret, in place of the selection, as a link to
    /// `href`, in one undo step. An address given without a scheme gets
    /// one: `mailto:` for an email address, `https://` otherwise.
    pub fn insert_link(&mut self, text: &str, href: &str) {
        if text.is_empty() {
            return;
        }
        let href = autolink::normalize_href(href);
        self.undo_stack.break_group();
        self.apply_action(EditAction::InsertText(text.to_owned()));
        self.in_scope(|state| {
            let end = state.selection.focus;
            let start = end.offset.saturating_sub(text_len(text));
            let ops =
                autolink::set_link_ops(&state.document, end.block_index, start, end.offset, &href);
            for op in &ops {
                op.apply(&mut state.document);
            }
            normalize_blocks(&mut state.document, &[end.block_index]);
            state.undo_stack.extend_last(ops, state.selection);
        });
        self.undo_stack.break_group();
    }

    /// Paste a structured `DocSlice` into the document, preserving block
    /// structure and inline formatting.
    ///
    /// The algorithm:
    /// 1. Delete the current selection (if non-collapsed).
    /// 2. For a single-block slice with `open_start && open_end` (inline
    ///    fragment): insert each run's text individually, applying style
    ///    toggles where the run style differs from what would be inherited.
    /// 3. For multi-block slices: split the current block at the cursor,
    ///    merge the first slice block's runs into the left half, insert
    ///    middle blocks, and merge the last slice block's runs into the
    ///    right half.
    fn paste_slice(&mut self, slice: &DocSlice) {
        if slice.blocks.is_empty() {
            return;
        }

        let cursor_before = self.selection;

        // Step 1: delete selection if non-collapsed. The insert position is
        // computed up front (atom-trailing-edge aware) because the deletion
        // shifts the document under the selection.
        let mut all_ops: Vec<EditOp> = Vec::new();
        self.commit_trailing_lines(&mut all_ops);
        let insert_pos = if !self.selection.is_collapsed() {
            let pos = rules::post_delete_position(&self.document, self.selection);
            let delete_ops = rules::resolve(
                &self.document,
                self.selection,
                EditAction::DeleteSelection,
                InlineStyle::empty(),
            );
            for op in &delete_ops {
                op.apply(&mut self.document);
            }
            self.selection = DocSelection::caret(pos);
            all_ops.extend(delete_ops);
            pos
        } else {
            self.selection.focus
        };

        // Step 2: determine paste strategy based on slice shape.
        if slice.blocks.len() == 1 && slice.open_start && slice.open_end {
            // Inline fragment: insert runs preserving their styles.
            self.paste_inline_runs(insert_pos, &slice.blocks[0], &mut all_ops);
        } else if slice.blocks.len() == 1 && !slice.open_start && !slice.open_end {
            // A whole copied block should remain a block (e.g. heading/list
            // item), not collapse into the surrounding paragraph.
            self.paste_complete_blocks(insert_pos, &slice.blocks, &mut all_ops);
        } else if slice.blocks.iter().all(|b| !b.is_inline_block()) {
            // All blocks are non-inline (Image, HR, etc.) - insert as
            // complete blocks. These have no runs to merge.
            self.paste_complete_blocks(insert_pos, &slice.blocks, &mut all_ops);
        } else {
            // Multi-block paste: split, insert blocks, merge edges.
            self.paste_multi_block(insert_pos, slice, &mut all_ops);
        }

        // Normalize the entire document after paste.
        normalize(&mut self.document);

        // Clamp selection.
        self.selection.anchor = self.document.clamp_position(self.selection.anchor);
        self.selection.focus = self.document.clamp_position(self.selection.focus);

        let cursor_after = self.selection;

        // Push to undo stack as one group.
        if !all_ops.is_empty() {
            self.undo_stack.push(all_ops, cursor_before, cursor_after);
        }

        self.pending_style = InlineStyle::empty();
        self.pending_format = PendingFormat::default();
        self.cursor.reset_blink();
        self.cursor.clear_target_x();
        self.cursor.clear_target_column();
    }

    fn paste_plain_text(&mut self, text: &str) {
        let start = self.selection.start();
        if !text.contains('\n') && !text.contains('\r') {
            self.apply_action(EditAction::InsertText(text.to_owned()));
        } else {
            let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
            let blocks = normalized.split('\n').map(Block::paragraph).collect();
            let slice = DocSlice {
                blocks,
                open_start: false,
                open_end: false,
            };
            self.paste_slice(&slice);
        }

        // The addresses in pasted text become links, as typed ones do.
        let end = self.selection.focus;
        let ranges: Vec<(usize, usize, usize)> = (start.block_index..=end.block_index)
            .map(|block_index| {
                let from = if block_index == start.block_index {
                    start.offset
                } else {
                    0
                };
                let to = if block_index == end.block_index {
                    end.offset
                } else {
                    self.document.block(block_index).map_or(0, Block::char_len)
                };
                (block_index, from, to)
            })
            .collect();
        self.link_addresses(&ranges);
    }

    /// Paste an inline fragment (single block, both ends open) at `pos`.
    ///
    /// Inserts each run's text individually, applying style toggles where
    /// the run's style differs from the inherited style at the insertion
    /// point.
    fn paste_inline_runs(&mut self, pos: DocPosition, source_block: &Block, ops: &mut Vec<EditOp>) {
        let Some(paste_runs) = source_block.runs() else {
            return;
        };
        let paste_runs: Vec<StyledRun> = paste_runs
            .iter()
            .filter(|r| !r.text.is_empty())
            .cloned()
            .collect();
        if paste_runs.is_empty() {
            return;
        }

        // Block-swap strategy: clone the target block, splice in the pasted
        // runs (with correct styles AND links), then swap via RemoveBlock +
        // InsertBlock. Both ops are recorded, so redo replays correctly.
        splice_runs_into_block(
            &mut self.document,
            pos.block_index,
            pos.offset,
            &paste_runs,
            ops,
        );

        let total_chars: usize = paste_runs.iter().map(StyledRun::char_len).sum();
        self.selection =
            DocSelection::caret(DocPosition::new(pos.block_index, pos.offset + total_chars));
    }

    /// Insert atomic blocks like images and horizontal rules as complete blocks.
    fn paste_complete_blocks(&mut self, pos: DocPosition, blocks: &[Block], ops: &mut Vec<EditOp>) {
        // If the cursor is mid-block, split first so blocks insert cleanly.
        let mut insert_idx = if pos.offset > 0 {
            let split_op = EditOp::SplitBlock { position: pos };
            split_op.apply(&mut self.document);
            ops.push(split_op);
            pos.block_index + 1
        } else {
            pos.block_index
        };

        for block in blocks {
            let insert_op = EditOp::InsertBlock {
                index: insert_idx,
                block: block.clone(),
            };
            insert_op.apply(&mut self.document);
            ops.push(insert_op);
            insert_idx += 1;
        }

        // Place cursor at the start of the block after the last inserted block.
        let cursor_idx = insert_idx.min(self.document.block_count().saturating_sub(1));
        self.selection = DocSelection::caret(DocPosition::new(cursor_idx, 0));
    }

    /// Paste a multi-block slice at `pos`, merging edges and inserting middles.
    fn paste_multi_block(&mut self, pos: DocPosition, slice: &DocSlice, ops: &mut Vec<EditOp>) {
        let block_count = slice.blocks.len();

        // Split at cursor to create left and right halves.
        let split_op = EditOp::SplitBlock { position: pos };
        split_op.apply(&mut self.document);
        ops.push(split_op);

        // After split: left half at pos.block_index, right half at pos.block_index + 1.
        let left_idx = pos.block_index;

        // Merge first slice block into the left half.
        // If the first block is inline, merge its runs. Otherwise insert as a
        // complete block (e.g., Image, HR).
        let mut insert_idx = pos.block_index + 1;
        if let Some(runs) = slice.blocks[0].runs() {
            self.append_runs_to_block(left_idx, runs, ops);
        } else {
            // Non-inline first block: insert it after the left half.
            let insert_op = EditOp::InsertBlock {
                index: insert_idx,
                block: slice.blocks[0].clone(),
            };
            insert_op.apply(&mut self.document);
            ops.push(insert_op);
            insert_idx += 1;
        }

        // Insert middle blocks (indices 1..block_count-1).
        if block_count > 2 {
            for block in &slice.blocks[1..block_count - 1] {
                let insert_op = EditOp::InsertBlock {
                    index: insert_idx,
                    block: block.clone(),
                };
                insert_op.apply(&mut self.document);
                ops.push(insert_op);
                insert_idx += 1;
            }
        }

        // Handle the last block.
        let cursor_block;
        let cursor_offset;

        if block_count > 1 {
            let last_block = &slice.blocks[block_count - 1];
            let right_idx = insert_idx;
            if let Some(runs) = last_block.runs() {
                // Inline last block: merge runs into the right half (prepend).
                let pasted_len: usize = runs.iter().map(StyledRun::char_len).sum();
                self.prepend_runs_to_block(right_idx, runs, ops);
                cursor_block = right_idx;
                cursor_offset = pasted_len;
            } else {
                // Non-inline last block: insert as a complete block.
                let insert_op = EditOp::InsertBlock {
                    index: right_idx,
                    block: last_block.clone(),
                };
                insert_op.apply(&mut self.document);
                ops.push(insert_op);
                cursor_block = right_idx + 1;
                cursor_offset = 0;
            }
        } else {
            cursor_block = left_idx;
            cursor_offset = self.document.block(left_idx).map_or(0, Block::char_len);
        }

        self.selection = DocSelection::caret(DocPosition::new(cursor_block, cursor_offset));
    }

    /// Append styled runs to the end of a block, preserving formatting + links.
    ///
    /// Uses the block-swap strategy (RemoveBlock + InsertBlock) so all changes
    /// are captured as ops and survive redo.
    fn append_runs_to_block(
        &mut self,
        block_idx: usize,
        runs: &[StyledRun],
        ops: &mut Vec<EditOp>,
    ) {
        let non_empty: Vec<StyledRun> = runs.iter().filter(|r| !r.is_empty()).cloned().collect();
        if non_empty.is_empty() {
            return;
        }
        let offset = self.document.block(block_idx).map_or(0, Block::char_len);
        splice_runs_into_block(&mut self.document, block_idx, offset, &non_empty, ops);
    }

    /// Prepend styled runs to the start of a block, preserving formatting + links.
    fn prepend_runs_to_block(
        &mut self,
        block_idx: usize,
        runs: &[StyledRun],
        ops: &mut Vec<EditOp>,
    ) {
        let non_empty: Vec<StyledRun> = runs.iter().filter(|r| !r.is_empty()).cloned().collect();
        if non_empty.is_empty() {
            return;
        }
        splice_runs_into_block(&mut self.document, block_idx, 0, &non_empty, ops);
    }

    /// Update the cursor position after applying ops.
    ///
    /// Scans backwards for the last cursor-determining op: rule resolution
    /// can emit trailing fixup ops (style toggles after an insert, the
    /// block-type reset after splitting at the end of a heading) that do not
    /// move the caret and must not mask the op that does.
    fn update_cursor_after_ops(&mut self, ops: &[EditOp]) {
        for op in ops.iter().rev() {
            match op {
                EditOp::InsertText { position, text } => {
                    let char_count = text_len(text);
                    let new_pos =
                        DocPosition::new(position.block_index, position.offset + char_count);
                    self.selection = DocSelection::caret(new_pos);
                    return;
                }
                EditOp::DeleteRange { start, .. } => {
                    self.selection = DocSelection::caret(*start);
                    return;
                }
                EditOp::SplitBlock { position } => {
                    // Cursor at start of the new (second) block.
                    self.selection =
                        DocSelection::caret(DocPosition::new(position.block_index + 1, 0));
                    return;
                }
                EditOp::MergeBlocks {
                    merge_offset,
                    block_index,
                    ..
                } => {
                    // Cursor at the merge point in the previous block.
                    let target_block = block_index.saturating_sub(1);
                    self.selection =
                        DocSelection::caret(DocPosition::new(target_block, *merge_offset));
                    return;
                }
                EditOp::ToggleInlineStyle { .. }
                | EditOp::SetBlockType { .. }
                | EditOp::SetBlockAttrs { .. }
                | EditOp::InsertBlock { .. }
                | EditOp::RemoveBlock { .. }
                | EditOp::ReplaceBlock { .. }
                | EditOp::RestoreMergedBlock { .. } => {
                    // These don't move the cursor; keep scanning.
                }
            }
        }
    }

    /// Undo the last action.
    pub fn undo(&mut self) {
        let Some(group) = self.undo_stack.undo() else {
            return;
        };

        // The edit is undone where it was made: in its table cell.
        self.set_scope(group.scope.clone());
        self.in_scope(|state| {
            // Apply inverse ops in reverse order. Use `invert_with_doc` so
            // that InsertText captures the actual styled runs from the
            // document (the text is still present before applying the
            // inverse).
            for op in group.ops.iter().rev() {
                op.invert_with_doc(&state.document)
                    .apply(&mut state.document);
            }

            normalize(&mut state.document);
            state.selection = group.cursor_before;
            state.selection.anchor = state.document.clamp_position(state.selection.anchor);
            state.selection.focus = state.document.clamp_position(state.selection.focus);
        });
        self.cursor.reset_blink();
    }

    /// Redo the last undone action.
    pub fn redo(&mut self) {
        let Some(group) = self.undo_stack.redo() else {
            return;
        };

        // The edit is made again where it was made: in its table cell.
        self.set_scope(group.scope.clone());
        self.in_scope(|state| {
            // Re-apply ops in order.
            for op in &group.ops {
                op.apply(&mut state.document);
            }

            normalize(&mut state.document);
            state.selection = group.cursor_after;
            state.selection.anchor = state.document.clamp_position(state.selection.anchor);
            state.selection.focus = state.document.clamp_position(state.selection.focus);
        });
        self.cursor.reset_blink();
    }

    /// Apply a cursor movement.
    fn apply_move(&mut self, move_action: MoveAction, extend_selection: bool) {
        let doc = &self.document;
        let focus = self.selection.focus;

        let new_focus = match move_action {
            MoveAction::Left => {
                // If there's a non-collapsed selection and not extending, collapse to start.
                if !extend_selection && !self.selection.is_collapsed() {
                    self.selection.start()
                } else {
                    input::move_left(doc, focus)
                }
            }
            MoveAction::Right => {
                if !extend_selection && !self.selection.is_collapsed() {
                    self.selection.end()
                } else {
                    input::move_right(doc, focus)
                }
            }
            MoveAction::WordLeft => input::word_left(doc, focus),
            MoveAction::WordRight => input::word_right(doc, focus),
            MoveAction::Home => input::home(focus),
            MoveAction::End => input::end(doc, focus),
            MoveAction::DocumentStart => input::document_start(),
            MoveAction::DocumentEnd => input::document_end(doc),
            MoveAction::Up | MoveAction::Down => {
                // Vertical movement requires paragraph layout info which is
                // renderer-specific. Without renderer access we approximate
                // column preservation using a saved character offset
                // (`target_column`). On the first vertical move the current
                // offset is remembered; subsequent vertical moves use that
                // remembered offset so that traversing a short block and then
                // a long block returns to the original column.
                let desired_offset = self.cursor.target_column().unwrap_or(focus.offset);

                // Save target_column on first vertical move.
                if self.cursor.target_column().is_none() {
                    self.cursor.set_target_column(focus.offset);
                }

                match move_action {
                    MoveAction::Up => {
                        if focus.block_index > 0 {
                            let prev_len =
                                doc.block(focus.block_index - 1).map_or(0, Block::char_len);
                            DocPosition::new(focus.block_index - 1, prev_len.min(desired_offset))
                        } else {
                            DocPosition::new(0, 0)
                        }
                    }
                    MoveAction::Down => {
                        if focus.block_index + 1 < doc.block_count() {
                            let next_len =
                                doc.block(focus.block_index + 1).map_or(0, Block::char_len);
                            DocPosition::new(focus.block_index + 1, next_len.min(desired_offset))
                        } else {
                            doc.end_position()
                        }
                    }
                    _ => focus,
                }
            }
        };

        if extend_selection {
            self.selection = DocSelection::range(self.selection.anchor, new_focus);
        } else {
            self.selection = DocSelection::caret(new_focus);
        }

        self.cursor.reset_blink();

        // Clear target_x and target_column on horizontal movement, preserve on vertical.
        if !matches!(move_action, MoveAction::Up | MoveAction::Down) {
            self.cursor.clear_target_x();
            self.cursor.clear_target_column();
        }
    }

    /// Handle a click at a resolved document position.
    fn handle_click(&mut self, doc_pos: DocPosition) {
        self.cursor.focus();
        self.cursor.reset_blink();

        let doc_pos = self.document.clamp_position(doc_pos);
        // A click where the caret already is keeps the style and format
        // chosen there for the next typing; a click elsewhere drops them.
        let same_place = self.selection == DocSelection::caret(doc_pos);
        self.selection = DocSelection::caret(doc_pos);
        self.drag = Some(DragState::start(doc_pos));
        if !same_place {
            self.pending_style = InlineStyle::empty();
            self.pending_format = PendingFormat::default();
        }
    }

    /// Handle a double-click: select the word at the clicked position.
    fn handle_double_click(&mut self, doc_pos: DocPosition) {
        self.cursor.focus();
        self.cursor.reset_blink();
        let doc_pos = self.document.clamp_position(doc_pos);
        let (start, end) = input::word_at(&self.document, doc_pos);
        self.selection = DocSelection::range(start, end);
        self.drag = None;
        self.pending_style = InlineStyle::empty();
        self.pending_format = PendingFormat::default();
    }

    /// Handle a triple-click: select the entire block at the clicked position.
    fn handle_triple_click(&mut self, doc_pos: DocPosition) {
        self.cursor.focus();
        self.cursor.reset_blink();
        let doc_pos = self.document.clamp_position(doc_pos);
        let (start, end) = input::select_block(&self.document, doc_pos);
        self.selection = DocSelection::range(start, end);
        self.drag = None;
        self.pending_style = InlineStyle::empty();
        self.pending_format = PendingFormat::default();
    }

    /// Handle a drag to a resolved document position by extending the selection.
    fn handle_drag(&mut self, doc_pos: DocPosition) {
        let doc_pos = self.document.clamp_position(doc_pos);
        if let Some(drag) = &self.drag {
            self.selection = DocSelection::range(drag.anchor, doc_pos);
        }
        self.cursor.reset_blink();
    }
}

impl Default for EditorState {
    fn default() -> Self {
        Self::new()
    }
}

// ── Paste style helper ───────────────────────────────────

/// Splice styled runs (with links) into a block at `offset` using the
/// block-swap strategy: RemoveBlock + InsertBlock. Both ops are recorded,
/// so redo replays correctly - no side-channel mutations needed.
fn splice_runs_into_block(
    doc: &mut Document,
    block_idx: usize,
    offset: usize,
    runs: &[StyledRun],
    ops: &mut Vec<EditOp>,
) {
    let Some(original) = doc.block(block_idx) else {
        return;
    };
    let original = original.clone();

    // Build the new block by splicing the pasted runs into the original.
    let mut new_block = original.clone();
    if let Some(existing_runs) = new_block.runs_mut() {
        // Split existing runs at the insertion offset.
        let split_idx = crate::document::split_runs_at_char_offset(existing_runs, offset);

        // Insert the pasted runs at the split point.
        for (insert_idx, run) in (split_idx..).zip(runs.iter()) {
            existing_runs.insert(insert_idx, run.clone());
        }
    }

    // Emit RemoveBlock + InsertBlock (the block-swap pattern).
    let remove_op = EditOp::RemoveBlock {
        index: block_idx,
        saved: original,
    };
    // RemoveBlock won't remove the last block, so handle that edge case.
    // If the document has only one block, we replace instead.
    if doc.block_count() <= 1 {
        // Can't use RemoveBlock; use replace_block directly and record
        // as InsertBlock at 0 + RemoveBlock at 1 (after insert).
        let insert_op = EditOp::InsertBlock {
            index: block_idx,
            block: new_block.clone(),
        };
        insert_op.apply(doc);
        ops.push(insert_op);

        // Now remove the old block (which shifted to block_idx + 1).
        if doc.block_count() > 1 {
            let remove_old = EditOp::RemoveBlock {
                index: block_idx + 1,
                saved: doc
                    .block(block_idx + 1)
                    .cloned()
                    .unwrap_or_else(Block::empty_paragraph),
            };
            remove_old.apply(doc);
            ops.push(remove_old);
        }
    } else {
        remove_op.apply(doc);
        ops.push(remove_op);

        let insert_op = EditOp::InsertBlock {
            index: block_idx,
            block: new_block,
        };
        insert_op.apply(doc);
        ops.push(insert_op);
    }
}

// ── Tests ───────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{
        Block, DocPosition, DocSelection, Document, FontFamily, FormatChange, HeadingLevel,
        InlineStyle, Rgb,
    };

    // ── EditorState::new ─────────────────────────────────

    #[test]
    fn blank_lines_exist_only_once_typed_and_undo_together() {
        let mut state = EditorState::from_html("<p>En attente</p>");
        let html = state.to_html();
        state.perform(Action::TrailingLine(2));
        assert_eq!(state.to_html(), html);
        state.perform(Action::Edit(EditAction::DeleteBackward));
        assert_eq!(state.trailing, 1);
        assert_eq!(state.to_html(), html);
        state.perform(Action::TrailingLine(2));
        state.perform(Action::Edit(EditAction::InsertText("Suite".into())));
        assert_eq!(state.document.block_count(), 3);
        assert_eq!(
            state
                .document
                .block(1)
                .expect("paragraph in the test document")
                .char_len(),
            0
        );
        assert_eq!(
            state
                .document
                .block(2)
                .expect("paragraph in the test document")
                .flattened_text(),
            "Suite"
        );
        state.perform(Action::Undo);
        assert_eq!(state.to_html(), html);
        state.perform(Action::Redo);
        assert_eq!(state.document.block_count(), 3);
    }

    #[test]
    fn formatting_a_blank_row_leaves_the_previous_paragraph_intact() {
        use crate::document::TextAlignment;
        let mut state = EditorState::from_html("<p>En attente</p>");
        let html = state.to_html();
        state.perform(Action::TrailingLine(2));
        state.perform(Action::Blur); // The toolbar takes focus.
        state.perform(Action::Edit(EditAction::SetAlignment(
            TextAlignment::Center,
        )));
        assert_eq!(
            state
                .document
                .block(0)
                .expect("paragraph in the test document")
                .attrs()
                .alignment,
            TextAlignment::Left
        );
        assert_eq!(
            state
                .document
                .block(2)
                .expect("paragraph in the test document")
                .attrs()
                .alignment,
            TextAlignment::Center
        );
        state.perform(Action::Undo);
        assert_eq!(state.to_html(), html);
    }

    #[test]
    fn moving_away_discards_blank_space_and_pasting_keeps_it() {
        let mut state = EditorState::from_html("<p>En attente</p>");
        state.perform(Action::TrailingLine(2));
        state.perform(Action::Click(DocPosition::zero()));
        state.perform(Action::Paste("Bonjour ".into()));
        assert_eq!(state.document.block_count(), 1);
        state.perform(Action::TrailingLine(1));
        state.insert_html("<p><b>Suite</b></p>");
        assert_eq!(state.document.block_count(), 2);
        assert_eq!(
            state
                .document
                .block(1)
                .expect("paragraph in the test document")
                .flattened_text(),
            "Suite"
        );
        state.perform(Action::Undo);
        assert_eq!(state.document.block_count(), 1);
    }

    #[test]
    fn new_editor_has_empty_document() {
        let state = EditorState::new();
        assert_eq!(state.document.block_count(), 1);
        assert_eq!(state.document.block(0).map(Block::char_len), Some(0));
        assert!(state.selection.is_collapsed());
        assert_eq!(state.selection.focus, DocPosition::zero());
    }

    #[test]
    fn from_document_preserves_blocks() {
        let doc = Document::from_blocks(vec![Block::paragraph("hello"), Block::paragraph("world")]);
        let state = EditorState::from_document(doc);
        assert_eq!(state.document.block_count(), 2);
        assert_eq!(
            state
                .document
                .block(0)
                .map(Block::flattened_text)
                .as_deref(),
            Some("hello")
        );
        assert_eq!(
            state
                .document
                .block(1)
                .map(Block::flattened_text)
                .as_deref(),
            Some("world")
        );
    }

    #[test]
    fn from_html_parses() {
        let state = EditorState::from_html("<p>hello</p>");
        assert_eq!(
            state
                .document
                .block(0)
                .map(Block::flattened_text)
                .as_deref(),
            Some("hello")
        );
    }

    // ── EditorState::to_html ─────────────────────────────

    #[test]
    fn to_html_round_trips() {
        let state = EditorState::from_html("<p>hello</p><p>world</p>");
        let html = state.to_html();
        assert_eq!(html, "<p>hello</p><p>world</p>");
    }

    // ── EditorState::selection_text ──────────────────────

    #[test]
    fn selection_text_collapsed_is_empty() {
        let state = EditorState::new();
        assert!(state.selection_text().is_empty());
    }

    #[test]
    fn selection_text_single_block() {
        let mut state = EditorState::from_document(Document::from_blocks(vec![Block::paragraph(
            "hello world",
        )]));
        state.selection = DocSelection::range(DocPosition::new(0, 0), DocPosition::new(0, 5));
        assert_eq!(state.selection_text(), "hello");
    }

    #[test]
    fn selection_text_cross_block() {
        let mut state = EditorState::from_document(Document::from_blocks(vec![
            Block::paragraph("hello"),
            Block::paragraph("world"),
        ]));
        state.selection = DocSelection::range(DocPosition::new(0, 3), DocPosition::new(1, 2));
        let text = state.selection_text();
        assert!(text.contains("lo"));
        assert!(text.contains("wo"));
    }

    // ── Color, font and size ─────────────────────────────

    fn run_formats(state: &EditorState, block_index: usize) -> Vec<(String, RunFormat)> {
        state
            .document
            .block(block_index)
            .and_then(Block::runs)
            .expect("runs")
            .iter()
            .map(|run| (run.text.clone(), run.format))
            .collect()
    }

    const RED: Rgb = Rgb::new(0xcc, 0x00, 0x00);

    #[test]
    fn set_format_colors_only_the_selection_and_keeps_it_selected() {
        let mut state = EditorState::from_document(Document::from_blocks(vec![Block::paragraph(
            "hello world",
        )]));
        let selection = DocSelection::range(DocPosition::new(0, 6), DocPosition::new(0, 11));
        state.selection = selection;

        state.apply_action(EditAction::SetFormat(FormatChange::Color(Some(RED))));

        let red = RunFormat {
            color: Some(RED),
            ..RunFormat::default()
        };
        assert_eq!(
            run_formats(&state, 0),
            [
                ("hello ".to_owned(), RunFormat::default()),
                ("world".to_owned(), red),
            ]
        );
        assert_eq!(state.selection, selection);
    }

    /// A spelling fix replaces the word as one undo step and leaves a caret
    /// typed after the word where it was in the text.
    #[test]
    fn replace_range_keeps_the_caret_after_the_word_and_undoes_in_one_step() {
        let mut state = EditorState::from_document(Document::from_blocks(vec![Block::paragraph(
            "il est tres content",
        )]));
        state.selection = DocSelection::caret(DocPosition::new(0, 12));

        assert!(state.replace_range(0, 7..11, "très"));
        assert_eq!(
            state.document.blocks[0].flattened_text(),
            "il est très content"
        );
        assert_eq!(
            state.selection,
            DocSelection::caret(DocPosition::new(0, 12))
        );

        state.undo();
        assert_eq!(
            state.document.blocks[0].flattened_text(),
            "il est tres content"
        );

        state.selection = DocSelection::caret(DocPosition::new(0, 9));
        assert!(state.replace_range(0, 7..11, "vraiment"));
        assert_eq!(
            state.selection,
            DocSelection::caret(DocPosition::new(0, 15))
        );
        assert!(!state.replace_range(0, 7..99, "x"));
        assert!(!state.replace_range(4, 0..1, "x"));
    }

    /// Once the text set in a font is gone, the caret sets none: it is in
    /// the writer's default font, the one picked for what comes next.
    #[test]
    fn deleting_all_the_text_of_a_font_leaves_the_caret_in_the_default_font() {
        let mut state =
            EditorState::from_document(Document::from_blocks(vec![Block::paragraph("abc")]));
        state.selection = DocSelection::range(DocPosition::new(0, 0), DocPosition::new(0, 3));
        state.apply_action(EditAction::SetFormat(FormatChange::Font(Some(
            FontFamily::GEORGIA,
        ))));
        state.selection = DocSelection::range(DocPosition::new(0, 0), DocPosition::new(0, 3));

        state.apply_action(EditAction::DeleteSelection);
        assert_eq!(
            state.current_format().font,
            None,
            "after deleting the selection"
        );

        let mut state =
            EditorState::from_document(Document::from_blocks(vec![Block::paragraph("abc")]));
        state.selection = DocSelection::range(DocPosition::new(0, 0), DocPosition::new(0, 3));
        state.apply_action(EditAction::SetFormat(FormatChange::Font(Some(
            FontFamily::GEORGIA,
        ))));
        state.selection = DocSelection::caret(DocPosition::new(0, 3));
        for _ in 0..3 {
            state.apply_action(EditAction::DeleteBackward);
        }
        assert_eq!(state.current_format().font, None, "after backspacing");

        // As written: a font picked on an empty line, three letters typed,
        // another font picked for what follows, the letters selected and
        // deleted.
        let mut state =
            EditorState::from_document(Document::from_blocks(vec![Block::paragraph("")]));
        state.selection = DocSelection::caret(DocPosition::new(0, 0));
        state.apply_action(EditAction::SetFormat(FormatChange::Font(Some(
            FontFamily::GEORGIA,
        ))));
        state.apply_action(EditAction::InsertText("abc".into()));
        state.apply_action(EditAction::SetFormat(FormatChange::Font(Some(
            FontFamily::ARIAL,
        ))));
        state.selection = DocSelection::range(DocPosition::new(0, 0), DocPosition::new(0, 3));
        assert_eq!(state.current_format().font, Some(FontFamily::GEORGIA));
        state.apply_action(EditAction::DeleteSelection);
        assert_eq!(
            state.current_format().font,
            None,
            "after typing then deleting"
        );
    }

    #[test]
    fn points_survive_selection_draft_and_send_without_resizing_pasted_text() {
        let mut editor = EditorState::from_html(
            r#"<p>Write<span style="font-size:14px">paste</span><span style="font-size:10.5pt">other</span></p>"#,
        );
        editor.selection = DocSelection::range(DocPosition::new(0, 0), DocPosition::new(0, 5));
        editor.apply_action(EditAction::SetFormat(FormatChange::Size(Some(14))));
        let draft = editor.to_html();
        let reopened = EditorState::from_html(&draft);
        assert_eq!(reopened.to_html(), draft);
        let runs = run_formats(&reopened, 0);
        let chosen = runs[0].1.size.expect("chosen size");
        assert_eq!(chosen, crate::TextSize::points(14));
        assert_eq!(runs[1].1.size, Some(crate::TextSize::pixels(14)));
        assert_eq!(runs[2].1.size.map(crate::TextSize::css_pixels), Some(14.0));
        assert_eq!(runs[1].1.size.map(crate::TextSize::point_value), Some(10.5));
        let sent = crate::mail_html::outgoing_html(
            &draft,
            Some(r#"<span style="font-size:11px">Signature</span>"#),
            crate::MailFont::from_settings(Some("Arial"), Some("14")),
            Some(r#"<p style="font-size:11pt">History</p>"#),
        );
        assert_eq!(sent.matches("font-size:14pt").count(), 2);
        for size in ["14px", "10.5pt", "11px", "11pt"] {
            assert!(sent.contains(&format!("font-size:{size}")));
        }
    }

    #[test]
    fn set_format_keeps_the_other_attributes() {
        let mut state =
            EditorState::from_document(Document::from_blocks(vec![Block::paragraph("hello")]));
        state.selection = DocSelection::range(DocPosition::new(0, 0), DocPosition::new(0, 5));

        state.apply_action(EditAction::SetFormat(FormatChange::Color(Some(RED))));
        state.apply_action(EditAction::SetFormat(FormatChange::Size(Some(24))));
        state.apply_action(EditAction::SetFormat(FormatChange::Font(Some(
            FontFamily::GEORGIA,
        ))));
        state.apply_action(EditAction::SetFormat(FormatChange::Color(None)));

        assert_eq!(
            run_formats(&state, 0),
            [(
                "hello".to_owned(),
                RunFormat {
                    color: None,
                    background: None,
                    font: Some(FontFamily::GEORGIA),
                    size: Some(crate::TextSize::points(24)),
                    image: None,
                },
            )]
        );
    }

    #[test]
    fn clear_formatting_strips_style_and_format_but_keeps_links() {
        let loud = RunFormat {
            color: Some(RED),
            background: Some(RED),
            font: Some(FontFamily::GEORGIA),
            size: Some(crate::TextSize::points(40)),
            image: None,
        };
        let mut state = EditorState::from_document(Document::from_blocks(vec![Block::Paragraph {
            attrs: Default::default(),
            runs: vec![
                StyledRun::styled("ab", InlineStyle::BOLD).with_format(loud),
                StyledRun::linked("cd", InlineStyle::ITALIC, "https://example.com")
                    .with_format(loud),
            ],
        }]));
        let before = state.document.clone();
        state.selection = DocSelection::range(DocPosition::new(0, 1), DocPosition::new(0, 4));

        state.apply_action(EditAction::ClearFormatting);

        let runs = state.document.block(0).and_then(Block::runs).expect("runs");
        assert_eq!(runs.len(), 3);
        assert_eq!(
            runs[0],
            StyledRun::styled("a", InlineStyle::BOLD).with_format(loud)
        );
        assert_eq!(runs[1], StyledRun::plain("b"));
        assert_eq!(
            runs[2],
            StyledRun::linked("cd", InlineStyle::empty(), "https://example.com")
        );

        state.undo();
        assert_eq!(state.document, before);
    }

    #[test]
    fn alignment_applies_to_every_block_of_the_selection_and_undoes_at_once() {
        use crate::document::{BlockAttrs, TextAlignment};
        let mut state = EditorState::from_document(Document::from_blocks(vec![
            Block::paragraph("one"),
            Block::list_item("two", false),
            Block::paragraph("three"),
            Block::paragraph("four"),
        ]));
        let before = state.document.clone();
        state.selection = DocSelection::range(DocPosition::new(0, 1), DocPosition::new(2, 1));

        state.apply_action(EditAction::SetAlignment(TextAlignment::Center));

        let alignment = |index: usize| state.document.block(index).map(|b| b.attrs().alignment);
        assert_eq!(alignment(0), Some(TextAlignment::Center));
        assert_eq!(
            alignment(1),
            Some(TextAlignment::Left),
            "a list item is left alone"
        );
        assert_eq!(alignment(2), Some(TextAlignment::Center));
        assert_eq!(
            alignment(3),
            Some(TextAlignment::Left),
            "outside the selection"
        );

        state.undo();
        assert_eq!(state.document, before);
        assert_eq!(
            state.document.block(0).map(Block::attrs),
            Some(BlockAttrs::default())
        );
    }

    #[test]
    fn indent_and_line_height_stay_inside_their_ranges() {
        use crate::document::{LINE_HEIGHT_RANGE, MAX_INDENT_LEVEL};
        let mut state =
            EditorState::from_document(Document::from_blocks(vec![Block::paragraph("one")]));
        state.selection = DocSelection::caret(DocPosition::new(0, 0));

        state.apply_action(EditAction::DecreaseIndent);
        assert_eq!(
            state.document.block(0).map(|b| b.attrs().indent_level),
            Some(0)
        );
        for _ in 0..20 {
            state.apply_action(EditAction::IncreaseIndent);
        }
        assert_eq!(
            state.document.block(0).map(|b| b.attrs().indent_level),
            Some(MAX_INDENT_LEVEL)
        );

        state.apply_action(EditAction::SetLineHeight(Some(9000)));
        assert_eq!(
            state.document.block(0).and_then(|b| b.attrs().line_height),
            Some(*LINE_HEIGHT_RANGE.end())
        );
        state.apply_action(EditAction::SetLineHeight(None));
        assert_eq!(
            state.document.block(0).and_then(|b| b.attrs().line_height),
            None
        );
    }

    #[test]
    fn enter_and_a_heading_keep_the_alignment_and_a_list_gives_it_back_on_undo() {
        use crate::document::{BlockKind, TextAlignment};
        let mut state =
            EditorState::from_document(Document::from_blocks(vec![Block::paragraph("hello")]));
        state.selection = DocSelection::caret(DocPosition::new(0, 2));
        state.apply_action(EditAction::SetAlignment(TextAlignment::Right));

        state.apply_action(EditAction::SplitBlock);
        let alignment = |state: &EditorState, index: usize| {
            state.document.block(index).map(|b| b.attrs().alignment)
        };
        assert_eq!(alignment(&state, 0), Some(TextAlignment::Right));
        assert_eq!(alignment(&state, 1), Some(TextAlignment::Right));

        state.apply_action(EditAction::SetBlockType(BlockKind::Heading(
            HeadingLevel::H1,
        )));
        assert_eq!(alignment(&state, 1), Some(TextAlignment::Right));

        let aligned = state.document.clone();
        state.apply_action(EditAction::SetBlockType(BlockKind::ListItem {
            ordered: false,
        }));
        assert_eq!(alignment(&state, 1), Some(TextAlignment::Left));
        state.undo();
        assert_eq!(state.document, aligned);
    }

    #[test]
    fn a_size_outside_the_range_is_clamped() {
        let mut state =
            EditorState::from_document(Document::from_blocks(vec![Block::paragraph("hello")]));
        state.selection = DocSelection::range(DocPosition::new(0, 0), DocPosition::new(0, 5));

        state.apply_action(EditAction::SetFormat(FormatChange::Size(Some(0))));
        assert_eq!(
            run_formats(&state, 0)[0].1.size,
            Some(crate::TextSize::points(1))
        );
        state.apply_action(EditAction::SetFormat(FormatChange::Size(Some(9000))));
        assert_eq!(
            run_formats(&state, 0)[0].1.size,
            Some(crate::TextSize::points(400))
        );
    }

    #[test]
    fn set_format_spans_blocks_and_undoes_in_one_step() {
        let mut state = EditorState::from_document(Document::from_blocks(vec![
            Block::paragraph("first"),
            Block::paragraph("second"),
        ]));
        let before = state.document.clone();
        state.selection = DocSelection::range(DocPosition::new(0, 2), DocPosition::new(1, 3));

        state.apply_action(EditAction::SetFormat(FormatChange::Size(Some(20))));

        let sized = RunFormat {
            size: Some(crate::TextSize::points(20)),
            ..RunFormat::default()
        };
        assert_eq!(
            run_formats(&state, 0),
            [
                ("fi".to_owned(), RunFormat::default()),
                ("rst".to_owned(), sized),
            ]
        );
        assert_eq!(
            run_formats(&state, 1),
            [
                ("sec".to_owned(), sized),
                ("ond".to_owned(), RunFormat::default()),
            ]
        );

        state.undo();
        assert_eq!(state.document, before);
        state.redo();
        assert_eq!(run_formats(&state, 0)[1].1, sized);
    }

    #[test]
    fn format_chosen_at_the_caret_applies_to_the_next_typing() {
        let mut state =
            EditorState::from_document(Document::from_blocks(vec![Block::paragraph("ab")]));
        state.selection = DocSelection::caret(DocPosition::new(0, 1));

        state.apply_action(EditAction::SetFormat(FormatChange::Color(Some(RED))));
        assert_eq!(state.current_format().color, Some(RED));
        assert_eq!(run_formats(&state, 0).len(), 1, "nothing is formatted yet");

        state.apply_action(EditAction::InsertText("x".into()));
        state.apply_action(EditAction::InsertText("y".into()));

        let red = RunFormat {
            color: Some(RED),
            ..RunFormat::default()
        };
        assert_eq!(
            run_formats(&state, 0),
            [
                ("a".to_owned(), RunFormat::default()),
                ("xy".to_owned(), red),
                ("b".to_owned(), RunFormat::default()),
            ]
        );
        assert!(state.pending_format.is_empty());
        assert_eq!(state.selection, DocSelection::caret(DocPosition::new(0, 3)));

        state.undo();
        state.undo();
        assert_eq!(
            run_formats(&state, 0),
            [("ab".to_owned(), RunFormat::default())]
        );
    }

    #[test]
    fn current_format_reads_the_character_before_the_caret() {
        let red = RunFormat {
            color: Some(RED),
            ..RunFormat::default()
        };
        let mut state = EditorState::from_document(Document::from_blocks(vec![Block::Paragraph {
            attrs: Default::default(),
            runs: vec![
                StyledRun::plain("ab"),
                StyledRun::plain("cd").with_format(red),
            ],
        }]));

        state.selection = DocSelection::caret(DocPosition::new(0, 2));
        assert_eq!(state.current_format(), RunFormat::default());
        state.selection = DocSelection::caret(DocPosition::new(0, 3));
        assert_eq!(state.current_format(), red);
        state.selection = DocSelection::range(DocPosition::new(0, 2), DocPosition::new(0, 4));
        assert_eq!(state.current_format(), red);
    }

    // ── EditorState::apply_action - insert ───────────────

    #[test]
    fn apply_action_insert_text() {
        let mut state = EditorState::new();
        state.apply_action(EditAction::InsertText("hello".into()));
        assert_eq!(
            state
                .document
                .block(0)
                .map(Block::flattened_text)
                .as_deref(),
            Some("hello"),
        );
        assert_eq!(state.selection.focus, DocPosition::new(0, 5));
    }

    #[test]
    fn apply_action_insert_multiple_chars() {
        let mut state = EditorState::new();
        state.apply_action(EditAction::InsertText("h".into()));
        state.apply_action(EditAction::InsertText("e".into()));
        state.apply_action(EditAction::InsertText("l".into()));
        assert_eq!(
            state
                .document
                .block(0)
                .map(Block::flattened_text)
                .as_deref(),
            Some("hel"),
        );
        assert_eq!(state.selection.focus, DocPosition::new(0, 3));
    }

    // ── EditorState::apply_action - delete ───────────────

    #[test]
    fn apply_action_delete_backward() {
        let mut state =
            EditorState::from_document(Document::from_blocks(vec![Block::paragraph("hello")]));
        state.selection = DocSelection::caret(DocPosition::new(0, 5));
        state.apply_action(EditAction::DeleteBackward);
        assert_eq!(
            state
                .document
                .block(0)
                .map(Block::flattened_text)
                .as_deref(),
            Some("hell"),
        );
        assert_eq!(state.selection.focus, DocPosition::new(0, 4));
    }

    #[test]
    fn apply_action_delete_forward() {
        let mut state =
            EditorState::from_document(Document::from_blocks(vec![Block::paragraph("hello")]));
        state.selection = DocSelection::caret(DocPosition::new(0, 0));
        state.apply_action(EditAction::DeleteForward);
        assert_eq!(
            state
                .document
                .block(0)
                .map(Block::flattened_text)
                .as_deref(),
            Some("ello"),
        );
    }

    #[test]
    fn apply_action_delete_selection() {
        let mut state = EditorState::from_document(Document::from_blocks(vec![Block::paragraph(
            "hello world",
        )]));
        state.selection = DocSelection::range(DocPosition::new(0, 5), DocPosition::new(0, 11));
        state.apply_action(EditAction::DeleteSelection);
        assert_eq!(
            state
                .document
                .block(0)
                .map(Block::flattened_text)
                .as_deref(),
            Some("hello"),
        );
    }

    // ── EditorState::apply_action - split block ──────────

    #[test]
    fn apply_action_split_block() {
        let mut state = EditorState::from_document(Document::from_blocks(vec![Block::paragraph(
            "hello world",
        )]));
        state.selection = DocSelection::caret(DocPosition::new(0, 5));
        state.apply_action(EditAction::SplitBlock);
        assert_eq!(state.document.block_count(), 2);
        assert_eq!(
            state
                .document
                .block(0)
                .map(Block::flattened_text)
                .as_deref(),
            Some("hello"),
        );
        assert_eq!(
            state
                .document
                .block(1)
                .map(Block::flattened_text)
                .as_deref(),
            Some(" world"),
        );
        // Cursor should be at start of new block.
        assert_eq!(state.selection.focus, DocPosition::new(1, 0));
    }

    // ── EditorState::apply_action - toggle inline style ──

    #[test]
    fn toggle_style_at_caret_sets_pending() {
        let mut state = EditorState::new();
        state.apply_action(EditAction::ToggleInlineStyle(InlineStyle::BOLD));
        assert!(state.pending_style.contains(InlineStyle::BOLD));
    }

    #[test]
    fn toggle_style_at_caret_toggles_off() {
        let mut state = EditorState::new();
        state.apply_action(EditAction::ToggleInlineStyle(InlineStyle::BOLD));
        assert!(state.pending_style.contains(InlineStyle::BOLD));
        state.apply_action(EditAction::ToggleInlineStyle(InlineStyle::BOLD));
        assert!(!state.pending_style.contains(InlineStyle::BOLD));
    }

    #[test]
    fn toggle_style_with_selection_applies() {
        let mut state = EditorState::from_document(Document::from_blocks(vec![Block::paragraph(
            "hello world",
        )]));
        state.selection = DocSelection::range(DocPosition::new(0, 0), DocPosition::new(0, 5));
        state.apply_action(EditAction::ToggleInlineStyle(InlineStyle::BOLD));

        let runs = state.document.block(0).and_then(Block::runs).expect("runs");
        // The first part should be bold.
        assert!(runs[0].style.contains(InlineStyle::BOLD));
    }

    // ── EditorState::undo / redo ─────────────────────────

    #[test]
    fn undo_reverts_insert() {
        let mut state = EditorState::new();
        state.apply_action(EditAction::InsertText("hello".into()));
        assert_eq!(
            state
                .document
                .block(0)
                .map(Block::flattened_text)
                .as_deref(),
            Some("hello"),
        );

        state.undo();
        assert_eq!(
            state
                .document
                .block(0)
                .map(Block::flattened_text)
                .as_deref(),
            Some(""),
        );
    }

    #[test]
    fn redo_reapplies_insert() {
        let mut state = EditorState::new();
        state.apply_action(EditAction::InsertText("hello".into()));
        state.undo();
        state.redo();
        assert_eq!(
            state
                .document
                .block(0)
                .map(Block::flattened_text)
                .as_deref(),
            Some("hello"),
        );
    }

    #[test]
    fn undo_redo_preserves_cursor() {
        let mut state = EditorState::new();
        let cursor_before = state.selection;
        state.apply_action(EditAction::InsertText("hello".into()));
        let cursor_after = state.selection;

        state.undo();
        assert_eq!(state.selection, cursor_before);

        state.redo();
        assert_eq!(state.selection, cursor_after);
    }

    #[test]
    fn multiple_undo_redo() {
        let mut state = EditorState::new();
        state.apply_action(EditAction::InsertText("a".into()));
        state.undo_stack.break_group();
        state.apply_action(EditAction::InsertText("b".into()));
        state.undo_stack.break_group();
        state.apply_action(EditAction::InsertText("c".into()));

        assert_eq!(
            state
                .document
                .block(0)
                .map(Block::flattened_text)
                .as_deref(),
            Some("abc"),
        );

        state.undo(); // remove "c"
        assert_eq!(
            state
                .document
                .block(0)
                .map(Block::flattened_text)
                .as_deref(),
            Some("ab"),
        );

        state.undo(); // remove "b"
        assert_eq!(
            state
                .document
                .block(0)
                .map(Block::flattened_text)
                .as_deref(),
            Some("a"),
        );

        state.redo(); // re-add "b"
        assert_eq!(
            state
                .document
                .block(0)
                .map(Block::flattened_text)
                .as_deref(),
            Some("ab"),
        );
    }

    // ── EditorState::apply_move ──────────────────────────

    #[test]
    fn move_left() {
        let mut state =
            EditorState::from_document(Document::from_blocks(vec![Block::paragraph("hello")]));
        state.selection = DocSelection::caret(DocPosition::new(0, 3));
        state.perform(Action::Move(MoveAction::Left));
        assert_eq!(state.selection.focus, DocPosition::new(0, 2));
        assert!(state.selection.is_collapsed());
    }

    #[test]
    fn move_right() {
        let mut state =
            EditorState::from_document(Document::from_blocks(vec![Block::paragraph("hello")]));
        state.selection = DocSelection::caret(DocPosition::new(0, 2));
        state.perform(Action::Move(MoveAction::Right));
        assert_eq!(state.selection.focus, DocPosition::new(0, 3));
    }

    #[test]
    fn move_left_collapses_selection_to_start() {
        let mut state = EditorState::from_document(Document::from_blocks(vec![Block::paragraph(
            "hello world",
        )]));
        state.selection = DocSelection::range(DocPosition::new(0, 2), DocPosition::new(0, 7));
        state.perform(Action::Move(MoveAction::Left));
        assert!(state.selection.is_collapsed());
        assert_eq!(state.selection.focus, DocPosition::new(0, 2));
    }

    #[test]
    fn move_right_collapses_selection_to_end() {
        let mut state = EditorState::from_document(Document::from_blocks(vec![Block::paragraph(
            "hello world",
        )]));
        state.selection = DocSelection::range(DocPosition::new(0, 2), DocPosition::new(0, 7));
        state.perform(Action::Move(MoveAction::Right));
        assert!(state.selection.is_collapsed());
        assert_eq!(state.selection.focus, DocPosition::new(0, 7));
    }

    #[test]
    fn select_extends_selection() {
        let mut state =
            EditorState::from_document(Document::from_blocks(vec![Block::paragraph("hello")]));
        state.selection = DocSelection::caret(DocPosition::new(0, 2));
        state.perform(Action::Select(MoveAction::Right));
        assert!(!state.selection.is_collapsed());
        assert_eq!(state.selection.anchor, DocPosition::new(0, 2));
        assert_eq!(state.selection.focus, DocPosition::new(0, 3));
    }

    #[test]
    fn select_all() {
        let mut state = EditorState::from_document(Document::from_blocks(vec![
            Block::paragraph("hello"),
            Block::paragraph("world"),
        ]));
        state.perform(Action::SelectAll);
        assert_eq!(state.selection.start(), DocPosition::zero());
        assert_eq!(state.selection.end(), DocPosition::new(1, 5));
    }

    #[test]
    fn move_home_end() {
        let mut state = EditorState::from_document(Document::from_blocks(vec![Block::paragraph(
            "hello world",
        )]));
        state.selection = DocSelection::caret(DocPosition::new(0, 5));

        state.perform(Action::Move(MoveAction::Home));
        assert_eq!(state.selection.focus, DocPosition::new(0, 0));

        state.perform(Action::Move(MoveAction::End));
        assert_eq!(state.selection.focus, DocPosition::new(0, 11));
    }

    #[test]
    fn move_document_start_end() {
        let mut state = EditorState::from_document(Document::from_blocks(vec![
            Block::paragraph("hello"),
            Block::paragraph("world"),
        ]));
        state.selection = DocSelection::caret(DocPosition::new(0, 3));

        state.perform(Action::Move(MoveAction::DocumentEnd));
        assert_eq!(state.selection.focus, DocPosition::new(1, 5));

        state.perform(Action::Move(MoveAction::DocumentStart));
        assert_eq!(state.selection.focus, DocPosition::zero());
    }

    #[test]
    fn move_up_down() {
        let mut state = EditorState::from_document(Document::from_blocks(vec![
            Block::paragraph("hello"),
            Block::paragraph("world"),
            Block::paragraph("foo"),
        ]));
        state.selection = DocSelection::caret(DocPosition::new(1, 3));

        state.perform(Action::Move(MoveAction::Up));
        assert_eq!(state.selection.focus.block_index, 0);

        state.selection = DocSelection::caret(DocPosition::new(1, 3));
        state.perform(Action::Move(MoveAction::Down));
        assert_eq!(state.selection.focus.block_index, 2);
    }

    #[test]
    fn vertical_move_preserves_offset_through_short_block() {
        // Three blocks: long (15 chars), short (2 chars), long (20 chars).
        // Start at offset 10 in block 0, move down through block 1 (short)
        // to block 2. The offset should recover to 10 in block 2.
        let mut state = EditorState::from_document(Document::from_blocks(vec![
            Block::paragraph("abcdefghijklmno"),      // len 15
            Block::paragraph("xy"),                   // len 2
            Block::paragraph("12345678901234567890"), // len 20
        ]));
        state.selection = DocSelection::caret(DocPosition::new(0, 10));

        // Move down to block 1 - offset clamped to 2
        state.perform(Action::Move(MoveAction::Down));
        assert_eq!(state.selection.focus, DocPosition::new(1, 2));

        // Move down to block 2 - offset should recover to 10 (the saved target)
        state.perform(Action::Move(MoveAction::Down));
        assert_eq!(state.selection.focus, DocPosition::new(2, 10));
    }

    #[test]
    fn vertical_move_preserves_offset_through_short_block_upward() {
        let mut state = EditorState::from_document(Document::from_blocks(vec![
            Block::paragraph("12345678901234567890"), // len 20
            Block::paragraph("ab"),                   // len 2
            Block::paragraph("abcdefghijklmno"),      // len 15
        ]));
        state.selection = DocSelection::caret(DocPosition::new(2, 12));

        // Move up to block 1 - clamped to 2
        state.perform(Action::Move(MoveAction::Up));
        assert_eq!(state.selection.focus, DocPosition::new(1, 2));

        // Move up to block 0 - offset recovers to 12
        state.perform(Action::Move(MoveAction::Up));
        assert_eq!(state.selection.focus, DocPosition::new(0, 12));
    }

    #[test]
    fn horizontal_move_clears_target_column() {
        let mut state = EditorState::from_document(Document::from_blocks(vec![
            Block::paragraph("abcdefghij"), // len 10
            Block::paragraph("xy"),         // len 2
            Block::paragraph("abcdefghij"), // len 10
        ]));
        state.selection = DocSelection::caret(DocPosition::new(0, 8));

        // Move down - saves target_column = 8, lands at (1, 2)
        state.perform(Action::Move(MoveAction::Down));
        assert_eq!(state.selection.focus, DocPosition::new(1, 2));

        // Horizontal move clears target_column
        state.perform(Action::Move(MoveAction::Left));
        assert_eq!(state.selection.focus, DocPosition::new(1, 1));

        // Move down again - target_column is now 1 (the current offset)
        state.perform(Action::Move(MoveAction::Down));
        assert_eq!(state.selection.focus, DocPosition::new(2, 1));
    }

    #[test]
    fn vertical_move_at_boundary_clamps_correctly() {
        let mut state =
            EditorState::from_document(Document::from_blocks(vec![Block::paragraph("abc")]));
        state.selection = DocSelection::caret(DocPosition::new(0, 2));

        // Move up at top boundary - goes to (0, 0)
        state.perform(Action::Move(MoveAction::Up));
        assert_eq!(state.selection.focus, DocPosition::new(0, 0));

        // Move down at bottom boundary - goes to end position
        state.selection = DocSelection::caret(DocPosition::new(0, 2));
        state.perform(Action::Move(MoveAction::Down));
        assert_eq!(state.selection.focus, DocPosition::new(0, 3));
    }

    // ── EditorState::set_selection ───────────────────────

    #[test]
    fn set_selection() {
        let mut state =
            EditorState::from_document(Document::from_blocks(vec![Block::paragraph("hello")]));
        let sel = DocSelection::range(DocPosition::new(0, 1), DocPosition::new(0, 4));
        state.set_selection(sel);
        assert_eq!(state.selection, sel);
    }

    // ── EditorState::perform - focus / blur ──────────────

    #[test]
    fn focus_and_blur() {
        let mut state = EditorState::new();
        assert!(!state.is_focused());

        state.perform(Action::Focus);
        assert!(state.is_focused());

        state.perform(Action::Blur);
        assert!(!state.is_focused());
    }

    // ── Pending style cleared after edit ─────────────────

    #[test]
    fn pending_style_cleared_after_insert() {
        let mut state = EditorState::new();
        state.apply_action(EditAction::ToggleInlineStyle(InlineStyle::BOLD));
        assert!(state.pending_style.contains(InlineStyle::BOLD));

        state.apply_action(EditAction::InsertText("x".into()));
        assert!(state.pending_style.is_empty());
    }

    // ── Insert replaces selection ────────────────────────

    #[test]
    fn insert_replaces_selection() {
        let mut state = EditorState::from_document(Document::from_blocks(vec![Block::paragraph(
            "hello world",
        )]));
        state.selection = DocSelection::range(DocPosition::new(0, 5), DocPosition::new(0, 11));
        state.apply_action(EditAction::InsertText("!".into()));
        assert_eq!(
            state
                .document
                .block(0)
                .map(Block::flattened_text)
                .as_deref(),
            Some("hello!"),
        );
    }

    // ── Backspace at block start merges ──────────────────

    #[test]
    fn backspace_at_block_start_merges() {
        let mut state = EditorState::from_document(Document::from_blocks(vec![
            Block::paragraph("hello"),
            Block::paragraph("world"),
        ]));
        state.selection = DocSelection::caret(DocPosition::new(1, 0));
        state.apply_action(EditAction::DeleteBackward);
        assert_eq!(state.document.block_count(), 1);
        assert_eq!(
            state
                .document
                .block(0)
                .map(Block::flattened_text)
                .as_deref(),
            Some("helloworld"),
        );
        assert_eq!(state.selection.focus, DocPosition::new(0, 5));
    }

    // ── Undo stack grouping ─────────────────────────────

    #[test]
    fn consecutive_inserts_group_in_undo() {
        let mut state = EditorState::new();
        state.apply_action(EditAction::InsertText("a".into()));
        state.apply_action(EditAction::InsertText("b".into()));
        state.apply_action(EditAction::InsertText("c".into()));

        // All consecutive inserts should merge into one undo group.
        assert_eq!(state.undo_stack.undo_len(), 1);

        state.undo();
        assert_eq!(
            state
                .document
                .block(0)
                .map(Block::flattened_text)
                .as_deref(),
            Some(""),
        );
    }

    // ── Default trait ────────────────────────────────────

    #[test]
    fn default_creates_empty() {
        let state = EditorState::default();
        assert_eq!(state.document.block_count(), 1);
        assert!(state.selection.is_collapsed());
    }

    // ── Pending style applied to inserted text ──────────

    #[test]
    fn pending_bold_applied_to_inserted_text() {
        let mut state = EditorState::new();
        // Toggle bold at caret (sets pending style).
        state.apply_action(EditAction::ToggleInlineStyle(InlineStyle::BOLD));
        assert!(state.pending_style.contains(InlineStyle::BOLD));

        // Type 'x' - should be bold.
        state.apply_action(EditAction::InsertText("x".into()));
        assert!(
            state.pending_style.is_empty(),
            "pending style should be cleared after insert"
        );

        let runs = state.document.block(0).and_then(Block::runs).expect("runs");
        // The 'x' run should be bold.
        let bold_runs: Vec<_> = runs.iter().filter(|r| !r.is_empty()).collect();
        assert!(
            bold_runs
                .iter()
                .all(|r| r.style.contains(InlineStyle::BOLD)),
            "all non-empty runs should be bold, got: {bold_runs:?}",
        );
    }

    #[test]
    fn bold_toggled_inside_bold_text_types_plain_and_shows_off() {
        let mut state = EditorState::from_document(Document::from_blocks(vec![Block::Paragraph {
            attrs: Default::default(),
            runs: vec![StyledRun::styled("gras", InlineStyle::BOLD)],
        }]));
        state.selection = DocSelection::caret(DocPosition::new(0, 4));
        assert!(state.current_style().contains(InlineStyle::BOLD));

        state.apply_action(EditAction::ToggleInlineStyle(InlineStyle::BOLD));
        assert!(!state.current_style().contains(InlineStyle::BOLD));
        state.apply_action(EditAction::InsertText("x".into()));

        let runs = state.document.block(0).and_then(Block::runs).expect("runs");
        let typed = runs
            .iter()
            .find(|run| run.text.contains('x'))
            .expect("typed");
        assert!(!typed.style.contains(InlineStyle::BOLD), "{runs:?}");
        assert!(!state.current_style().contains(InlineStyle::BOLD));
    }

    #[test]
    fn bold_chosen_from_the_toolbar_survives_a_click_back_on_the_caret() {
        let mut state = EditorState::new();
        type_chars(&mut state, "texte");
        // The toolbar button takes the focus with its click, then toggles.
        state.perform(Action::Blur);
        state.perform(Action::Edit(EditAction::ToggleInlineStyle(
            InlineStyle::BOLD,
        )));
        assert!(state.is_focused(), "the text gets the keyboard back");

        // A click back where the caret is keeps the bold chosen.
        state.perform(Action::Click(DocPosition::new(0, 5)));
        assert!(state.current_style().contains(InlineStyle::BOLD));
        type_chars(&mut state, " gras");
        let runs = state.document.block(0).and_then(Block::runs).expect("runs");
        let typed = runs
            .iter()
            .find(|run| run.text.contains("gras"))
            .expect("typed");
        assert!(typed.style.contains(InlineStyle::BOLD), "{runs:?}");

        // A click elsewhere drops a choice not yet typed.
        state.perform(Action::Edit(EditAction::ToggleInlineStyle(
            InlineStyle::ITALIC,
        )));
        state.perform(Action::Click(DocPosition::new(0, 1)));
        assert!(!state.current_style().contains(InlineStyle::ITALIC));
    }

    #[test]
    fn a_selection_shows_the_style_of_its_first_character() {
        let mut state = EditorState::from_document(Document::from_blocks(vec![Block::Paragraph {
            attrs: Default::default(),
            runs: vec![
                StyledRun::styled("ital", InlineStyle::ITALIC),
                StyledRun::plain(" plain"),
            ],
        }]));
        state.selection = DocSelection::range(DocPosition::new(0, 0), DocPosition::new(0, 8));
        assert_eq!(state.current_style(), InlineStyle::ITALIC);
    }

    #[test]
    fn a_translation_replaces_the_whole_text_and_undoes_in_one_step() {
        let mut state = EditorState::from_html("<p>Bonjour</p><p><b>Merci</b></p>");
        let original = state.to_html();
        let (source, selection_only) = state.translation_source();
        assert!(!selection_only);
        assert!(source.contains("Bonjour") && source.contains("Merci"));

        state.replace_with_translation("<p>Hello</p><p><b>Thanks</b></p>", false);
        assert_eq!(block_texts(&state), ["Hello", "Thanks"]);
        assert!(state.is_focused());

        state.perform(Action::Undo);
        assert_eq!(state.to_html(), original);
    }

    #[test]
    fn a_translation_of_a_selection_replaces_only_it() {
        let mut state = EditorState::from_html("<p>Bonjour Julie</p><p>Merci</p>");
        state.set_selection(DocSelection::range(
            DocPosition::new(0, 0),
            DocPosition::new(0, 7),
        ));
        let (source, selection_only) = state.translation_source();
        assert!(selection_only);
        assert!(
            source.contains("Bonjour") && !source.contains("Merci"),
            "{source}"
        );

        state.replace_with_translation("<p>Hello</p>", true);
        assert_eq!(block_texts(&state), ["Hello Julie", "Merci"]);
    }

    #[test]
    fn pending_style_insert_places_caret_after_text() {
        // Regression: the trailing ToggleInlineStyle fixup op used to mask
        // the InsertText when computing the post-edit caret, leaving the
        // caret BEFORE the typed character - the next keystroke then landed
        // in front of it, scrambling the text.
        let mut state = EditorState::new();
        state.apply_action(EditAction::ToggleInlineStyle(InlineStyle::BOLD));
        state.apply_action(EditAction::InsertText("x".into()));
        assert_eq!(state.selection.focus, DocPosition::new(0, 1));

        state.apply_action(EditAction::InsertText("y".into()));
        assert_eq!(
            state
                .document
                .block(0)
                .map(Block::flattened_text)
                .as_deref(),
            Some("xy"),
        );
        assert_eq!(state.selection.focus, DocPosition::new(0, 2));
    }

    #[test]
    fn replacing_styled_selection_with_typed_text_keeps_style() {
        let mut state = EditorState::from_document(Document::from_blocks(vec![Block::Paragraph {
            attrs: Default::default(),
            runs: vec![StyledRun::styled("abc", InlineStyle::BOLD)],
        }]));
        state.selection = DocSelection::range(DocPosition::new(0, 0), DocPosition::new(0, 3));
        state.apply_action(EditAction::InsertText("x".into()));

        assert_eq!(
            state
                .document
                .block(0)
                .map(Block::flattened_text)
                .as_deref(),
            Some("x"),
        );
        let runs = state.document.block(0).and_then(Block::runs).expect("runs");
        assert!(
            runs.iter()
                .filter(|r| !r.is_empty())
                .all(|r| r.style.contains(InlineStyle::BOLD)),
            "replacement should inherit the deleted selection's bold, got {runs:?}",
        );
        assert_eq!(state.selection.focus, DocPosition::new(0, 1));
    }

    #[test]
    fn enter_at_end_of_heading_moves_caret_to_new_paragraph() {
        // The SetBlockType fixup after the split must not mask the
        // SplitBlock when computing the caret.
        let mut state = EditorState::from_document(Document::from_blocks(vec![Block::Heading {
            attrs: Default::default(),
            level: HeadingLevel::H1,
            runs: vec![StyledRun::plain("Title")],
        }]));
        state.selection = DocSelection::caret(DocPosition::new(0, 5));
        state.apply_action(EditAction::SplitBlock);

        assert!(matches!(
            state.document.block(1),
            Some(Block::Paragraph { .. })
        ));
        assert_eq!(state.selection.focus, DocPosition::new(1, 0));
    }

    #[test]
    fn delete_selection_starting_after_image_keeps_image() {
        // Caret after the image (reachable via ArrowRight), selection
        // extended into the next block: the image is outside the selection
        // and must survive the delete.
        let image = Block::Image {
            src: "cid:1".into(),
            alt: "logo".into(),
            width: None,
            height: None,
        };
        let mut state = EditorState::from_document(Document::from_blocks(vec![
            image,
            Block::paragraph("hello"),
        ]));
        state.selection = DocSelection::range(DocPosition::new(0, 1), DocPosition::new(1, 3));
        state.apply_action(EditAction::DeleteSelection);

        assert!(matches!(state.document.block(0), Some(Block::Image { .. })));
        assert_eq!(
            state
                .document
                .block(1)
                .map(Block::flattened_text)
                .as_deref(),
            Some("lo"),
        );
        assert_eq!(state.selection.focus, DocPosition::new(1, 0));
    }

    #[test]
    fn delete_selection_starting_after_image_undo_restores() {
        let image = Block::Image {
            src: "cid:1".into(),
            alt: "logo".into(),
            width: None,
            height: None,
        };
        let original = Document::from_blocks(vec![image, Block::paragraph("hello")]);
        let mut state = EditorState::from_document(original.clone());
        state.selection = DocSelection::range(DocPosition::new(0, 1), DocPosition::new(1, 3));
        state.apply_action(EditAction::DeleteSelection);
        state.perform(Action::Undo);

        assert_eq!(state.document, original);
    }

    #[test]
    fn insert_at_link_end_does_not_extend_link() {
        let mut state = EditorState::from_document(Document::from_blocks(vec![Block::Paragraph {
            attrs: Default::default(),
            runs: vec![
                StyledRun::linked("link", InlineStyle::BOLD, "https://example.com"),
                StyledRun::plain(" plain"),
            ],
        }]));
        state.selection = DocSelection::caret(DocPosition::new(0, 4));

        state.apply_action(EditAction::InsertText("!".into()));

        let runs = state.document.block(0).and_then(Block::runs).expect("runs");
        let unlinked = runs
            .iter()
            .find(|run| run.text.starts_with('!'))
            .expect("inserted");
        assert_eq!(unlinked.link, None);
        assert!(!unlinked.style.contains(InlineStyle::BOLD));
    }

    /// The (text, href) of every link in the block, adjacent runs of one
    /// link joined.
    fn block_links(state: &EditorState, block_index: usize) -> Vec<(String, String)> {
        let mut links: Vec<(String, String)> = Vec::new();
        let runs = state
            .document
            .block(block_index)
            .and_then(Block::runs)
            .unwrap_or_default();
        for run in runs {
            if let Some(href) = &run.link {
                match links.last_mut() {
                    Some((text, last)) if last == href => text.push_str(&run.text),
                    _ => links.push((run.text.clone(), href.clone())),
                }
            }
        }
        links
    }

    fn type_chars(state: &mut EditorState, text: &str) {
        for ch in text.chars() {
            state.perform(Action::Edit(EditAction::InsertText(ch.to_string())));
        }
    }

    fn capitalizing_editor() -> EditorState {
        let mut state = EditorState::new();
        state.sentence_capitals = Some(true);
        state
    }

    #[test]
    fn sentences_typed_start_with_a_capital() {
        let mut state = capitalizing_editor();
        type_chars(&mut state, "bonjour. merci ! à demain ? oui");
        assert_eq!(
            block_texts(&state),
            vec!["Bonjour. Merci ! À demain ? Oui".to_owned()]
        );
        assert_eq!(
            state.selection,
            DocSelection::caret(DocPosition::new(0, 31))
        );

        state.perform(Action::Edit(EditAction::SplitBlock));
        type_chars(&mut state, "cordialement");
        assert_eq!(block_texts(&state)[1], "Cordialement");
    }

    #[test]
    fn abbreviations_and_addresses_keep_their_lowercase() {
        let mut state = capitalizing_editor();
        type_chars(&mut state, "voir www.example.com, cf. le site, etc. merci");
        assert_eq!(
            block_texts(&state),
            vec!["Voir www.example.com, cf. le site, etc. merci".to_owned()]
        );
    }

    #[test]
    fn undo_right_after_the_capital_keeps_the_lowercase_letter() {
        let mut state = capitalizing_editor();
        type_chars(&mut state, "iphone");
        assert_eq!(block_texts(&state), vec!["Iphone".to_owned()]);

        // The letters typed after it undo first, then the capital alone.
        state.perform(Action::Undo);
        assert_eq!(block_texts(&state), vec!["I".to_owned()]);
        state.perform(Action::Undo);
        assert_eq!(block_texts(&state), vec!["i".to_owned()]);
        assert_eq!(state.selection, DocSelection::caret(DocPosition::new(0, 1)));
        type_chars(&mut state, "phone");
        assert_eq!(block_texts(&state), vec!["iphone".to_owned()]);
    }

    #[test]
    fn without_the_setting_nothing_changes() {
        let mut state = EditorState::new();
        state.sentence_capitals = Some(false);
        type_chars(&mut state, "bonjour. merci");
        assert_eq!(block_texts(&state), vec!["bonjour. merci".to_owned()]);
    }

    #[test]
    fn an_address_becomes_a_link_when_the_space_after_it_is_typed() {
        let mut state = EditorState::new();
        type_chars(&mut state, "voir www.example.com");
        assert!(block_links(&state, 0).is_empty());

        type_chars(&mut state, " ");
        assert_eq!(
            block_links(&state, 0),
            vec![(
                "www.example.com".to_owned(),
                "https://www.example.com".to_owned()
            )]
        );
        assert_eq!(
            state.selection,
            DocSelection::caret(DocPosition::new(0, 21))
        );

        // Text typed after it is not part of the link.
        type_chars(&mut state, "ok");
        assert_eq!(block_links(&state, 0).len(), 1);
        assert_eq!(block_links(&state, 0)[0].0, "www.example.com");
    }

    #[test]
    fn letters_typed_after_a_pasted_address_join_its_link() {
        let mut state = EditorState::new();
        state.paste_plain_text("https://github.com/example/m");
        type_chars(&mut state, "emo");
        let full = "https://github.com/example/memo";
        assert_eq!(
            block_links(&state, 0),
            vec![(full.to_owned(), full.to_owned())]
        );

        // A blank ends it: what follows is text.
        type_chars(&mut state, " ok");
        assert_eq!(
            block_links(&state, 0),
            vec![(full.to_owned(), full.to_owned())]
        );

        // Undo takes back the last letters typed with the growth they made.
        state.perform(Action::Undo);
        state.perform(Action::Undo);
        let shorter = block_links(&state, 0);
        assert_eq!(shorter.len(), 1);
        assert_eq!(shorter[0].0, shorter[0].1);
        assert!(full.starts_with(&shorter[0].0));
    }

    #[test]
    fn undo_right_after_drops_the_link_and_keeps_the_text() {
        let mut state = EditorState::new();
        type_chars(&mut state, "https://example.com ");
        assert_eq!(block_links(&state, 0).len(), 1);

        state.perform(Action::Undo);
        assert!(block_links(&state, 0).is_empty());
        assert_eq!(block_texts(&state), vec!["https://example.com ".to_owned()]);

        // A later space does not link it again.
        type_chars(&mut state, "a ");
        assert!(block_links(&state, 0).is_empty());

        state.perform(Action::Redo);
        assert!(block_links(&state, 0).is_empty());
    }

    #[test]
    fn enter_after_an_address_links_it() {
        let mut state = EditorState::new();
        type_chars(&mut state, "jo@example.com");
        state.perform(Action::Edit(EditAction::SplitBlock));
        assert_eq!(
            block_links(&state, 0),
            vec![(
                "jo@example.com".to_owned(),
                "mailto:jo@example.com".to_owned()
            )]
        );
        assert_eq!(state.selection, DocSelection::caret(DocPosition::new(1, 0)));
    }

    #[test]
    fn pasted_addresses_become_links() {
        let mut state = EditorState::new();
        state.perform(Action::Paste(
            "lien https://example.com/a\net www.example.org".into(),
        ));
        assert_eq!(
            block_links(&state, 0),
            vec![(
                "https://example.com/a".to_owned(),
                "https://example.com/a".to_owned()
            )]
        );
        assert_eq!(
            block_links(&state, 1),
            vec![(
                "www.example.org".to_owned(),
                "https://www.example.org".to_owned()
            )]
        );
    }

    #[test]
    fn insert_link_links_its_text_and_undoes_in_one_step() {
        let mut state = EditorState::new();
        type_chars(&mut state, "voir ");
        state.insert_link("le site", "example.com");
        assert_eq!(
            block_links(&state, 0),
            vec![("le site".to_owned(), "https://example.com".to_owned())]
        );

        state.perform(Action::Undo);
        assert!(block_links(&state, 0).is_empty());
        assert_eq!(block_texts(&state), vec!["voir ".to_owned()]);
    }

    #[test]
    fn a_colored_link_stays_a_link() {
        let mut state = EditorState::new();
        type_chars(&mut state, "https://example.com ");
        state.selection = DocSelection::range(DocPosition::new(0, 0), DocPosition::new(0, 19));
        state.perform(Action::Edit(EditAction::SetFormat(FormatChange::Color(
            Some(Rgb { r: 0, g: 0, b: 0 }),
        ))));
        let runs = state.document.block(0).and_then(Block::runs).expect("runs");
        assert_eq!(runs[0].link.as_deref(), Some("https://example.com"));
        assert!(runs[0].format.color.is_some());
    }

    #[test]
    fn collapsed_toggle_inside_link_formats_link_not_pending_style() {
        let mut state = EditorState::from_document(Document::from_blocks(vec![Block::Paragraph {
            attrs: Default::default(),
            runs: vec![StyledRun::linked(
                "link",
                InlineStyle::empty(),
                "https://example.com",
            )],
        }]));
        state.selection = DocSelection::caret(DocPosition::new(0, 2));

        state.apply_action(EditAction::ToggleInlineStyle(InlineStyle::BOLD));

        assert!(state.pending_style.is_empty());
        let runs = state.document.block(0).and_then(Block::runs).expect("runs");
        assert!(runs[0].style.contains(InlineStyle::BOLD));
        assert_eq!(runs[0].link.as_deref(), Some("https://example.com"));
    }

    // ── Clipboard: internal copy/paste ───────────────────

    #[test]
    fn copy_captures_internal_clipboard() {
        let mut state = EditorState::from_document(Document::from_blocks(vec![Block::paragraph(
            "hello world",
        )]));
        state.selection = DocSelection::range(DocPosition::new(0, 0), DocPosition::new(0, 5));
        state.perform(Action::Copy);
        assert!(state.internal_clipboard.is_some());
        let ic = state.internal_clipboard.as_ref().expect("clipboard");
        assert_eq!(ic.plain_text, "hello");
        assert!(ic.slice.open_start);
        assert!(ic.slice.open_end);
    }

    #[test]
    fn copy_paste_plain_text_within_single_block() {
        let mut state = EditorState::from_document(Document::from_blocks(vec![Block::paragraph(
            "hello world",
        )]));
        // Copy "world"
        state.selection = DocSelection::range(DocPosition::new(0, 6), DocPosition::new(0, 11));
        state.perform(Action::Copy);

        // Move cursor to start and paste
        state.selection = DocSelection::caret(DocPosition::new(0, 0));
        state.perform(Action::Paste("world".into()));

        assert_eq!(
            state
                .document
                .block(0)
                .map(Block::flattened_text)
                .as_deref(),
            Some("worldhello world"),
        );
    }

    fn block_texts(state: &EditorState) -> Vec<String> {
        (0..state.document.block_count())
            .filter_map(|index| state.document.block(index).map(Block::flattened_text))
            .collect()
    }

    #[test]
    fn insert_html_puts_one_paragraph_inline_at_the_caret() {
        let mut state =
            EditorState::from_document(Document::from_blocks(vec![Block::paragraph("Hi !")]));
        state.selection = DocSelection::caret(DocPosition::new(0, 3));
        state.insert_html("<p><b>Ana</b></p>");

        assert_eq!(block_texts(&state), vec!["Hi Ana!".to_string()]);
        state.perform(Action::Undo);
        assert_eq!(block_texts(&state), vec!["Hi !".to_string()]);
    }

    #[test]
    fn insert_html_splits_the_caret_block_around_paragraphs() {
        let mut state =
            EditorState::from_document(Document::from_blocks(vec![Block::paragraph("AB")]));
        state.selection = DocSelection::caret(DocPosition::new(0, 1));
        state.insert_html("<p>one</p><p>two</p>");

        assert_eq!(
            block_texts(&state),
            vec![
                "A".to_string(),
                "one".to_string(),
                "two".to_string(),
                "B".to_string()
            ]
        );
    }

    #[test]
    fn insert_html_fills_an_empty_line_without_extra_blocks() {
        let mut state = EditorState::new();
        state.insert_html("<p>one</p><p>two</p>");

        assert_eq!(
            block_texts(&state),
            vec!["one".to_string(), "two".to_string()]
        );
    }

    #[test]
    fn insert_html_keeps_a_list_whole() {
        let mut state =
            EditorState::from_document(Document::from_blocks(vec![Block::paragraph("Items:")]));
        state.selection = DocSelection::caret(DocPosition::new(0, 6));
        state.insert_html("<ul><li>a</li><li>b</li></ul>");

        assert_eq!(
            block_texts(&state),
            vec![
                "Items:".to_string(),
                "a".to_string(),
                "b".to_string(),
                String::new()
            ]
        );
        assert!(matches!(
            state.document.block(1),
            Some(Block::ListItem { .. })
        ));
    }

    #[test]
    fn insert_html_replaces_the_selection() {
        let mut state = EditorState::from_document(Document::from_blocks(vec![Block::paragraph(
            "Hello world",
        )]));
        state.selection = DocSelection::range(DocPosition::new(0, 6), DocPosition::new(0, 11));
        state.insert_html("<p>team</p>");

        assert_eq!(block_texts(&state), vec!["Hello team".to_string()]);
    }

    #[test]
    fn external_plain_text_paste_splits_newlines_into_blocks() {
        let mut state = EditorState::new();

        state.perform(Action::Paste("alpha\nbeta".into()));

        assert_eq!(state.document.block_count(), 2);
        assert_eq!(
            state
                .document
                .block(0)
                .map(Block::flattened_text)
                .as_deref(),
            Some("alpha"),
        );
        assert_eq!(
            state
                .document
                .block(1)
                .map(Block::flattened_text)
                .as_deref(),
            Some("beta"),
        );
    }

    #[test]
    fn copy_paste_whole_heading_preserves_heading_type() {
        let mut state = EditorState::from_document(Document::from_blocks(vec![Block::Heading {
            attrs: Default::default(),
            level: HeadingLevel::H2,
            runs: vec![StyledRun::plain("Title")],
        }]));
        state.selection = DocSelection::range(DocPosition::new(0, 0), DocPosition::new(0, 5));
        state.perform(Action::Copy);
        state.selection = DocSelection::caret(DocPosition::new(0, 5));

        state.perform(Action::Paste("Title".into()));

        assert!(matches!(
            state.document.block(1),
            Some(Block::Heading {
                attrs: _,
                level: HeadingLevel::H2,
                ..
            })
        ));
    }

    #[test]
    fn select_all_delete_removes_single_atom() {
        let mut state = EditorState::from_document(Document::from_blocks(vec![Block::Image {
            src: "cid:1".into(),
            alt: "logo".into(),
            width: None,
            height: None,
        }]));

        state.perform(Action::SelectAll);
        assert!(!state.selection.is_collapsed());
        state.perform(Action::Edit(EditAction::DeleteSelection));

        assert_eq!(state.document.block_count(), 1);
        assert_eq!(state.document.block(0), Some(&Block::empty_paragraph()));
    }

    fn image_action(src: &str) -> EditAction {
        EditAction::InsertImage {
            src: src.into(),
            alt: String::new(),
            width: Some(120),
            height: Some(40),
        }
    }

    fn image_sizes(state: &EditorState) -> Vec<(String, Option<u32>, Option<u32>)> {
        state
            .document
            .blocks
            .iter()
            .filter_map(|block| match block.as_ref() {
                Block::Image {
                    src, width, height, ..
                } => Some((src.clone(), *width, *height)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn inserting_an_image_puts_it_under_the_caret_block_and_undoes_at_once() {
        let mut state = EditorState::from_document(Document::from_blocks(vec![
            Block::paragraph("first"),
            Block::paragraph("second"),
        ]));
        state.set_selection(DocSelection::caret(DocPosition::new(0, 2)));

        state.perform(Action::Edit(image_action("cid:logo")));

        assert_eq!(block_texts(&state), ["first", "", "second"]);
        assert!(matches!(state.document.block(1), Some(Block::Image { .. })));
        // The caret waits on the line under the image.
        assert_eq!(state.selection, DocSelection::caret(DocPosition::new(2, 0)));

        state.perform(Action::Undo);
        assert_eq!(block_texts(&state), ["first", "second"]);
    }

    #[test]
    fn an_image_inserted_last_is_followed_by_a_line_to_type_on() {
        let mut state =
            EditorState::from_document(Document::from_blocks(vec![Block::paragraph("only")]));
        state.set_selection(DocSelection::caret(DocPosition::new(0, 4)));

        state.perform(Action::Edit(image_action("cid:logo")));

        assert_eq!(state.document.block_count(), 3);
        assert_eq!(state.document.block(2), Some(&Block::empty_paragraph()));
        assert_eq!(state.selection, DocSelection::caret(DocPosition::new(2, 0)));
    }

    #[test]
    fn clicking_an_image_selects_it_and_an_insert_then_replaces_it() {
        let mut state = EditorState::from_document(Document::from_blocks(vec![
            Block::paragraph("above"),
            Block::Image {
                src: "cid:old".into(),
                alt: String::new(),
                width: None,
                height: None,
            },
        ]));

        // A paragraph is not an image: nothing is selected.
        state.perform(Action::SelectImage(0));
        assert_eq!(state.selected_image(), None);

        state.perform(Action::SelectImage(1));
        assert_eq!(state.selected_image(), Some(1));

        state.perform(Action::Edit(image_action("cid:new")));
        assert_eq!(
            image_sizes(&state),
            [("cid:new".to_owned(), Some(120), Some(40))]
        );
        assert_eq!(state.document.block_count(), 2);
        assert_eq!(state.selected_image(), Some(1));
    }

    #[test]
    fn resizing_an_image_sets_its_size_keeps_it_selected_and_undoes() {
        let mut state = EditorState::from_document(Document::from_blocks(vec![Block::Image {
            src: "cid:logo".into(),
            alt: "logo".into(),
            width: None,
            height: None,
        }]));
        state.perform(Action::SelectImage(0));

        state.perform(Action::Edit(EditAction::ResizeImage {
            block_index: 0,
            width: 300,
            height: 150,
        }));
        assert_eq!(
            image_sizes(&state),
            [("cid:logo".to_owned(), Some(300), Some(150))]
        );
        assert_eq!(state.selected_image(), Some(0));

        // The same size again is not an edit: one undo goes back to the start.
        state.perform(Action::Edit(EditAction::ResizeImage {
            block_index: 0,
            width: 300,
            height: 150,
        }));
        state.perform(Action::Undo);
        assert_eq!(image_sizes(&state), [("cid:logo".to_owned(), None, None)]);
    }

    #[test]
    fn resizing_a_block_that_is_not_an_image_changes_nothing() {
        let mut state =
            EditorState::from_document(Document::from_blocks(vec![Block::paragraph("text")]));
        state.perform(Action::Edit(EditAction::ResizeImage {
            block_index: 0,
            width: 300,
            height: 150,
        }));
        state.perform(Action::Edit(EditAction::ResizeImage {
            block_index: 7,
            width: 300,
            height: 150,
        }));
        assert_eq!(block_texts(&state), ["text"]);
    }

    const TWO_CELLS: &str = "<p>above</p><table><tr>\
        <td><p style=\"margin:0\">one</p></td>\
        <td><p style=\"margin:0\">two</p></td>\
        </tr></table>";

    fn step(block_index: usize, row: usize, column: usize) -> CellStep {
        CellStep {
            block_index,
            row,
            column,
        }
    }

    #[test]
    fn typing_in_a_cell_edits_that_cell_and_is_undone_there() {
        let mut state = EditorState::from_html(TWO_CELLS);
        state.perform(Action::EnterCell(vec![step(1, 0, 1)]));
        state.perform(Action::Click(DocPosition::new(0, 3)));
        state.perform(Action::Edit(EditAction::InsertText("!".into())));

        let edited = TWO_CELLS.replace("two", "two!");
        assert_eq!(state.to_html(), edited);
        assert_eq!(state.scope(), [step(1, 0, 1)]);
        assert_eq!(state.selection, DocSelection::caret(DocPosition::new(0, 4)));
        assert_eq!(state.active_document().flattened_text(), "two!");

        // Undone from the document, the edit is undone in its cell and the
        // caret goes back there.
        state.perform(Action::EnterCell(Vec::new()));
        assert!(state.scope().is_empty());
        state.perform(Action::Undo);
        assert_eq!(state.to_html(), TWO_CELLS);
        assert_eq!(state.scope(), [step(1, 0, 1)]);

        state.perform(Action::Redo);
        assert_eq!(state.to_html(), edited);
    }

    #[test]
    fn enter_splits_a_paragraph_inside_its_cell_only() {
        let mut state = EditorState::from_html(TWO_CELLS);
        state.perform(Action::EnterCell(vec![step(1, 0, 0)]));
        state.perform(Action::Click(DocPosition::new(0, 1)));
        state.perform(Action::Edit(EditAction::SplitBlock));

        assert_eq!(state.document.block_count(), 2);
        assert_eq!(
            state.to_html(),
            TWO_CELLS.replace(
                "<p style=\"margin:0\">one</p>",
                "<p style=\"margin:0\">o</p><p style=\"margin:0\">ne</p>"
            )
        );
        assert_eq!(state.selection, DocSelection::caret(DocPosition::new(1, 0)));
    }

    #[test]
    fn a_path_that_leads_to_no_cell_is_ignored() {
        let mut state = EditorState::from_html(TWO_CELLS);
        state.perform(Action::EnterCell(vec![step(0, 0, 0)]));
        assert!(state.scope().is_empty());
        state.perform(Action::EnterCell(vec![step(1, 0, 7)]));
        assert!(state.scope().is_empty());
    }

    #[test]
    fn tab_walks_the_cells_and_adds_a_row_after_the_last() {
        let mut state = EditorState::from_html(TWO_CELLS);
        state.perform(Action::EnterCell(vec![step(1, 0, 0)]));

        state.perform(Action::MoveCell { forward: true });
        assert_eq!(state.scope(), [step(1, 0, 1)]);
        assert_eq!(
            state.selection,
            DocSelection::range(DocPosition::zero(), DocPosition::new(0, 3))
        );

        state.perform(Action::MoveCell { forward: true });
        assert_eq!(state.scope(), [step(1, 1, 0)]);
        assert_eq!(
            state.to_html(),
            TWO_CELLS.replace("</tr>", "</tr><tr><td></td><td></td></tr>")
        );

        state.perform(Action::MoveCell { forward: false });
        assert_eq!(state.scope(), [step(1, 0, 1)]);

        // The added row is one undo step, made around the table.
        state.perform(Action::Undo);
        assert_eq!(state.to_html(), TWO_CELLS);
        assert!(state.scope().is_empty());
    }

    #[test]
    fn rows_and_columns_are_added_and_removed_from_a_cell() {
        let mut state = EditorState::from_html(TWO_CELLS);
        state.perform(Action::EnterCell(vec![step(1, 0, 0)]));

        state.perform(Action::Edit(EditAction::Table(
            TableChange::InsertColumnRight,
        )));
        assert_eq!(state.scope(), [step(1, 0, 1)]);
        assert_eq!(
            state.to_html(),
            TWO_CELLS.replace("one</p></td>", "one</p></td><td></td>")
        );

        state.perform(Action::Edit(EditAction::Table(TableChange::DeleteColumn)));
        assert_eq!(state.to_html(), TWO_CELLS);
        assert_eq!(state.scope(), [step(1, 0, 1)]);

        // Removing its only row removes the table.
        state.perform(Action::Edit(EditAction::Table(TableChange::DeleteRow)));
        assert_eq!(state.to_html(), "<p>above</p>");
        assert!(state.scope().is_empty());

        state.perform(Action::Undo);
        assert_eq!(state.to_html(), TWO_CELLS);
    }

    #[test]
    fn a_table_alone_in_the_document_leaves_a_line_when_removed() {
        let mut state = EditorState::from_html("<table><tr><td>only</td></tr></table>");
        state.perform(Action::EnterCell(vec![step(0, 0, 0)]));
        state.perform(Action::Edit(EditAction::Table(TableChange::DeleteTable)));
        assert_eq!(state.document.block_count(), 1);
        assert_eq!(state.document.block(0), Some(&Block::empty_paragraph()));
        assert!(state.scope().is_empty());
    }

    #[test]
    fn inserting_a_table_enters_its_first_cell_and_escape_selects_it() {
        let mut state = EditorState::from_html("<p>text</p>");
        state.perform(Action::Edit(EditAction::InsertTable {
            rows: 2,
            columns: 2,
        }));
        assert_eq!(state.scope(), [step(1, 0, 0)]);
        // A line follows the table, to go on typing under it.
        assert_eq!(state.document.block_count(), 3);

        state.perform(Action::Edit(EditAction::InsertText("a".into())));
        let Some(Block::Table(table)) = state.document.block(1) else {
            panic!("a table was inserted");
        };
        assert_eq!((table.rows.len(), table.rows[0].cells.len()), (2, 2));
        assert_eq!(table.rows[0].cells[0].blocks[0].flattened_text(), "a");

        state.perform(Action::LeaveCell);
        assert!(state.scope().is_empty());
        assert_eq!(
            state.selection,
            DocSelection::range(DocPosition::new(1, 0), DocPosition::new(1, 1))
        );
        state.perform(Action::Edit(EditAction::DeleteBackward));
        assert!(
            !state
                .document
                .blocks
                .iter()
                .any(|block| matches!(block.as_ref(), Block::Table(_)))
        );
    }

    #[test]
    fn a_cell_of_a_nested_table_is_reached_through_two_steps() {
        let html = "<table><tr><td><table><tr>\
            <td><p style=\"margin:0\">deep</p></td>\
            </tr></table></td></tr></table>";
        let mut state = EditorState::from_html(html);
        state.perform(Action::EnterCell(vec![step(0, 0, 0), step(0, 0, 0)]));
        state.perform(Action::Click(DocPosition::new(0, 4)));
        state.perform(Action::Edit(EditAction::InsertText("er".into())));
        assert_eq!(state.to_html(), html.replace("deep", "deeper"));

        state.perform(Action::Undo);
        assert_eq!(state.to_html(), html);
        assert_eq!(state.scope(), [step(0, 0, 0), step(0, 0, 0)]);
    }

    #[test]
    fn moving_the_caret_in_a_cell_leaves_the_table_untouched() {
        let mut state = EditorState::from_html(TWO_CELLS);
        let Some(Block::Table(before)) = state.document.block(1).cloned() else {
            panic!("the second block is a table");
        };
        state.perform(Action::EnterCell(vec![step(1, 0, 0)]));
        state.perform(Action::Click(DocPosition::new(0, 2)));
        state.perform(Action::Move(MoveAction::Left));
        state.perform(Action::SelectAll);
        let Some(Block::Table(after)) = state.document.block(1) else {
            panic!("the second block is a table");
        };
        // The same shared table: nothing was rebuilt, so the widget keeps
        // the layout it holds for it.
        assert!(std::sync::Arc::ptr_eq(&before, after));
    }

    #[test]
    fn typing_beside_an_image_in_a_line_takes_neither_the_image_nor_its_link() {
        let image =
            r#"<a href="https://example.com"><img src="cid:icon" width="12" height="12"></a>"#;
        let mut state = EditorState::from_html(&format!("<p>a{image}</p>"));

        state.set_selection(DocSelection::caret(DocPosition::new(0, 2)));
        state.perform(Action::Edit(EditAction::InsertText("b".into())));
        assert_eq!(state.to_html(), format!("<p>a{image}b</p>"));

        state.set_selection(DocSelection::caret(DocPosition::new(0, 1)));
        state.perform(Action::Edit(EditAction::InsertText("c".into())));
        assert_eq!(state.to_html(), format!("<p>ac{image}b</p>"));
    }

    #[test]
    fn two_images_side_by_side_stay_two_and_clearing_the_formatting_keeps_them() {
        let image = r#"<img src="cid:icon" width="12" height="12">"#;
        let html = format!("<p>{image}{image}x</p>");
        let mut state = EditorState::from_html(&html);

        state.perform(Action::SelectAll);
        state.perform(Action::Edit(EditAction::ClearFormatting));
        assert_eq!(state.to_html(), html);

        // One backspace removes one image.
        state.set_selection(DocSelection::caret(DocPosition::new(0, 1)));
        state.perform(Action::Edit(EditAction::DeleteBackward));
        assert_eq!(state.to_html(), format!("<p>{image}x</p>"));
    }

    #[test]
    fn a_selected_image_is_removed_by_backspace() {
        let mut state = EditorState::from_document(Document::from_blocks(vec![
            Block::paragraph("above"),
            Block::Image {
                src: "cid:logo".into(),
                alt: String::new(),
                width: None,
                height: None,
            },
            Block::paragraph("below"),
        ]));
        state.perform(Action::SelectImage(1));
        state.perform(Action::Edit(EditAction::DeleteBackward));
        assert!(image_sizes(&state).is_empty());
    }

    #[test]
    fn copy_paste_preserves_bold_formatting() {
        let mut state = EditorState::from_document(Document::from_blocks(vec![Block::Paragraph {
            attrs: Default::default(),
            runs: vec![
                StyledRun::plain("hello "),
                StyledRun::styled("bold", InlineStyle::BOLD),
                StyledRun::plain(" text"),
            ],
        }]));
        // Copy "bold" (offsets 6..10)
        state.selection = DocSelection::range(DocPosition::new(0, 6), DocPosition::new(0, 10));
        state.perform(Action::Copy);

        // Move cursor to end and paste
        state.selection = DocSelection::caret(DocPosition::new(0, 15));
        state.perform(Action::Paste("bold".into()));

        // The pasted "bold" at the end should be bold.
        let runs = state.document.block(0).and_then(Block::runs).expect("runs");
        let total_text: String = runs.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(total_text, "hello bold textbold");

        // Find the last "bold" - it should have BOLD style.
        let mut pos = 0;
        let mut found_pasted_bold = false;
        for run in runs {
            let rlen = run.char_len();
            let rend = pos + rlen;
            // The pasted text starts at offset 15.
            if pos >= 15 && rlen > 0 {
                assert!(
                    run.style.contains(InlineStyle::BOLD),
                    "pasted run '{}' at [{pos}..{rend}) should be bold",
                    run.text,
                );
                found_pasted_bold = true;
            }
            pos = rend;
        }
        assert!(found_pasted_bold, "should have found the pasted bold run");
    }

    #[test]
    fn copy_paste_cross_block() {
        let mut state = EditorState::from_document(Document::from_blocks(vec![
            Block::paragraph("first"),
            Block::paragraph("second"),
            Block::paragraph("third"),
        ]));

        // Copy "first\nsecond" (blocks 0 and 1 entirely)
        state.selection = DocSelection::range(DocPosition::new(0, 0), DocPosition::new(1, 6));
        state.perform(Action::Copy);

        // Paste at end of "third"
        state.selection = DocSelection::caret(DocPosition::new(2, 5));
        state.perform(Action::Paste("first\nsecond".into()));

        // Should now have: "first", "second", "thirdfirst", "second"
        assert_eq!(state.document.block_count(), 4);
        assert_eq!(
            state
                .document
                .block(2)
                .map(Block::flattened_text)
                .as_deref(),
            Some("thirdfirst"),
        );
        assert_eq!(
            state
                .document
                .block(3)
                .map(Block::flattened_text)
                .as_deref(),
            Some("second"),
        );
    }

    #[test]
    fn cut_captures_and_deletes() {
        let mut state = EditorState::from_document(Document::from_blocks(vec![Block::paragraph(
            "hello world",
        )]));
        state.selection = DocSelection::range(DocPosition::new(0, 5), DocPosition::new(0, 11));
        state.perform(Action::Cut);

        // Text should be deleted.
        assert_eq!(
            state
                .document
                .block(0)
                .map(Block::flattened_text)
                .as_deref(),
            Some("hello"),
        );

        // Internal clipboard should have the cut content.
        assert!(state.internal_clipboard.is_some());
        let ic = state.internal_clipboard.as_ref().expect("clipboard");
        assert_eq!(ic.plain_text, " world");
    }

    #[test]
    fn paste_external_text_when_clipboard_differs() {
        let mut state =
            EditorState::from_document(Document::from_blocks(vec![Block::paragraph("hello")]));
        // Copy "hello"
        state.selection = DocSelection::range(DocPosition::new(0, 0), DocPosition::new(0, 5));
        state.perform(Action::Copy);

        // Now paste something different from the system clipboard
        // (simulating the user copying from another app).
        state.selection = DocSelection::caret(DocPosition::new(0, 5));
        state.perform(Action::Paste("external".into()));

        assert_eq!(
            state
                .document
                .block(0)
                .map(Block::flattened_text)
                .as_deref(),
            Some("helloexternal"),
        );
    }

    #[test]
    fn paste_replaces_selection() {
        let mut state = EditorState::from_document(Document::from_blocks(vec![Block::paragraph(
            "hello world",
        )]));
        // Copy "hello"
        state.selection = DocSelection::range(DocPosition::new(0, 0), DocPosition::new(0, 5));
        state.perform(Action::Copy);

        // Select " world" and paste "hello" over it.
        state.selection = DocSelection::range(DocPosition::new(0, 5), DocPosition::new(0, 11));
        state.perform(Action::Paste("hello".into()));

        assert_eq!(
            state
                .document
                .block(0)
                .map(Block::flattened_text)
                .as_deref(),
            Some("hellohello"),
        );
    }

    #[test]
    fn copy_paste_preserves_multi_block_structure_at_cursor_mid_block() {
        let mut state = EditorState::from_document(Document::from_blocks(vec![
            Block::paragraph("aaa"),
            Block::paragraph("bbb"),
            Block::paragraph("target text"),
        ]));

        // Copy "aaa\nbbb" (two complete blocks)
        state.selection = DocSelection::range(DocPosition::new(0, 0), DocPosition::new(1, 3));
        state.perform(Action::Copy);

        // Paste in the middle of "target text" at offset 6
        state.selection = DocSelection::caret(DocPosition::new(2, 6));
        state.perform(Action::Paste("aaa\nbbb".into()));

        // Expected: "target" + "aaa" content merged, then "bbb" + " text" merged
        // Block 0: "aaa", Block 1: "bbb", Block 2: "targetaaa", Block 3: "bbb text"
        assert!(state.document.block_count() >= 4);
        assert_eq!(
            state
                .document
                .block(2)
                .map(Block::flattened_text)
                .as_deref(),
            Some("targetaaa"),
        );
        assert_eq!(
            state
                .document
                .block(3)
                .map(Block::flattened_text)
                .as_deref(),
            Some("bbb text"),
        );
    }

    #[test]
    fn collapsed_copy_does_not_capture() {
        let mut state =
            EditorState::from_document(Document::from_blocks(vec![Block::paragraph("hello")]));
        state.selection = DocSelection::caret(DocPosition::new(0, 3));
        state.perform(Action::Copy);
        assert!(state.internal_clipboard.is_none());
    }

    // ── Scroll helpers ──────────────────────────────────────

    #[test]
    fn ensure_cursor_visible_no_op_when_in_view() {
        let mut offset = 50.0;
        super::super::ensure_cursor_visible(&mut offset, 60.0, 20.0, 200.0, 500.0);
        assert!((offset - 50.0).abs() < f32::EPSILON);
    }

    #[test]
    fn ensure_cursor_visible_scrolls_up() {
        let mut offset = 100.0;
        // Cursor is at y=80, above viewport start (100).
        super::super::ensure_cursor_visible(&mut offset, 80.0, 20.0, 200.0, 500.0);
        assert!((offset - 80.0).abs() < f32::EPSILON);
    }

    #[test]
    fn ensure_cursor_visible_scrolls_down() {
        let mut offset = 0.0;
        // Cursor at y=250, height=20, viewport=200. Bottom = 270 > 200.
        super::super::ensure_cursor_visible(&mut offset, 250.0, 20.0, 200.0, 500.0);
        // Should scroll so cursor bottom is at viewport bottom: 270 - 200 = 70.
        assert!((offset - 70.0).abs() < f32::EPSILON);
    }

    #[test]
    fn ensure_cursor_visible_clamps_to_zero() {
        let mut offset = 50.0;
        // Cursor at y=0 - should scroll to 0.
        super::super::ensure_cursor_visible(&mut offset, 0.0, 20.0, 200.0, 500.0);
        assert!(offset.abs() < f32::EPSILON);
    }

    #[test]
    fn ensure_cursor_visible_clamps_to_max() {
        let mut offset = 0.0;
        // Cursor at y=490, total=500, viewport=200. Max scroll = 300.
        // Needed: 490 + 20 - 200 = 310, but max = 300.
        super::super::ensure_cursor_visible(&mut offset, 490.0, 20.0, 200.0, 500.0);
        assert!((offset - 300.0).abs() < f32::EPSILON);
    }

    #[test]
    fn ensure_cursor_visible_no_scroll_when_content_fits() {
        let mut offset = 0.0;
        // Total content (100) fits within viewport (200) - max_scroll = 0.
        super::super::ensure_cursor_visible(&mut offset, 50.0, 20.0, 200.0, 100.0);
        assert!(offset.abs() < f32::EPSILON);
    }

    // ── Double-click / triple-click ──────────────────────

    #[test]
    fn double_click_selects_word() {
        let mut state = EditorState::from_document(Document::from_blocks(vec![Block::paragraph(
            "hello world",
        )]));
        state.perform(Action::DoubleClick(DocPosition::new(0, 3)));
        assert_eq!(state.selection.start(), DocPosition::new(0, 0));
        assert_eq!(state.selection.end(), DocPosition::new(0, 5));
    }

    #[test]
    fn double_click_selects_second_word() {
        let mut state = EditorState::from_document(Document::from_blocks(vec![Block::paragraph(
            "hello world",
        )]));
        state.perform(Action::DoubleClick(DocPosition::new(0, 8)));
        assert_eq!(state.selection.start(), DocPosition::new(0, 6));
        assert_eq!(state.selection.end(), DocPosition::new(0, 11));
    }

    #[test]
    fn triple_click_selects_block() {
        let mut state = EditorState::from_document(Document::from_blocks(vec![Block::paragraph(
            "hello world",
        )]));
        state.perform(Action::TripleClick(DocPosition::new(0, 3)));
        assert_eq!(state.selection.start(), DocPosition::new(0, 0));
        assert_eq!(state.selection.end(), DocPosition::new(0, 11));
    }

    #[test]
    fn triple_click_second_block() {
        let mut state = EditorState::from_document(Document::from_blocks(vec![
            Block::paragraph("first"),
            Block::paragraph("second block"),
        ]));
        state.perform(Action::TripleClick(DocPosition::new(1, 4)));
        assert_eq!(state.selection.start(), DocPosition::new(1, 0));
        assert_eq!(state.selection.end(), DocPosition::new(1, 12));
    }

    #[test]
    fn double_click_clears_drag() {
        let mut state = EditorState::from_document(Document::from_blocks(vec![Block::paragraph(
            "hello world",
        )]));
        state.perform(Action::DoubleClick(DocPosition::new(0, 3)));
        assert!(state.drag.is_none());
    }
}

#[cfg(test)]
mod compose_format_tests {
    use super::*;
    #[test]
    fn nested_baselines_keep_the_innermost_style() {
        let mut editor = EditorState::from_html("<p><sup><sub>2</sub></sup></p>");
        editor.perform(Action::SelectAll);
        assert_eq!(editor.current_style(), InlineStyle::SUBSCRIPT);
        assert!(editor.to_html().contains("<sub>2</sub>"));
    }

    #[test]
    fn baseline_changes_are_exclusive_and_undoable() {
        let mut editor = EditorState::from_html("<p>2</p>");
        editor.perform(Action::SelectAll);
        for (style, expected) in [
            (InlineStyle::SUPERSCRIPT, "<sup>2</sup>"),
            (InlineStyle::SUBSCRIPT, "<sub>2</sub>"),
        ] {
            editor.perform(Action::Edit(EditAction::ToggleInlineStyle(style)));
            let html = editor.to_html();
            assert!(html.contains(expected), "{html}");
            let mut loaded = EditorState::from_html(&html);
            loaded.perform(Action::SelectAll);
            assert_eq!(loaded.current_style(), style);
        }
        editor.perform(Action::Undo);
        assert!(editor.to_html().contains("<sup>2</sup>"));
        editor.perform(Action::Redo);
        assert!(editor.to_html().contains("<sub>2</sub>"));
    }
    #[test]
    fn a_quoted_paragraph_remains_editable_after_reload() {
        let mut editor = EditorState::from_html("<p>Hello</p>");
        editor.perform(Action::Edit(EditAction::ToggleQuote));
        let html = editor.to_html();
        assert!(html.contains("border-left:"));
        let mut loaded = EditorState::from_html(&html);
        assert!(loaded.current_block_attrs().quoted);
        loaded.perform(Action::Edit(EditAction::InsertText("Hi".into())));
        loaded.perform(Action::Edit(EditAction::ToggleQuote));
        let plain = loaded.to_html();
        assert!(plain.contains("Hi") && !plain.contains("border-left:"));
        assert_eq!(loaded.current_block_attrs().indent_level, 0);
    }
    #[test]
    fn paint_keeps_destination_links_and_can_be_undone() {
        let mut editor = EditorState::from_html(r#"<p><a href="https://example.org">Link</a></p>"#);
        editor.perform(Action::SelectAll);
        let before = editor.to_html();
        editor.perform(Action::Edit(EditAction::Paint(
            InlineStyle::BOLD,
            Default::default(),
        )));
        let html = editor.to_html();
        assert!(html.contains("https://example.org") && html.contains("<strong>Link</strong>"));
        editor.perform(Action::Undo);
        assert_eq!(editor.to_html(), before);
    }
}
