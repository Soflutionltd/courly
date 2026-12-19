//! Window preferences stay unchanged when the right panel borrows space.
use super::layout::*;
use crate::app::DIVIDER_WIDTH;

pub(crate) const PANEL_MIN: f32 = 246.;
pub(crate) const PANEL_MAX: f32 = 720.;
const MIN_COLUMNS: f32 = SIDEBAR_MIN_WIDTH_COMPACT + THREAD_LIST_MIN_WIDTH + READING_PANE_MIN_WIDTH;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Columns {
    pub sidebar: f32,
    pub list: f32,
}

#[derive(Clone, Copy)]
pub(crate) struct MailLayout {
    pub rail: f32,
    pub inset: f32,
    pub available: f32,
    pub panel: f32,
    pub list_reserve: f32,
    closed: Columns,
    open: Columns,
}

#[derive(Clone, Copy)]
pub(crate) struct ReaderLayout {
    pub stable: bool,
    pub compact: bool,
}

impl MailLayout {
    pub fn new(width: f32, azur: bool, sidebar_min: f32, preferred: Columns, panel: f32) -> Self {
        let (rail, inset) = if azur {
            (AZUR_RAIL + SEPARATOR_STROKE, 0.)
        } else {
            (APP_RAIL_WIDTH, PANE_GAP)
        };
        let available = (width.floor() - rail - inset - 2. * DIVIDER_WIDTH).max(0.);
        let maximum = (width * 0.46)
            .min(
                available
                    - sidebar_min
                    - THREAD_LIST_MIN_WIDTH
                    - READING_PANE_MIN_WIDTH
                    - DIVIDER_WIDTH,
            )
            .clamp(PANEL_MIN, PANEL_MAX);
        let panel = panel.clamp(PANEL_MIN, maximum).round() + DIVIDER_WIDTH;
        let fit = |room: f32, preferred_list: f32| {
            let left = room.max(MIN_COLUMNS) - READING_PANE_MIN_WIDTH;
            let sidebar = preferred
                .sidebar
                .round()
                .max(sidebar_min)
                .min((left - THREAD_LIST_MIN_WIDTH).max(0.));
            let list = preferred_list
                .round()
                .max(THREAD_LIST_MIN_WIDTH)
                .min(left - sidebar);
            Columns { sidebar, list }
        };
        let closed = fit(available, preferred.list);
        // Share the panel width with the list, including manually sized
        // lists. Dragging applies the inverse offset to the preference.
        let list_reserve = if azur {
            (panel * AZUR_LIST_RATIO)
                .max(THREAD_LIST_WIDTH - width * AZUR_LIST_RATIO)
                .min(panel)
                .round()
        } else {
            0.
        };
        let open = fit(available - panel, preferred.list - list_reserve);
        Self {
            rail,
            inset,
            available,
            panel,
            list_reserve,
            closed,
            open,
        }
    }

    // Choose a single header arrangement for both ends of a slide.
    pub fn reader(self, stable: bool) -> ReaderLayout {
        ReaderLayout {
            stable,
            compact: self.available - self.panel - self.open.sidebar - self.open.list < 620.,
        }
    }

    pub fn settled(self, open: bool) -> Columns {
        if open { self.open } else { self.closed }
    }

    pub fn needs_scroll(self) -> bool {
        self.available < MIN_COLUMNS + self.panel
    }

    pub fn workspace_width(self, fraction: f32) -> f32 {
        self.available
            .max(MIN_COLUMNS + (self.panel * fraction).round())
            + 2. * DIVIDER_WIDTH
    }

    /// Divide the pixels actually occupied by the panel. Rounding each
    /// divider independently can make the reader grow for one frame.
    pub fn at(self, fraction: f32) -> Columns {
        let occupied = (self.panel * fraction).round();
        let sidebar_loss = self.closed.sidebar - self.open.sidebar;
        let list_loss = self.closed.list - self.open.list;
        let total = sidebar_loss + list_loss;
        if total == 0. {
            return self.closed;
        }
        let usable = (self.available - MIN_COLUMNS).clamp(0., self.panel);
        let taken = (occupied.min(usable) * total / usable).round();
        let folders = (taken * sidebar_loss / total).round();
        Columns {
            sidebar: self.closed.sidebar - folders,
            list: self.closed.list - (taken - folders),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reversing_a_clamped_panel_restores_the_original_columns() {
        let initial = Columns {
            sidebar: 260.,
            list: 468.,
        };
        let layout = MailLayout::new(1190., true, 220., initial, 252.);
        let clamped = Columns {
            sidebar: 260.,
            list: 310.,
        };
        assert_eq!(layout.settled(false), initial);
        assert_eq!(layout.at(1.), clamped);
        assert_eq!(layout.settled(true), clamped);
        assert_eq!(layout.at(0.), initial);
        assert_eq!(layout.settled(false), initial);
        let dragged = MailLayout::new(1190., true, 220., clamped, 252.);
        assert_eq!(dragged.settled(false), clamped);
    }

    #[test]
    fn no_divider_or_reader_reverses_or_jumps_at_any_panel_position() {
        for width in [640., 800., 1024., 1152., 1280., 1440., 1500., 1920., 2560.] {
            for azur in [false, true] {
                for (sidebar, list, panel) in [
                    (248., 468., 252.),
                    (220., 440.01172, 378.10156),
                    (600., 820., 720.),
                ] {
                    let layout =
                        MailLayout::new(width, azur, 220., Columns { sidebar, list }, panel);
                    let mut last = layout.closed;
                    let mut pixel = 0.;
                    while pixel <= layout.panel {
                        let current = layout.at(pixel / layout.panel);
                        let lost = (last.sidebar - current.sidebar) + (last.list - current.list);
                        assert!(current.sidebar <= last.sidebar && current.list <= last.list);
                        assert!(
                            current.sidebar >= SIDEBAR_MIN_WIDTH_COMPACT
                                && current.list >= THREAD_LIST_MIN_WIDTH
                        );
                        assert!(lost <= 1.);
                        assert!(
                            layout.workspace_width(pixel / layout.panel)
                                - 2. * DIVIDER_WIDTH
                                - pixel
                                - current.sidebar
                                - current.list
                                >= READING_PANE_MIN_WIDTH
                        );
                        pixel += 1.;
                        last = current;
                    }
                    assert_eq!(last, layout.open);
                }
            }
        }
    }

    #[test]
    fn manual_widths_share_space_and_drag_continuously_across_the_default() {
        for width in 430..510 {
            let layout = MailLayout::new(
                1920.,
                true,
                220.,
                Columns {
                    sidebar: 220.,
                    list: width as f32,
                },
                378.,
            );
            assert_eq!(layout.open.list, width as f32 - 108.);
            assert_eq!(layout.open.list + layout.list_reserve, layout.closed.list);
        }
    }

    #[test]
    fn resizing_the_window_does_not_switch_at_the_default_list_width() {
        let mut previous = 0.;
        for width in 640..=2400 {
            let layout = MailLayout::new(
                width as f32,
                true,
                220.,
                Columns {
                    sidebar: 220.,
                    list: THREAD_LIST_WIDTH,
                },
                252.,
            );
            if width > 640 {
                assert!((layout.open.list - previous).abs() <= 1.);
            }
            previous = layout.open.list;
        }
    }
}
