//! The parts of the window, laid out as in most editors: a bar along the top, the media on the
//! left, the viewer in the middle, the selected clip's details on the right, and the timeline
//! along the bottom under its tools. In a wide window the panels are docked (see `dock`): each
//! can be taken up by its title bar and dropped beside or in place of another, and the gaps
//! between them dragged to share the room differently. In a narrow window the side panels slide
//! out over the viewer instead, and the gap over the timeline can be dragged; double-clicking it
//! puts it back. Either way a button at each end of the top bar, on the side its panel is on,
//! hides or shows that panel: in a wide window the panels beside it take its room meanwhile.

use std::cell::Cell;

use super::*;
use crate::color_wheel::Ink;
use crate::frame_view::FrameView;
use crate::dock::Part;
use crate::timeline_panel::Bringing;
use crate::number_box::{NumberKey, number_box};
use crate::motion::{Edge, wipe};
use crate::icons::{ICON_BUTTON_WIDTH, ICON_GAP, ICON_SIZE, Icon, glyph, icon, ink};
use cannotcut_timeline::{
    Edge as ClipEdge, Hide, HideWay, Aim, Animator, Clip, Curve, Dip, Ease, Field, GROUPS, MOST_BLUR, Motion, Order, Recipe,
    Shape, Side as From, Slot, Plate, Style, StyleProperty, TextAnimation, TextProperty, Title, TitleFont,
    Unit, presets, text_presets,
};
use cannotcut_timeline::{BAND_NAMES, GRADE_PROPERTIES, GradeProperty, Section};
use iced::widget::{Row, canvas, column, combo_box, pane_grid, row, scrollable, stack, text_editor};
use iced::{Padding, Point, Rectangle, Vector, mouse};

/// The bar along the top of the window.
const TOP_BAR_HEIGHT: f32 = 44.0;
/// Between panels, where the window shows through.
const GUTTER: f32 = 4.0;
/// How wide the side panels start out, and go back to when their divider is double-clicked.
pub(crate) const MEDIA_WIDTH: f32 = 260.0;
pub(crate) const DETAILS_WIDTH: f32 = 300.0;
/// The least a docked panel is made, across or down.
const MIN_PANE: f32 = 120.0;
/// The least of a docked panel's title bar left free beside its tabs, title or tools: where it
/// is taken up by, to move it.
const GRAB_ROOM: f32 = 32.0;
/// The button on a docked panel's title bar that takes it into a window of its own.
const POP_OUT_ICON_SIZE: f32 = 16.0;
const POP_OUT_PADDING: f32 = 4.0;
const POP_OUT_WIDTH: f32 = POP_OUT_ICON_SIZE + 2.0 * POP_OUT_PADDING + 2.0 * BAR_PADDING;
/// The least the timeline leaves the panels above it.
const MIN_UPPER_HEIGHT: f32 = 120.0;
/// The shortest the timeline is dragged to: the ruler and two lanes.
const MIN_TIMELINE_HEIGHT: f32 = RULER_HEIGHT + LANE_GAP + 2.0 * (LANE_HEIGHT + LANE_GAP);
/// How far either side of the gap between two panels the divider in it can be taken hold of.
const DIVIDER_REACH: f32 = 4.0;
/// The line drawn in a divider the pointer is over, or that is being dragged.
const DIVIDER_LINE: f32 = 2.0;
/// Narrower than this, the side panels slide out instead of being docked.
pub(crate) const DOCKED_WIDTH: f32 = 1000.0;
/// The bar of tools above the tracks.
const TOOLS_HEIGHT: f32 = 40.0;
/// The slider that zooms the timeline, at the end of that bar, and all of it with its buttons.
const ZOOM_SLIDER: f32 = 110.0;
const ZOOM_WIDTH: f32 = ZOOM_SLIDER + 2.0 * (POP_OUT_ICON_SIZE + 2.0 * POP_OUT_PADDING) + 8.0 + BAR_PADDING;
/// A timeline narrower than this goes without it, to keep room for the tools.
const ZOOM_ROOM: f32 = 700.0;
/// The ring that marks the middle of a zoom slider, across.
const ZOOM_RING: f32 = 10.0;
/// How far a press of a button beside it zooms.
const ZOOM_STEP: f32 = 0.08;
const VIEWER_TITLE_HEIGHT: f32 = 30.0;
/// The play bar's words and buttons are this much of the size others are.
const TRANSPORT_SCALE: f32 = 0.65;
const TRANSPORT_HEIGHT: f32 = 29.0;
const TRANSPORT_BUTTON: f32 = ICON_BUTTON_WIDTH * TRANSPORT_SCALE;
/// The viewer's title shows only while the panels above the timeline are at least this tall.
const TITLE_ROOM: f32 = 300.0;
const STATUS_HEIGHT: f32 = 20.0;
const TAB_TEXT_SIZE: f32 = 13.0;
const TAB_HEIGHT: f32 = 36.0;
/// Tabs with an icon over their name.
const ICON_TAB_HEIGHT: f32 = 52.0;
const ICON_TAB_TEXT_SIZE: f32 = 12.0;
const ICON_TAB_ICON_SIZE: f32 = 20.0;
const ICON_TAB_PADDING: [f32; 2] = [4.0, 6.0];
const ICON_TAB_SPACING: f32 = 2.0;
/// The icon by each entry in the media list.
const ENTRY_ICON_SIZE: f32 = 20.0;
const PANEL_PADDING: f32 = 12.0;
const BAR_PADDING: f32 = 8.0;
pub(crate) const DETAIL_TEXT_SIZE: f32 = 13.0;
const DETAIL_LABEL_WIDTH: f32 = 84.0;
const SECTION_TEXT_SIZE: f32 = 15.0;
/// Room left beside a slid-out panel, to tap away from it.
const DRAWER_MARGIN: f32 = 48.0;
/// How dark the window goes behind a slid-out panel.
const DRAWER_DIM: f32 = 0.3;
/// How far below its place a dialog starts as it rises.
const DIALOG_RISE: f32 = 16.0;
const MENU_LABEL: &str = "Menu";

/// A divider between panels in a narrow window; docked panels have the dock's own.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Divider {
    /// Between the viewer and the timeline.
    Timeline,
}

/// A panel at the side of the viewer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Side {
    Media,
    Details,
}

impl Side {
    pub(crate) fn part(self) -> Part {
        match self {
            Self::Media => Part::Media,
            Self::Details => Part::Details,
        }
    }
}

/// What the media panel shows.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum MediaTab {
    #[default]
    Media,
    Text,
    Shapes,
    Transitions,
    Effects,
}

impl MediaTab {
    const ALL: [MediaTab; 5] = [Self::Media, Self::Text, Self::Shapes, Self::Transitions, Self::Effects];

    fn name(self) -> &'static str {
        match self {
            Self::Media => "Media",
            Self::Text => "Text",
            Self::Shapes => "Shapes",
            Self::Transitions => "Transitions",
            Self::Effects => "Effects",
        }
    }

    fn icon(self) -> Icon {
        match self {
            Self::Media => Icon::MediaFile,
            Self::Text => Icon::Text,
            Self::Shapes => Icon::Shape,
            Self::Transitions => Icon::Transitions,
            Self::Effects => Icon::Effects,
        }
    }
}

/// What the details panel shows of the selected clip.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum DetailsTab {
    /// What it is: its file, words, place in the frame and way in.
    #[default]
    Clip,
    Colour,
    Style,
    Audio,
    Speed,
    /// The film's subtitles, whatever clip is selected; there while it has some.
    Subtitles,
}

impl DetailsTab {
    /// Those of a clip.
    const ALL: [DetailsTab; 5] = [Self::Clip, Self::Colour, Self::Style, Self::Audio, Self::Speed];

    fn name(self) -> &'static str {
        match self {
            Self::Clip => "Clip",
            Self::Colour => "Colour",
            Self::Style => "Style",
            Self::Audio => "Audio",
            Self::Speed => "Speed",
            Self::Subtitles => "Subtitles",
        }
    }
}

/// How tall the parts of the window are, for a window of a given size.
struct Heights {
    timeline: f32,
    /// The timeline with its tools.
    lower: f32,
    /// The panels above it.
    upper: f32,
}

/// The tallest the timeline is in a window `window_height` tall.
fn most_timeline(window_height: f32) -> f32 {
    let fixed = TOP_BAR_HEIGHT + TOOLS_HEIGHT + STATUS_HEIGHT + 3.0 * GUTTER;
    (window_height - fixed - MIN_UPPER_HEIGHT).max(MIN_TIMELINE_HEIGHT)
}

/// The panels under the top bar, and where the tools' menu opens.
struct Middle<'a> {
    panels: Element<'a, Message>,
    tools_menu: Vec<(String, Option<Message>)>,
    /// Puts the tools' menu in place in a layer over the window, from its top or its bottom.
    tools_menu_place: Padding,
    tools_menu_from_bottom: bool,
    /// Layers over the page: the divider of a narrow window.
    dividers: Vec<Element<'a, Message>>,
}

/// `element` with its top left corner at `left`, `top` in a layer over the window.
fn placed<'a>(element: Element<'a, Message>, left: f32, top: f32) -> Element<'a, Message> {
    container(element)
        .padding(iced::Padding {
            top,
            left,
            ..iced::Padding::ZERO
        })
        .width(Fill)
        .height(Fill)
        .into()
}

impl App {
    /// In a narrow window, the timeline takes the share of the window it was dragged to, or
    /// else as its tracks want; either way it leaves the viewer above it some room.
    fn heights(&self, window: Size) -> Heights {
        let wanted = self.timeline_share.map_or_else(
            || self.panel_height(window.height),
            |share| share * window.height,
        );
        let timeline = wanted.clamp(MIN_TIMELINE_HEIGHT, most_timeline(window.height));
        let lower = TOOLS_HEIGHT + timeline;
        let upper = window.height - TOP_BAR_HEIGHT - lower - STATUS_HEIGHT - 3.0 * GUTTER;
        Heights {
            timeline,
            lower,
            upper,
        }
    }

    /// `divider` dragged to `at` in a window of size `window`: the panels either side take
    /// their new sizes, as far as they can.
    pub(super) fn divider_dragged(&mut self, divider: Divider, at: Point, window: Size) {
        // The pointer is in the middle of the gap.
        match divider {
            Divider::Timeline => {
                let bottom = window.height - STATUS_HEIGHT - GUTTER;
                let timeline = bottom - (at.y + GUTTER / 2.0) - TOOLS_HEIGHT;
                let timeline = timeline.clamp(MIN_TIMELINE_HEIGHT, most_timeline(window.height));
                self.timeline_share = Some(timeline / window.height);
            }
        }
    }

    /// A divider that can be dragged, `width` by `height`: a line shows in it while the
    /// pointer is over it, in the accent colour while it is being dragged.
    fn divider(&self, which: Divider, width: f32, height: f32) -> Element<'_, Message> {
        let color = if self.dividing == Some(which) {
            theme::accent()
        } else if self.dividing.is_none() && self.divider_hover == Some(which) {
            theme::DIVIDER_HOVER
        } else {
            Color::TRANSPARENT
        };
        let line = space().width(Fill).height(DIVIDER_LINE);
        let line = container(line).style(move |_| container::background(color));
        mouse_area(center(line).width(width).height(height))
            .interaction(mouse::Interaction::ResizingVertically)
            .on_press(Message::DividerPressed(which))
            // Here too, for a tap too quick for the listening that starts with the press.
            .on_release(Message::DividerReleased)
            .on_double_click(Message::DividerReset(which))
            .on_enter(Message::DividerHovered(Some(which)))
            .on_exit(Message::DividerHovered(None))
            .into()
    }

    /// The divider over the gap above the timeline of a narrow window, a layer of its own; a
    /// little wider than the gap, so that it is easier to take hold of.
    fn dividers(&self, window: Size, upper: f32) -> Vec<Element<'_, Message>> {
        let grip = GUTTER + 2.0 * DIVIDER_REACH;
        let upper_top = TOP_BAR_HEIGHT + GUTTER;
        let mut layers = Vec::new();
        let across = self.divider(Divider::Timeline, window.width - 2.0 * GUTTER, grip);
        layers.push(placed(across, GUTTER, upper_top + upper - DIVIDER_REACH));
        if self.dividing.is_some() {
            // Over everything while dragging, so the pointer keeps its look wherever it goes
            // and nothing else answers it meanwhile.
            let look = mouse::Interaction::ResizingVertically;
            layers.push(mouse_area(space().width(Fill).height(Fill)).interaction(look).into());
        }
        layers
    }

    /// Everything, laid out for a window of this size in logical pixels.
    pub(super) fn layout(&self, window: Size) -> Element<'_, Message> {
        let building = std::time::Instant::now();
        let docked = window.width >= DOCKED_WIDTH;
        let room = window.width - 2.0 * GUTTER;
        let top = self.top_bar(room - 2.0 * BAR_PADDING - WINDOW_CONTROLS_WIDTH, docked);
        let main = self.main_window;
        let maximized = self.maximized.contains(&main);
        let controls = window_controls(main, maximized, Message::CloseRequested(main));
        let top = row![top.row, controls]
            .spacing(ROW_SPACING)
            .align_y(Center);
        let top = container(top)
            .padding([0.0, BAR_PADDING])
            .height(TOP_BAR_HEIGHT)
            .center_y(TOP_BAR_HEIGHT);
        // The window's title bar: taken up by wherever no button is, to move the window.
        let top = mouse_area(top)
            .on_press(Message::BarPressed(main))
            .on_release(Message::BarReleased)
            .on_double_click(Message::WindowMaximized(main))
            .on_move(move |at| Message::BarPointer(main, at));
        let Middle {
            panels,
            tools_menu,
            tools_menu_place,
            tools_menu_from_bottom,
            dividers,
        } = if docked {
            self.docked(window)
        } else {
            self.stacked(window)
        };
        let page = column![top, panels, self.status_line()].spacing(GUTTER);
        let page = container(page)
            .width(Fill)
            .height(Fill)
            .style(theme::window);
        let mut layers: Vec<Element<'_, Message>> = vec![page.into()];
        layers.extend(dividers);

        // A side panel slid out over the viewer, or sliding out or back; tapping beside it
        // puts it away.
        let now = std::time::Instant::now();
        let out = self.drawer_out.value(now);
        let drawer = self.drawer_shown.filter(|side| !docked && !self.is_away(side.part()));
        if let Some(side) = drawer.filter(|_| out > 0.0) {
            let heights = self.heights(window);
            let most = window.width - DRAWER_MARGIN;
            let (panel, width) = match side {
                Side::Media => {
                    let width = self.media_width.min(most);
                    (self.media_panel(width), width)
                }
                Side::Details => (self.details_panel(), self.details_width.min(most)),
            };
            let dim = Color { a: DRAWER_DIM * out, ..Color::BLACK };
            let dim = container(space().width(Fill).height(Fill))
                .style(move |_| container::background(dim));
            // Sliding back, it no longer holds the pointer.
            layers.push(match self.drawer {
                Some(_) => mouse_area(dim).on_press(Message::DrawerClosed).into(),
                None => dim.into(),
            });
            let placed = container(opaque(panel.width(width).height(heights.upper)))
                .padding(iced::Padding {
                    top: TOP_BAR_HEIGHT + GUTTER,
                    left: GUTTER,
                    right: GUTTER,
                    bottom: 0.0,
                })
                .width(Fill)
                .height(Fill);
            let (placed, toward) = match side {
                Side::Media => (placed.align_left(Fill), -1.0),
                Side::Details => (placed.align_right(Fill), 1.0),
            };
            let off = toward * (1.0 - out) * (width + GUTTER);
            layers.push(slid(placed, Vector::new(off, 0.0)));
        }

        // The main menu opens under its button; the tools' menu by their bar.
        // Also while it wipes away, after it was closed.
        let menu = match self.menu_shown {
            Some(Bar::Menu) => {
                let place = Padding {
                    top: TOP_BAR_HEIGHT - BAR_PADDING + MENU_GAP,
                    left: GUTTER + BAR_PADDING,
                    ..Padding::ZERO
                };
                let page = if self.menu_recent { self.recent_menu() } else { more_menu(self.main_menu()) };
                Some((page, place, false))
            }
            Some(Bar::Tools) if !tools_menu.is_empty() => {
                Some((more_menu(tools_menu), tools_menu_place, tools_menu_from_bottom))
            }
            _ => None,
        };
        if let Some((entries, place, from_bottom)) = menu {
            // Wiped into view from the edge by its bar, down from above or up from below, and
            // back into that edge when it closes. Closing, it no longer answers the pointer.
            let open = self.more.is_some();
            let edge = if from_bottom { Edge::Bottom } else { Edge::Top };
            let shown = wipe(entries, self.menu_in.value(now), edge, open);
            let placed = container(shown).padding(place);
            let placed = if from_bottom {
                placed.align_bottom(Fill)
            } else {
                placed
            };
            if open {
                let away =
                    mouse_area(space().width(Fill).height(Fill)).on_press(Message::MoreClosed);
                layers.push(away.into());
            }
            layers.push(placed.width(Fill).height(Fill).into());
        }

        if let Some(behind) = &self.behind {
            // Low in the middle, clear of the readouts; the rest of the window is as usable.
            let card = container(opaque(self.behind_card(behind)))
                .padding(Padding { bottom: STATUS_HEIGHT + 2.0 * GUTTER + 6.0, ..Padding::ZERO })
                .center_x(Fill)
                .align_bottom(Fill);
            layers.push(card.into());
        }

        // Over everything, so that it fits even a short window, and nothing behind it can be
        // pressed meanwhile; pressing beside it is Cancel.
        let dialog = if let Some(leave) = self.leaving {
            let cancel = (!self.leave_saving).then_some(Message::LeaveCancel);
            Some((self.leave_dialog(leave), cancel))
        } else if self.export_dialog {
            Some((self.export_dialog(), Some(Message::ExportClosed)))
        } else if self.compound_dialog {
            Some((self.compound_dialog(), Some(Message::CompoundClosed)))
        } else if let Some(page) = self.about {
            Some((self.about_dialog(page, window), Some(Message::AboutClosed)))
        } else if let Some(hex) = &self.appearance {
            Some((self.appearance_dialog(hex, window), Some(Message::AppearanceClosed)))
        } else if let Some(outputs) = &self.sound_outputs {
            let card = self.sound_output_dialog(outputs.as_ref(), window);
            Some((card, Some(Message::SoundOutputClosed)))
        } else if let Some(asking) = &self.film_tools.asking {
            Some((self.film_dialog(asking), Some(Message::Film(crate::film_tools::FilmAction::Closed))))
        } else if !self.recovered.is_empty() {
            Some((self.recover_dialog(), None))
        } else {
            None
        };
        if let Some((card, cancel)) = dialog {
            let risen = self.dialog_in.value(now);
            let backdrop = Color {
                a: DIALOG_BACKDROP.a * risen,
                ..DIALOG_BACKDROP
            };
            let dim = container(space().width(Fill).height(Fill))
                .style(move |_| container::background(backdrop));
            let backdrop: Element<'_, Message> = match cancel {
                Some(cancel) => mouse_area(dim).on_press(cancel).into(),
                None => dim.into(),
            };
            layers.push(opaque(backdrop));
            let rise = (1.0 - risen) * DIALOG_RISE;
            layers.push(slid(center(opaque(card)), Vector::new(0.0, rise)));
        }
        layers.extend(self.drop_highlight(window));
        layers.extend(self.dragged_label());
        layers.push(window_edges(main));
        // Last, so that it is drawn after everything else.
        layers.push(frame_meter::frame_meter());
        frame_meter::built(building);
        Stack::with_children(layers).into()
    }

    /// The docked panel at `at` in the main window, `window` in size, and its side nearest
    /// `at`; none in a narrow window, or off the panels.
    pub(super) fn dock_region_at(
        &self,
        window: Size,
        at: Point,
    ) -> Option<(pane_grid::Pane, pane_grid::Edge)> {
        if window.width < DOCKED_WIDTH {
            return None;
        }
        let area = Size::new(
            window.width - 2.0 * GUTTER,
            window.height - TOP_BAR_HEIGHT - STATUS_HEIGHT - 2.0 * GUTTER,
        );
        let corner = Point::new(GUTTER, TOP_BAR_HEIGHT + GUTTER);
        let local = Point::new(at.x - corner.x, at.y - corner.y);
        let regions = self.dock.layout().pane_regions(GUTTER, MIN_PANE, area);
        let (pane, region) = regions.into_iter().find(|(_, region)| region.contains(local))?;
        let (x, y) = ((local.x - region.x) / region.width, (local.y - region.y) / region.height);
        let edge = [
            (x, pane_grid::Edge::Left),
            (1.0 - x, pane_grid::Edge::Right),
            (y, pane_grid::Edge::Top),
            (1.0 - y, pane_grid::Edge::Bottom),
        ]
        .into_iter()
        .min_by(|a, b| a.0.total_cmp(&b.0))?
        .1;
        Some((pane, edge))
    }

    /// Where a panel window would dock if let go now, lit up over the main window `window` in
    /// size: half of a docked panel, or the whole window.
    fn drop_highlight(&self, window: Size) -> Option<Element<'_, Message>> {
        let rectangle = match self.drop_target? {
            crate::DropTarget::Pane(pane, edge) => {
                let area = Size::new(
                    window.width - 2.0 * GUTTER,
                    window.height - TOP_BAR_HEIGHT - STATUS_HEIGHT - 2.0 * GUTTER,
                );
                let regions = self.dock.layout().pane_regions(GUTTER, MIN_PANE, area);
                let region = *regions.get(&pane)?;
                let (x, y) = (GUTTER + region.x, TOP_BAR_HEIGHT + GUTTER + region.y);
                let (w, h) = (region.width, region.height);
                match edge {
                    pane_grid::Edge::Left => Rectangle::new(Point::new(x, y), Size::new(w / 2.0, h)),
                    pane_grid::Edge::Right => {
                        Rectangle::new(Point::new(x + w / 2.0, y), Size::new(w / 2.0, h))
                    }
                    pane_grid::Edge::Top => Rectangle::new(Point::new(x, y), Size::new(w, h / 2.0)),
                    pane_grid::Edge::Bottom => {
                        Rectangle::new(Point::new(x, y + h / 2.0), Size::new(w, h / 2.0))
                    }
                }
            }
            crate::DropTarget::Main => Rectangle::new(Point::ORIGIN, window),
            crate::DropTarget::Window(_) => return None,
        };
        let zone = container(space().width(rectangle.width).height(rectangle.height))
            .style(theme::drop_zone);
        Some(placed(zone.into(), rectangle.x, rectangle.y))
    }

    /// The panels docked in a wide window, each with its title bar to take it up by.
    fn docked(&self, window: Size) -> Middle<'_> {
        let area = Size::new(
            window.width - 2.0 * GUTTER,
            window.height - TOP_BAR_HEIGHT - STATUS_HEIGHT - 2.0 * GUTTER,
        );
        // While a side panel closes or opens, it is narrower than a panel can be dragged to.
        let min_pane = if self.panel_motion.is_some() { 0.0 } else { MIN_PANE };
        let regions = self.dock.layout().pane_regions(GUTTER, min_pane, area);
        let timeline = self
            .dock
            .iter()
            .find(|(_, part)| **part == Part::Timeline)
            .and_then(|(pane, _)| regions.get(pane))
            .copied()
            .unwrap_or_else(|| Rectangle::with_size(area));
        let zoom = self.zoom_control(timeline.width);
        let zoom_room = if zoom.is_some() { ZOOM_WIDTH } else { 0.0 };
        let tools = self.tools(timeline.width - 2.0 * BAR_PADDING - GRAB_ROOM - zoom_room);
        let zoom = Cell::new(zoom);
        // Taken by the timeline's pane, the one place it goes.
        let tools_row = Cell::new(Some(Element::from(tools.row)));
        let can_leave = self.dock.len() > 1;
        let grid = pane_grid(&self.dock, |pane, part, _| {
            let size = regions.get(&pane).map_or(area, |region| region.size());
            let leaves = can_leave && *part != Part::Timeline;
            let title_room = size.width - GRAB_ROOM - if leaves { POP_OUT_WIDTH } else { 0.0 };
            let (title, body) = match part {
                Part::Media => (self.media_tabs(title_room), self.media_body()),
                Part::Viewer => (
                    space().into(),
                    self.viewer_body(size.width, None, leaves.then_some(Part::Viewer)),
                ),
                Part::Details => (self.details_title(), self.details_body()),
                Part::Timeline => {
                    let tools = tools_row.take().unwrap_or_else(|| space().into());
                    let height = (size.height - TOOLS_HEIGHT).max(0.0);
                    (tools_strip(tools), self.timeline_body(height, size.width))
                }
            };
            // The title bar is taken up wherever its content is not.
            let mut title = pane_grid::TitleBar::new(title).style(theme::bar);
            if *part == Part::Timeline
                && let Some(zoom) = zoom.take()
            {
                title = title.controls(pane_grid::Controls::new(zoom)).always_show_controls();
            }
            if leaves {
                let height = match part {
                    Part::Media => ICON_TAB_HEIGHT,
                    Part::Viewer => VIEWER_TITLE_HEIGHT,
                    _ => TAB_HEIGHT,
                };
                title = title
                    .controls(pane_grid::Controls::new(pop_out(*part, height)))
                    .always_show_controls();
            }
            // Cut off at its edges while it closes or opens, as it has less room than it needs.
            let body = container(body).width(Fill).height(Fill).clip(true);
            let content = pane_grid::Content::new(body).style(theme::panel);
            // The viewer has no bar over it: all the room goes to the picture.
            if *part == Part::Viewer {
                content
            } else {
                content.title_bar(title)
            }
        })
        .spacing(GUTTER)
        .min_size(min_pane)
        .on_drag(Message::PaneDragged)
        .on_resize(DIVIDER_REACH, Message::PaneResized)
        .style(theme::dock);
        // Opening down from the tools, over the tracks, wherever the timeline is docked.
        let menu_x = timeline.x + BAR_PADDING + tools.menu_x;
        let tools_menu_place = Padding {
            top: TOP_BAR_HEIGHT + GUTTER + timeline.y + TOOLS_HEIGHT + MENU_GAP,
            left: GUTTER + menu_x.min(area.width - MENU_WIDTH).max(0.0),
            ..Padding::ZERO
        };
        Middle {
            panels: container(grid).padding([0.0, GUTTER]).height(Fill).into(),
            tools_menu: tools.menu,
            tools_menu_place,
            tools_menu_from_bottom: false,
            dividers: Vec::new(),
        }
    }

    /// The viewer over the timeline in a narrow window: the timeline takes the share of the
    /// window it was dragged to, or the height its tracks want, the viewer the rest.
    fn stacked(&self, window: Size) -> Middle<'_> {
        let room = window.width - 2.0 * GUTTER;
        let zoom = self.zoom_control(room);
        let zoom_room = if zoom.is_some() { ZOOM_WIDTH } else { 0.0 };
        let tools = self.tools(room - 2.0 * BAR_PADDING - zoom_room);
        let bar = row![container(tools_strip(tools.row.into())).width(Fill)].push(zoom);
        if self.is_away(Part::Viewer) {
            // The timeline has the window to itself.
            let height = (window.height - TOP_BAR_HEIGHT - STATUS_HEIGHT - 2.0 * GUTTER
                - TOOLS_HEIGHT)
                .max(0.0);
            let menu_x = BAR_PADDING + tools.menu_x;
            let tools_menu_place = Padding {
                bottom: STATUS_HEIGHT + GUTTER + TOOLS_HEIGHT + height + MENU_GAP,
                left: GUTTER + menu_x.min(room - MENU_WIDTH).max(0.0),
                ..Padding::ZERO
            };
            let lower = container(column![
                across(bar.into()),
                self.timeline_body(height, room),
            ])
            .style(theme::panel);
            return Middle {
                panels: container(lower).padding([0.0, GUTTER]).height(Fill).into(),
                tools_menu: tools.menu,
                tools_menu_place,
                tools_menu_from_bottom: true,
                dividers: Vec::new(),
            };
        }
        let heights = self.heights(window);
        let viewer = self.viewer_panel(room, heights.upper >= TITLE_ROOM);
        let menu_x = BAR_PADDING + tools.menu_x;
        let tools_menu_place = Padding {
            bottom: STATUS_HEIGHT + GUTTER + heights.lower + MENU_GAP,
            left: GUTTER + menu_x.min(room - MENU_WIDTH).max(0.0),
            ..Padding::ZERO
        };
        let lower = container(column![
            across(bar.into()),
            self.timeline_body(heights.timeline, room),
        ])
        .style(theme::panel);
        let panels = column![
            container(viewer).padding([0.0, GUTTER]).height(Fill),
            container(lower).padding([0.0, GUTTER]),
        ]
        .spacing(GUTTER);
        Middle {
            panels: panels.into(),
            tools_menu: tools.menu,
            tools_menu_place,
            tools_menu_from_bottom: true,
            dividers: self.dividers(window, heights.upper),
        }
    }

    /// The slider that zooms the timeline, for one in a panel `width` wide, with a button at each
    /// end; none where there is no room.
    fn zoom_control(&self, width: f32) -> Option<Element<'_, Message>> {
        use crate::timeline_panel::{at_zoom_level, zoom_level};
        if width < ZOOM_ROOM {
            return None;
        }
        // The lanes alone, beside the tracks' buttons.
        let lanes = width - crate::lane_bar::LANE_BAR_WIDTH - HEADER_WIDTH - crate::level_meter::meter_width(width);
        let level = zoom_level(self.timeline_view, self.history.timeline(), lanes);
        let to = move |level: f32| {
            let timeline = self.history.timeline();
            let view = at_zoom_level(level, self.timeline_view, timeline, self.playhead, lanes);
            Message::Timeline(Action::View(view))
        };
        let end = |which, by: f32, about| {
            let step = button(icon(which, POP_OUT_ICON_SIZE, theme::TEXT))
                .padding(POP_OUT_PADDING)
                .style(theme::quiet)
                .on_press(to((level + by).clamp(0.0, 1.0)));
            hint(step, about)
        };
        let control = row![
            end(Icon::ZoomOut, -ZOOM_STEP, "Zoom out (Ctrl+mouse wheel)"),
            zoom_slider(ZOOM_SLIDER, level, theme::RAISED, to, None),
            end(Icon::ZoomIn, ZOOM_STEP, "Zoom in (Ctrl+mouse wheel)"),
        ]
        .spacing(4)
        .align_y(Center);
        Some(container(control).padding(Padding { right: BAR_PADDING, ..Padding::ZERO }).center_y(TOOLS_HEIGHT).into())
    }

    /// The tracks under the ruler, `height` tall and `width` wide, with their buttons beside them.
    fn timeline_body(&self, height: f32, width: f32) -> Element<'_, Message> {
        let timeline = self.history.timeline();
        let shown = self
            .preview
            .as_ref()
            .map_or(timeline, |preview| &preview.timeline);
        let panel = timeline_panel(
            timeline,
            shown,
            self.playhead,
            self.timeline_view,
            &self.selected,
            &self.waveforms,
            Message::Timeline,
        )
        .selecting(self.selecting)
        .bringing(self.asset_drag.as_ref().filter(|drag| drag.moving).map(|drag| Bringing {
            what: &drag.what,
            at: drag.at,
            dropped: drag.dropped,
        }))
        .bands(self.bands())
        .height(height);
        // More tracks than room: they scroll up and down, by whole pixels to stay sharp.
        let most = crate::timeline_panel::most_scrolled(timeline.tracks().len(), height);
        let down = self.tracks_scrolled.place().min(most).round();
        let bar = canvas(crate::lane_bar::LaneBar { scrolled: down, most })
            .width(crate::lane_bar::LANE_BAR_WIDTH)
            .height(height);
        let meter_width = crate::level_meter::meter_width(width);
        let reach = width - crate::lane_bar::LANE_BAR_WIDTH - meter_width;
        let meter = (meter_width > 0.0).then(|| {
            let meter = canvas(crate::level_meter::LevelMeter(self.levels)).width(meter_width).height(height);
            hint(meter, "How loud it is, in decibels. A red light on top: too loud, tap to clear")
        });
        let panel = context_menu(panel.scrolled(down), self.clip_menu());
        row![bar, self.track_headers(height, down, most, reach), panel].push(meter).into()
    }

    /// The button that hides or shows a side panel, at the end of the top bar on its side:
    /// none while the panel is in a window of its own.
    fn side_toggle(&self, side: Side, docked: bool) -> Option<Control<'_, Message>> {
        if self.is_away(side.part()) {
            return None;
        }
        let (which, name, key) = match side {
            Side::Media => (Icon::Media, "media", "Ctrl+["),
            Side::Details => (Icon::Details, "details", "Ctrl+]"),
        };
        // Slid out over the viewer, it shows as on, as the panel covers part of it.
        let slid_out = !docked && self.drawer == Some(side);
        let shown = if docked { !self.is_hidden(side) } else { slid_out };
        let ink = if slid_out { theme::on_accent() } else { theme::TEXT };
        let toggle = icon_button(which, ink)
            .style(if slid_out { theme::on } else { theme::quiet })
            .on_press(if docked {
                Message::SideHidden(side)
            } else {
                Message::DrawerToggled(side)
            });
        let words = format!("{} {name} panel  {key}", if shown { "Hide" } else { "Show" });
        Some(Control::new(hint_below(toggle, words), ICON_BUTTON_WIDTH))
    }

    /// The bar along the top, fitted to `room`: the media panel's button, the menu, where the
    /// project is, Export, and the details panel's button.
    fn top_bar(&self, room: f32, docked: bool) -> Fitted<'_, Message> {
        let open = self.more == Some(Bar::Menu);
        let ink = if open { theme::on_accent() } else { theme::ON_BUTTON };
        let menu = button(labelled(Icon::Menu, MENU_LABEL, ink))
            .style(if open { theme::on } else { theme::normal })
            .on_press(if open {
                Message::MoreClosed
            } else {
                Message::MoreOpened(Bar::Menu)
            });
        let mut controls: Vec<_> = self.side_toggle(Side::Media, docked).into_iter().collect();
        controls.push(Control::new(menu, labelled_width(MENU_LABEL)));
        // Whatever room the rest leave: the path, and whether there is anything to save.
        let path = responsive(|room| {
            let unsaved = !self.unsaved().is_empty();
            let note = "Not saved";
            let path_room = room.width - if unsaved { text_width(note) + ROW_SPACING } else { 0.0 };
            let mut path = row![self.project_path_bar(path_room)]
                .spacing(ROW_SPACING)
                .align_y(Center);
            if unsaved && path_room >= self.path_least_width() {
                let note = ui_text(note).size(theme::text_size(DETAIL_TEXT_SIZE)).font(theme::small_font());
                path = path.push(note.color(theme::TEXT_DIM));
            }
            container(path).clip(true).into()
        })
        .height(iced::Length::Shrink);
        controls.push(Control::new(path, self.path_least_width()));
        controls.push(self.export_control());
        controls.extend(self.side_toggle(Side::Details, docked));
        fit(controls, room, ROW_SPACING, nothing(), 0.0, 0)
    }

    /// The menu turned to the recent projects: each by its name, over the folder it is in.
    fn recent_menu(&self) -> Element<'_, Message> {
        let does = |message| Message::FromMenu(Box::new(message));
        let entry = |words, message| {
            button(ui_text(words)).width(Fill).style(theme::quiet).on_press(does(message))
        };
        let mut entries = column![entry("\u{2039}  Menu", Message::RecentShown(false)), rule()].spacing(2);
        for path in &self.settings.recent {
            let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            let folder = path.parent().unwrap_or(path).to_string_lossy().into_owned();
            let folder = ui_text(folder)
                .size(theme::text_size(11.0))
                .font(theme::small_font())
                .color(theme::TEXT_DIM)
                .wrapping(text::Wrapping::None);
            let words = column![one_line(name), container(folder).clip(true)].spacing(1);
            entries = entries.push(
                button(words)
                    .width(Fill)
                    .style(theme::quiet)
                    .on_press(does(Message::RecentChosen(path.clone()))),
            );
        }
        let entries = entries.push(rule()).push(entry("Clear the list", Message::RecentCleared));
        container(scrollable(entries)).padding(6).width(RECENT_WIDTH).style(theme::card).into()
    }

    /// What the main menu offers.
    fn main_menu(&self) -> Vec<(String, Option<Message>)> {
        vec![
            ("New project".to_string(), Some(Message::NewRequested)),
            ("Open...".to_string(), Some(Message::OpenRequested)),
            (
                "Recent projects  \u{203a}".to_string(),
                (!self.settings.recent.is_empty()).then_some(Message::RecentShown(true)),
            ),
            ("Save".to_string(), Some(Message::SaveRequested)),
            ("Save as...".to_string(), Some(Message::SaveAsRequested)),
            ("Save as next version".to_string(), Some(Message::SaveNextRequested)),
            ("Open autosave...".to_string(), Some(Message::AutosavesOpened)),
            ("Import...".to_string(), Some(Message::AddRequested)),
            ("Reset panel layout".to_string(), Some(Message::DockReset)),
            ("Sound output...".to_string(), Some(Message::SoundOutputOpened)),
            ("Appearance...".to_string(), Some(Message::AppearanceOpened)),
            ("About and licences".to_string(), Some(Message::AboutOpened)),
        ]
    }

    /// The picture, over the buttons to play it; `room` wide. `double_click` is what
    /// double-clicking the picture does, if anything.
    fn viewer_body(
        &self,
        room: f32,
        double_click: Option<Message>,
        pops_out: Option<Part>,
    ) -> Element<'_, Message> {
        let timeline = self.history.timeline();
        // On the GPU, every layer, placed in the frame; drawn otherwise, the top one alone.
        let top = self.top_shown().map(|shown| &shown.picture);
        let composite = self.composite();
        let on_gpu = composite.is_some();
        let picture: Element<'_, Message> = match (composite, top) {
            (Some(composite), _) => shader(composite).width(Fill).height(Fill).into(),
            (None, Some(Displayed::Image(allocation))) => image(allocation.handle().clone())
                .content_fit(ContentFit::Contain)
                .width(Fill)
                .height(Fill)
                .into(),
            _ if timeline.duration() == 0 => center(ui_text("Import a file, then drag it onto the timeline")).into(),
            _ => center(ui_text("")).into(),
        };
        let picture = container(picture)
            .width(Fill)
            .height(Fill)
            .style(|_| container::background(Color::BLACK));
        // The selected clip's handles, over its picture where the GPU viewer places it; and a
        // press on another picture selects it.
        let picture: Element<'_, Message> = if on_gpu {
            stack![picture, canvas(self.gizmo()).width(Fill).height(Fill)].into()
        } else {
            picture.into()
        };
        // A shape dragged over it, where it would go.
        let dragged = self.asset_drag.as_ref().filter(|drag| drag.moving && !drag.dropped);
        let dropping = dragged.and_then(|drag| match drag.what {
            Carried::Shape(plate, _) => Some(canvas(crate::shape_drop::ShapeDrop {
                plate,
                at: drag.at_viewer,
                frame: self.frame_shape(),
                view: self.frame_view,
                told: drag.over_frame,
            })),
            _ => None,
        });
        let dropping = dropping.map(|dropping| dropping.width(Fill).height(Fill));
        let picture = Stack::new().push(picture).push(dropping).width(Fill).height(Fill);
        let mut picture: Element<'_, Message> =
            sensor(crate::context_menu::context_menu(picture, self.picture_menu())).on_resize(Message::ViewerResized).into();
        if self.viewer.is_none() {
            picture = stack![picture, renderer_probe(Message::RendererProbed)].into();
        }
        if let Some(double_click) = double_click {
            picture = mouse_area(picture).on_double_click(double_click).into();
        }
        column![picture, self.transport(room - 2.0 * BAR_PADDING, pops_out)].into()
    }

    /// A panel in a window of its own, `size` big: its title bar with the buttons to fill the
    /// screen and to put it back, over the panel. The viewer over the whole screen is the
    /// picture and its buttons alone.
    pub(super) fn panel_window(
        &self,
        part: Part,
        window: iced::window::Id,
        full_screen: bool,
        size: Size,
    ) -> Element<'_, Message> {
        let screen = Message::FullScreenToggled(window);
        let body = match part {
            Part::Viewer => self.viewer_body(size.width, Some(screen.clone()), None),
            Part::Media => self.media_body(),
            Part::Details => self.details_body(),
            // Never away: the main window keeps it.
            Part::Timeline => space().into(),
        };
        if full_screen && part == Part::Viewer {
            return container(body)
                .width(Fill)
                .height(Fill)
                .style(theme::panel)
                .into();
        }
        let room = size.width - 2.0 * ICON_BUTTON_WIDTH - 2.0 * BAR_PADDING - ROW_SPACING;
        let title = match part {
            Part::Viewer => self.viewer_title(room),
            Part::Media => self.media_tabs(room),
            Part::Details => self.details_title(),
            Part::Timeline => space().into(),
        };
        let (which, words) = match (full_screen, part) {
            (true, Part::Viewer) => (Icon::LeaveFullScreen, "Leave full screen (F11 or Esc)"),
            (true, _) => (Icon::LeaveFullScreen, "Leave full screen (Esc)"),
            (false, Part::Viewer) => (Icon::FullScreen, "Full screen (F11, or double-click)"),
            (false, _) => (Icon::FullScreen, "Full screen"),
        };
        let buttons = row![
            hint_below(
                icon_button(which, theme::TEXT).style(theme::quiet).on_press(screen),
                words,
            ),
            hint_below(
                icon_button(Icon::PutBack, theme::TEXT)
                    .style(theme::quiet)
                    .on_press(Message::PutBack(window)),
                "Put back in the main window",
            ),
        ]
        .spacing(4)
        .align_y(Center);
        let maximized = self.maximized.contains(&window);
        let controls = window_controls(window, maximized, Message::PutBack(window));
        let bar = row![title, space().width(Fill), buttons, controls]
            .spacing(ROW_SPACING)
            .align_y(Center)
            .padding(Padding {
                right: BAR_PADDING,
                ..Padding::ZERO
            });
        // Its title bar: taken up by wherever no button is, to move the window.
        let bar = mouse_area(across(bar.into()))
            .on_press(Message::BarPressed(window))
            .on_release(Message::BarReleased)
            .on_double_click(Message::WindowMaximized(window))
            .on_move(move |at| Message::BarPointer(window, at));
        let mut page = column![];
        // Other panels dropped in this window: tabs above, to show one.
        if let Some(away) = self.away.iter().find(|away| away.window == window)
            && !away.tabs.is_empty()
        {
            let mut tabs = row![text_tab(part.name(), true, None)].spacing(2);
            for (index, (tab, _)) in away.tabs.iter().enumerate() {
                tabs = tabs.push(text_tab(
                    tab.name(),
                    false,
                    Some(Message::AwayTabChosen(window, index)),
                ));
            }
            let tabs = mouse_area(container(tabs).padding([2.0, BAR_PADDING]).width(Fill))
                .on_press(Message::BarPressed(window))
                .on_release(Message::BarReleased)
                .on_move(move |at| Message::BarPointer(window, at));
            page = page.push(container(tabs).style(theme::window));
        }
        let page = container(page.push(bar).push(body))
            .width(Fill)
            .height(Fill)
            .style(theme::panel);
        let mut layers = vec![page.into(), window_edges(window)];
        if matches!(self.drop_target, Some(crate::DropTarget::Window(over)) if over == window) {
            layers.push(container(space().width(Fill).height(Fill)).style(theme::drop_zone).into());
        }
        Stack::with_children(layers).into()
    }

    /// The line over the picture on what it shows, at most `room` wide.
    fn viewer_title(&self, room: f32) -> Element<'_, Message> {
        one_line(self.headline())
            .padding([0.0, PANEL_PADDING])
            .max_width(room.max(0.0))
            .height(VIEWER_TITLE_HEIGHT)
            .center_y(VIEWER_TITLE_HEIGHT)
            .into()
    }

    /// The viewer as a panel of its own, `room` wide, with its title or without.
    fn viewer_panel(&self, room: f32, titled: bool) -> Element<'_, Message> {
        let mut panel = column![];
        if titled {
            panel = panel.push(across(self.viewer_title(room)));
        }
        container(panel.push(self.viewer_body(room, None, None)))
            .width(Fill)
            .height(Fill)
            .style(theme::panel)
            .into()
    }

    /// Where the playhead is, and the buttons to play, in the middle of `room`.
    /// The play bar under the picture, `room` wide; with the button to open `pops_out` in a
    /// window of its own at its end, if given.
    fn transport(&self, room: f32, pops_out: Option<Part>) -> Element<'_, Message> {
        let timeline = self.history.timeline();
        let playing = self.playback.is_some();
        let has_clips = timeline.duration() > 0;
        let play = if playing { Icon::Pause } else { Icon::Play };
        let play_ink = if has_clips { theme::on_accent() } else { theme::TEXT_DIM };
        let buttons = row![
            hint(
                transport_button(Icon::Previous, theme::TEXT)
                    .style(theme::quiet)
                    .on_press(Message::Stepped(-1)),
                "Previous frame (Left arrow)",
            ),
            hint(
                container(
                    transport_button(play, play_ink)
                        .style(theme::primary)
                        .on_press_maybe(has_clips.then_some(Message::PlayToggled)),
                )
                .padding([0.0, PLAY_MARGIN]),
                "Play or pause (Space)",
            ),
            hint(
                transport_button(Icon::Next, theme::TEXT)
                    .style(theme::quiet)
                    .on_press(Message::Stepped(1)),
                "Next frame (Right arrow)",
            ),
        ]
        .spacing(EXPORT_SPACING)
        .align_y(Center);
        let buttons_width = 3.0 * TRANSPORT_BUTTON + 2.0 * PLAY_MARGIN + 2.0 * EXPORT_SPACING;
        // The time on the left, as much of it as fits beside the buttons.
        let side = (room - buttons_width) / 2.0 - ROW_SPACING;
        let position = timecode(self.playhead, timeline.rate());
        let length = format!(" / {}", timecode(timeline.duration(), timeline.rate()));
        let small = theme::default_text_size() * TRANSPORT_SCALE;
        let time: Element<'_, Message> = if (text_width(&position) + text_width(&length)) * TRANSPORT_SCALE <= side {
            row![
                ui_text(position).color(theme::accent()).size(small).wrapping(text::Wrapping::None),
                ui_text(length).color(theme::TEXT_DIM).size(small).wrapping(text::Wrapping::None),
            ]
            .into()
        } else {
            hint(
                ui_text(position.clone()).color(theme::accent()).size(small).wrapping(text::Wrapping::None),
                format!("{position}{length}"),
            )
        };
        let small_button = |which: Icon, message: Message| {
            button(icon(which, POP_OUT_ICON_SIZE, theme::TEXT_DIM))
                .padding(POP_OUT_PADDING)
                .style(theme::quiet)
                .on_press(message)
        };
        let mut ends = row![].spacing(2).align_y(Center);
        ends = ends.push(self.view_control(side - 26.0));
        if has_clips && side > 60.0 {
            let save = small_button(Icon::Camera, Message::Film(crate::film_tools::FilmAction::SaveFrame));
            ends = ends.push(hint(save, "Save this frame as a picture"));
        }
        match pops_out {
            Some(part) => {
                let fill = small_button(Icon::FullScreen, Message::ViewerFullScreen);
                ends = ends.push(hint(fill, "Full screen (F11)")).push(pop_out(part, TRANSPORT_HEIGHT));
            }
            // Over the whole screen, the way back; in a window, its title bar has the buttons.
            None => {
                let full = self.away.iter().find(|away| away.part == Part::Viewer && away.full_screen);
                if let Some(away) = full {
                    let leave = small_button(Icon::LeaveFullScreen, Message::FullScreenToggled(away.window));
                    ends = ends.push(hint(leave, "Leave full screen (Esc)"));
                }
            }
        }
        let end = container(ends).align_right(Fill);
        let bar = row![container(time).width(Fill).clip(true), buttons, end]
            .spacing(ROW_SPACING)
            .align_y(Center)
            .padding([0.0, BAR_PADDING])
            .height(TRANSPORT_HEIGHT);
        // Docked, the viewer has no bar over it: it is taken up by this one, wherever no button
        // is, to move it among the panels or out of the window.
        match pops_out {
            Some(_) => mouse_area(bar)
                .interaction(mouse::Interaction::Grab)
                .on_press(Message::ViewerBarPressed)
                .into(),
            None => bar.into(),
        }
    }

    /// What zooms the viewer, at the end of its play bar, where there is `room` for it: less of
    /// it in a narrow one.
    fn view_control(&self, room: f32) -> Option<Element<'_, Message>> {
        if room < VIEW_BUTTONS_ROOM || matches!(self.viewer, Some(crate::ViewerPath::Cpu)) {
            return None;
        }
        let place = self.frame_view.place();
        let to = |place: f32| Message::ViewZoomedTo(FrameView::zoom_at(place));
        let end = |which: Icon, by: f32, about: &'static str| {
            let step = button(icon(which, POP_OUT_ICON_SIZE, theme::TEXT_DIM))
                .padding(POP_OUT_PADDING)
                .style(theme::quiet)
                .on_press(to((place + by).clamp(0.0, 1.0)));
            hint(step, about)
        };
        let slider = (room >= VIEW_SLIDER_ROOM).then(|| zoom_slider(VIEW_SLIDER, place, theme::PANEL, to, None));
        let at_pixels = self.pixel_zoom().is_some_and(|zoom| self.is_pixel_zoomed(zoom));
        let small = theme::default_text_size() * TRANSPORT_SCALE;
        let pixels = button(ui_text("1:1").size(small).wrapping(text::Wrapping::None))
            .padding([3, 6])
            .style(if at_pixels { theme::on } else { theme::quiet })
            .on_press(Message::ViewPixels);
        let control = row![end(Icon::ZoomOut, -ZOOM_STEP, "Zoom out (mouse wheel)")]
            .push(slider)
            .push(end(Icon::ZoomIn, ZOOM_STEP, "Zoom in (mouse wheel; middle button moves it)"))
            .push(hint(pixels, "Actual pixels: one of the video for each of the screen (Ctrl+0 fits it again)"));
        Some(control.spacing(4).align_y(Center).into())
    }

    /// The panel left of the viewer: the media the project uses, and later text, transitions
    /// and effects to add.
    /// `width` wide: the tabs' names go when there is no room for them.
    fn media_panel(&self, width: f32) -> container::Container<'_, Message> {
        container(column![across(self.media_tabs(width)), self.media_body()])
            .height(Fill)
            .style(theme::panel)
    }

    /// The media panel's tabs, `width` wide.
    fn media_tabs(&self, width: f32) -> Element<'_, Message> {
        icon_tab_row(
            MediaTab::ALL.map(|tab| {
                (tab.icon(), tab.name(), tab == self.media_tab, Message::MediaTabChosen(tab))
            }),
            width,
        )
    }

    /// What the media panel's chosen tab shows.
    fn media_body(&self) -> Element<'_, Message> {
        match self.media_tab {
            MediaTab::Media => self.media_list(),
            MediaTab::Text => self.text_list(),
            MediaTab::Shapes => self.shape_list(),
            MediaTab::Transitions => self.transition_list(),
            MediaTab::Effects => self.look_list(),
        }
    }

    /// The name of the media being dragged, by the pointer.
    fn dragged_label(&self) -> Option<Element<'_, Message>> {
        let drag = self.asset_drag.as_ref().filter(|drag| drag.moving && !drag.dropped)?;
        if self.timeline_window() != self.main_window {
            return None;
        }
        let words = match &drag.what {
            Carried::Media(asset) => self.dragged_words(asset),
            Carried::Transition(_, name) | Carried::Shape(_, name) => name.clone(),
        };
        let label = container(ui_text(words).font(theme::small_font()))
            .padding([4, 8])
            .style(theme::card);
        Some(placed(label.into(), (drag.at.x + 14.0).max(0.0), (drag.at.y + 14.0).max(0.0)))
    }

    /// What media is called: as in the project, or by its file.
    pub(super) fn media_name(&self, media: &TimelineMedia) -> String {
        if !media.name.is_empty() {
            return media.name.clone();
        }
        match (media.path(), &media.project) {
            (Some(path), _) => file_name(&path),
            (None, Some(nested)) => nested.timeline.name.clone(),
            (None, None) => "Missing file".to_string(),
        }
    }

    /// The panel right of the viewer: the selected clip, the selected clips, or the project.
    fn details_panel(&self) -> container::Container<'_, Message> {
        container(column![across(self.details_title()), self.details_body()])
            .height(Fill)
            .style(theme::panel)
    }

    /// Across the top of the details panel: the selected clip's tabs, or its name.
    fn details_title(&self) -> Element<'_, Message> {
        let timeline = self.history.timeline();
        let one_clip = self.selected_clip().and_then(|id| timeline.clip(id)).is_some();
        let subtitles = self.has_subtitles().then_some(DetailsTab::Subtitles);
        let shown = self.shown_tab();
        let entry = |tab: DetailsTab| (tab.name(), tab == shown, Message::DetailsTabChosen(tab));
        if one_clip {
            tab_row(DetailsTab::ALL.into_iter().chain(subtitles).map(entry))
        } else if let Some(subtitles) = subtitles {
            let project = ("Details", shown != subtitles, Message::DetailsTabChosen(DetailsTab::Clip));
            tab_row([project, entry(subtitles)])
        } else {
            let name = ui_text("Details").size(theme::text_size(TAB_TEXT_SIZE)).font(theme::small_font());
            container(name.color(theme::TEXT_DIM))
                .padding([0.0, PANEL_PADDING])
                .height(TAB_HEIGHT)
                .center_y(TAB_HEIGHT)
                .into()
        }
    }

    /// The tab shown: the one chosen, unless there are no subtitles to list.
    fn shown_tab(&self) -> DetailsTab {
        match self.details_tab {
            DetailsTab::Subtitles if !self.has_subtitles() => DetailsTab::Clip,
            tab => tab,
        }
    }

    /// What the details panel shows under its title.
    fn details_body(&self) -> Element<'_, Message> {
        let tab = self.shown_tab();
        if tab == DetailsTab::Subtitles {
            return self.subtitle_list();
        }
        let timeline = self.history.timeline();
        let selected = self.selected_clip().and_then(|id| timeline.clip(id));
        let Some((track, clip, start)) = selected else {
            return self.project_details();
        };
        let body = match tab {
            DetailsTab::Clip => {
                let video = timeline
                    .track(track)
                    .is_some_and(|track| track.kind == TrackKind::Video);
                self.clip_details(clip, start, video)
            }
            DetailsTab::Audio => self.clip_sound(clip, track),
            DetailsTab::Speed => self.speed_controls(clip),
            DetailsTab::Colour => self.grade_controls(clip),
            DetailsTab::Style => self.style_controls(clip),
            // Listed above.
            DetailsTab::Subtitles => space().into(),
        };
        let count = self.selected.len();
        let head = (count > 1).then(|| {
            let name = clip.media.title.as_ref().map_or_else(|| clip.name.clone(), |title| title.label());
            let compound = hint(
                button(theme::display("Compound")).on_press(Message::CompoundOpened),
                "Makes them one clip, which can be stepped inside",
            );
            column![
                row![section(format!("{count} clips selected")), space().width(Fill), compound].align_y(Center),
                ui_text(format!("Values are of \"{name}\". What you change is changed on all of them."))
                    .size(theme::text_size(DETAIL_TEXT_SIZE))
                    .font(theme::small_font())
                    .color(theme::TEXT_DIM),
            ]
            .spacing(8)
            .padding(Padding { bottom: 0.0, ..Padding::new(PANEL_PADDING) })
        });
        column![].push(head).push(body).into()
    }

    /// What the selected clip is, and, for one on a video track, where its picture sits.
    fn clip_details(&self, clip: &Clip, start: i64, video: bool) -> Element<'_, Message> {
        let rate = self.history.timeline().rate();
        let source = if clip.media.is_inside() {
            "Kept inside this project".to_string()
        } else if clip.media.title.as_ref().is_some_and(|title| title.plate.is_some()) {
            "Shape".to_string()
        } else if clip.media.title.is_some() {
            "Text".to_string()
        } else {
            clip.media
                .file(self.project_folder.as_deref())
                .map_or_else(|| "Missing".to_string(), |path| file_name(&path))
        };
        let size = clip
            .media
            .file(self.project_folder.as_deref())
            .and_then(|path| self.picture_sizes.get(&file_key(&path)))
            .map(|(width, height)| format!("{width} x {height}"));
        // What is one clip's alone is not shown for several.
        let several = self.selected.len() > 1;
        let mut rows = column![].spacing(8);
        if !several {
            rows = rows
                .push(section(clip.name.clone()))
                .push(detail("File", source))
                .push(detail("Starts at", timecode(start, rate)))
                .push(detail("Length", timecode(clip.duration, rate)));
            if clip.attached {
                let timeline = self.history.timeline();
                let host = timeline.host_of(clip.id).and_then(|id| timeline.clip(id));
                let host = host.map(|(_, host, _)| host.media.title.as_ref().map_or_else(|| host.name.clone(), |title| title.label()));
                rows = rows.push(detail("Attached to", host.unwrap_or_else(|| "Nothing: no clip is below".to_string())));
            }
        }
        if let Some(size) = size.filter(|_| !several) {
            rows = rows.push(detail("Picture", size));
        }
        let see_through = clip
            .media
            .file(self.project_folder.as_deref())
            .is_some_and(|path| self.see_through_files.contains(&file_key(&path)));
        if see_through {
            let on = clip.transparency;
            let switch = button(
                ui_text(if on { "Transparent" } else { "Solid" }).size(theme::text_size(DETAIL_TEXT_SIZE)),
            )
            .padding([4, 8])
            .style(if on { theme::on } else { theme::normal })
            .on_press(Message::TransparencyToggled(!on));
            let about = if on {
                "The file has an alpha channel: what it leaves see-through shows what is under it."
            } else {
                "The file's alpha channel is not used: all of its picture is seen."
            };
            rows = rows.push(
                row![
                    ui_text("Alpha")
                        .size(theme::text_size(DETAIL_TEXT_SIZE))
                        .font(theme::small_font())
                        .color(theme::TEXT_DIM)
                        .width(DETAIL_LABEL_WIDTH),
                    hint(switch, "Use the file's alpha channel as transparency, or not"),
                ]
                .spacing(8)
                .align_y(Center),
            );
            rows = rows.push(
                ui_text(about).size(theme::text_size(DETAIL_TEXT_SIZE)).font(theme::small_font()).color(theme::TEXT_DIM),
            );
        }
        if clip.media.project.is_some() && !several {
            let inside = Message::StepInside(clip.id);
            rows = rows.push(button(theme::display("Step inside")).on_press(inside));
        }
        let mut details = column![rows].spacing(PANEL_PADDING).padding(PANEL_PADDING);
        if let Some(title) = &clip.media.title {
            details = match title.plate {
                Some(plate) => details.push(rule()).push(self.shape_controls(clip.id, title, plate)),
                None => details
                    .push(rule())
                    .push(self.title_controls(title))
                    .push(rule())
                    .push(self.animation_controls(clip)),
            };
        }
        if video {
            details = details
                .push(rule())
                .push(self.transition_controls(clip, ClipEdge::Start))
                .push(rule())
                .push(self.transition_controls(clip, ClipEdge::End))
                .push(rule())
                .push(self.transform_controls(clip));
            if let Some(steady) = self.steady_controls(clip) {
                details = details.push(rule()).push(steady);
            }
        }
        scrollable(details).height(Fill).into()
    }

    /// How fast the selected clip plays: a slider from a tenth as fast to ten times, and the
    /// usual speeds as buttons.
    fn speed_controls(&self, clip: &Clip) -> Element<'_, Message> {
        let speed = self.speed_drag.unwrap_or(clip.speed);
        let rate = self.history.timeline().rate();
        let length = (clip.duration as f64 * clip.speed / speed).round() as i64;
        let slider = iced::widget::slider(-1.0..=1.0, speed.log10() as f32, Message::SpeedChanged)
            .step(0.005_f32)
            .on_release(Message::SpeedReleased);
        let presets = SPEED_PRESETS.map(|preset| {
            let lit = (clip.speed - preset).abs() < 1e-6;
            button(ui_text(format!("{preset}x")).size(theme::text_size(DETAIL_TEXT_SIZE)))
                .padding([4, 8])
                .style(if lit { theme::on } else { theme::quiet })
                .on_press(Message::SpeedChosen(preset))
                .into()
        });
        let about = "The clip gets shorter or longer to play the same part of its media; its \
            sound goes up or down in pitch with it.";
        column![
            section("Speed".to_string()),
            row![
                ui_text("Speed")
                    .size(theme::text_size(DETAIL_TEXT_SIZE))
                    .font(theme::small_font())
                    .color(theme::TEXT_DIM)
                    .width(DETAIL_LABEL_WIDTH),
                slider,
                number_box(NumberKey::Speed, format!("{speed:.2}x"), self.number_draft.as_ref(), TRANSFORM_VALUE_WIDTH),
            ]
            .spacing(8)
            .align_y(Center),
            Row::with_children(presets).spacing(4).wrap(),
            detail(if self.selected.len() > 1 { "Its length" } else { "Length" }, timecode(length, rate)),
            ui_text(about).size(theme::text_size(DETAIL_TEXT_SIZE)).font(theme::small_font()).color(theme::TEXT_DIM),
        ]
        .spacing(8)
        .padding(PANEL_PADDING)
        .into()
    }

    /// The selected clip's colour and filters, as they are at the playhead, in sections that
    /// open and close: sliders (each keyable), the colour bands, the curves and the wheels, and
    /// a way back to the picture as recorded.
    fn grade_controls(&self, clip: &Clip) -> Element<'_, Message> {
        if clip.media.title.is_some() {
            let about = "Words keep the colour picked for them in the Clip tab.";
            return column![
                section("Colour".to_string()),
                ui_text(about)
                    .size(theme::text_size(DETAIL_TEXT_SIZE))
                    .font(theme::small_font())
                    .color(theme::TEXT_DIM),
            ]
            .spacing(8)
            .padding(PANEL_PADDING)
            .into();
        }
        let offset = self.clip_at_playhead().map_or(0, |(_, _, offset)| offset);
        // While a slider is dragged, as it is being set.
        let grade = self
            .grade_drag
            .as_ref()
            .map_or_else(|| clip.grade_at(offset), |(grade, _)| *grade);
        let here = clip.source_at(offset);
        let slider_row = |property: GradeProperty| -> Element<'_, Message> {
            let keying = Keying {
                keyed: clip.grade_keys.is_keyed(property),
                here: clip.grade_keys.key_at(property, here).is_some(),
                before: self.next_grade_key(property, false).is_some(),
                after: self.next_grade_key(property, true).is_some(),
            offered: self.selected.len() == 1,
            };
            grade_row(property, grade, keying, self.number_draft.as_ref())
        };
        let rows_of = |wanted: Section| -> Element<'_, Message> {
            Column::with_children(
                GRADE_PROPERTIES
                    .iter()
                    .filter(|property| property.setting().section == wanted)
                    .map(|property| slider_row(*property)),
            )
            .spacing(6)
            .into()
        };
        let heading = |which: Section, words: &'static str| -> Element<'_, Message> {
            let open = self.grade_open.contains(&which);
            button(
                row![
                    icon(if open { Icon::Down } else { Icon::Next }, KEY_ICON_SIZE, theme::TEXT_DIM),
                    section(words.to_string()),
                ]
                .spacing(6)
                .align_y(Center),
            )
            .padding([2, 0])
            .style(theme::quiet)
            .on_press(Message::GradeSectionToggled(which))
            .into()
        };
        let open = |which: Section| self.grade_open.contains(&which);
        let mut body = column![].spacing(10);
        for (which, words) in [
            (Section::Basic, "Basic"),
            (Section::Tone, "Light"),
            (Section::Color, "Colour"),
            (Section::Bands, "Colour bands (HSL)"),
            (Section::Wheels, "Wheels"),
            (Section::Curves, "Curves"),
            (Section::Filters, "Filters"),
        ] {
            body = body.push(heading(which, words));
            if !open(which) {
                continue;
            }
            body = body.push(match which {
                Section::Bands => self.band_controls(grade, &slider_row),
                Section::Wheels => self.wheel_controls(grade, &rows_of),
                Section::Curves => self.curve_controls(grade),
                _ => rows_of(which),
            });
        }
        let reset = button(theme::display("Reset"))
            .style(theme::normal)
            .on_press_maybe(
                (!clip.grade.is_neutral() || !clip.grade_keys.is_empty())
                    .then_some(Message::GradeChosen(cannotcut_timeline::Grade::NEUTRAL)),
            );
        let about = "Looks to start from are in the Effects tab. Click a diamond to key a \
                     slider here and change it over time.";
        scrollable(
            column![
                body,
                row![reset].spacing(8),
                ui_text(about)
                    .size(theme::text_size(DETAIL_TEXT_SIZE))
                    .font(theme::small_font())
                    .color(theme::TEXT_DIM),
            ]
            .spacing(10)
            .padding(PANEL_PADDING),
        )
        .height(Fill)
        .into()
    }

    /// A colour band's hue, saturation and lightness: a swatch for each band, the chosen one's
    /// sliders under them.
    fn band_controls<'a>(
        &'a self,
        grade: cannotcut_timeline::Grade,
        slider_row: &dyn Fn(GradeProperty) -> Element<'a, Message>,
    ) -> Element<'a, Message> {
        let swatches = (0..8).map(|band| {
            let [red, green, blue] = cannotcut_timeline::hue_color(BAND_HUES_SHOWN[band]);
            let face = Color::from_rgb(red, green, blue);
            let chosen = band == self.band_shown;
            let moved = grade.bands[band] != [0.0; 3];
            let ring = if chosen { theme::TEXT } else if moved { theme::accent() } else { Color::TRANSPARENT };
            hint(
                button(space().width(SWATCH).height(SWATCH))
                    .padding(0)
                    .style(move |_, _| button::Style {
                        background: Some(face.into()),
                        border: iced::Border {
                            color: ring,
                            width: 2.0,
                            radius: 4.0.into(),
                        },
                        ..button::Style::default()
                    })
                    .on_press(Message::BandChosen(band)),
                BAND_NAMES[band],
            )
        });
        let first = 16 + self.band_shown * 3;
        column![
            Row::with_children(swatches).spacing(6),
            Column::with_children((first..first + 3).map(|place| slider_row(GradeProperty(place)))).spacing(6),
        ]
        .spacing(8)
        .into()
    }

    /// Lift, gamma and gain: a wheel for each to drag its colour on, and their level sliders.
    fn wheel_controls<'a>(
        &'a self,
        grade: cannotcut_timeline::Grade,
        rows_of: &dyn Fn(Section) -> Element<'a, Message>,
    ) -> Element<'a, Message> {
        let pads = ["Lift", "Gamma", "Gain"].into_iter().enumerate().map(|(wheel, name)| {
            column![
                canvas(grade_widgets::WheelPad { grade, wheel })
                    .width(WHEEL_SIZE)
                    .height(WHEEL_SIZE),
                ui_text(name)
                    .size(theme::text_size(DETAIL_TEXT_SIZE))
                    .font(theme::small_font())
                    .color(theme::TEXT_DIM),
            ]
            .spacing(4)
            .align_x(Center)
            .into()
        });
        column![
            Row::with_children(pads).spacing(10),
            ui_text("Drag a wheel's dot towards a colour; double-click it to put it back.")
                .size(theme::text_size(DETAIL_TEXT_SIZE))
                .font(theme::small_font())
                .color(theme::TEXT_DIM),
            rows_of(Section::Wheels),
        ]
        .spacing(8)
        .into()
    }

    /// The curves: which one to bend, the curve itself, and a way to straighten it.
    fn curve_controls(&self, grade: cannotcut_timeline::Grade) -> Element<'_, Message> {
        let channel = self.curve_channel;
        let tabs = ["Master", "Red", "Green", "Blue"].into_iter().enumerate().map(|(index, name)| {
            let lit = index == channel;
            let bent = !grade.curves[index].is_straight();
            let words = if bent { format!("{name} \u{2022}") } else { name.to_string() };
            button(ui_text(words).size(theme::text_size(DETAIL_TEXT_SIZE)))
                .style(if lit { theme::on } else { theme::normal })
                .on_press(Message::CurveChannelChosen(index))
                .into()
        });
        let straight = {
            let mut made = grade;
            made.curves[channel] = cannotcut_timeline::ToneCurve::STRAIGHT;
            made
        };
        column![
            Row::with_children(tabs).spacing(6),
            canvas(grade_widgets::CurveEditor { grade, channel })
                .width(Fill)
                .height(CURVE_HEIGHT),
            row![
                button(theme::display("Straighten"))
                    .style(theme::normal)
                    .on_press_maybe((!grade.curves[channel].is_straight()).then_some(Message::GradeSet(straight))),
                ui_text("Drag a point; press to add one; double-click one to take it away.")
                    .size(theme::text_size(DETAIL_TEXT_SIZE))
                    .font(theme::small_font())
                    .color(theme::TEXT_DIM),
            ]
            .spacing(8)
            .align_y(Center),
        ]
        .spacing(8)
        .into()
    }

    /// The Effects tab: looks to give the selected clips, the one they have lit up.
    fn look_list(&self) -> Element<'_, Message> {
        let timeline = self.history.timeline();
        let current = self
            .selected_clip()
            .and_then(|id| timeline.clip(id))
            .filter(|(_, clip, _)| clip.media.title.is_none())
            .map(|(_, clip, _)| clip.grade);
        let can = !self.selected.is_empty();
        let looks = cannotcut_timeline::LOOKS.map(|(name, look)| {
            let lit = current == Some(look);
            let entry = row![icon(Icon::Effects, ENTRY_ICON_SIZE, theme::TEXT_DIM), ui_text(name)]
                .spacing(BAR_PADDING)
                .align_y(Center);
            button(entry)
                .width(Fill)
                .style(if lit { theme::on } else { theme::quiet })
                .on_press_maybe(can.then_some(Message::GradeChosen(look)))
                .into()
        });
        let about = if can {
            "Pick a look for the selected clips. Fine-tune it in the Colour tab of Details."
        } else {
            "Select clips, then pick a look for them. Fine-tune it in the Colour tab of Details."
        };
        column![
            ui_text(about)
                .size(theme::text_size(DETAIL_TEXT_SIZE))
                .font(theme::small_font())
                .color(theme::TEXT_DIM),
            Column::with_children(looks).spacing(2),
        ]
        .spacing(PANEL_PADDING)
        .padding(PANEL_PADDING)
        .into()
    }

    /// The Text tab: putting a text clip in at the playhead.
    fn text_list(&self) -> Element<'_, Message> {
        let add = button(labelled(Icon::Text, "Add text", theme::on_accent()))
            .style(theme::primary)
            .on_press(Message::TextAdded);
        let about = "Puts words over the picture at the playhead. Select the text clip to \
            change its words, face, size and colour; place it with Transform.";
        let import = button(labelled(Icon::Text, "Import captions (.srt, .vtt)", theme::ON_BUTTON))
            .on_press(Message::Subtitles(crate::subtitle_panel::SubtitleAction::ImportAsked));
        column![
            add,
            import,
            ui_text(about).size(theme::text_size(DETAIL_TEXT_SIZE)).font(theme::small_font()).color(theme::TEXT_DIM),
        ]
        .spacing(PANEL_PADDING)
        .padding(PANEL_PADDING)
        .into()
    }

    /// The Shapes tab: putting a box in at the playhead.
    fn shape_list(&self) -> Element<'_, Message> {
        let shape = |which: Icon, words: &'static str, plate: Plate| {
            button(labelled(which, words, theme::ON_BUTTON))
                .on_down(Message::ShapeGrabbed(plate, words.to_string()))
                .on_press(Message::ShapeAdded(plate))
                .into()
        };
        // As wide as it is high, whatever the film's shape.
        let (wide, high) = self.frame_shape();
        let square = 0.4 * high as f32 / wide.max(1) as f32;
        let plate = |width: f32, height: f32| Plate { width, height, round: [0.0; 4], hides: None }.within();
        let shapes = Row::with_children([
            shape(Icon::Shape, "Box", plate(square, 0.4)),
            shape(Icon::Circle, "Circle", Plate { round: [1.0; 4], ..plate(square, 0.4) }),
            shape(Icon::Shape, "Rectangle", plate(0.5, 0.3)),
            shape(Icon::Shape, "Background", plate(1.0, 1.0)),
            shape(Icon::Shape, "Blur", Plate { hides: Some(Hide::new(HideWay::Blur)), ..plate(0.3, 0.15) }),
            shape(Icon::Shape, "Pixels", Plate { hides: Some(Hide::new(HideWay::Pixels)), ..plate(0.3, 0.15) }),
        ])
        .spacing(8)
        .wrap()
        .vertical_spacing(8);
        let about = "Click one, or drag it onto the picture or a track. Covers something in the picture, or goes behind text; Blur and Pixels hide what is under them. Its size, colour \
            and the roundness of each corner are in Details; drag it into place in the viewer, \
            holding Shift at a corner to keep its proportions. Clicked, it goes right above the main track; Blur and Pixels, or any dropped on the picture, on top of everything.";
        column![
            shapes,
            ui_text(about).size(theme::text_size(DETAIL_TEXT_SIZE)).font(theme::small_font()).color(theme::TEXT_DIM),
        ]
        .spacing(PANEL_PADDING)
        .padding(PANEL_PADDING)
        .into()
    }

    /// One of a clip's colours, `color` now: the wheel's button, the eyedropper, ready colours and one
    /// typed; and with the wheel open, that, its sliders and the colour's red, green and blue.
    fn color_controls(&self, clip: ClipId, ink: Ink, color: [u8; 3]) -> Element<'_, Message> {
        let [red, green, blue] = color;
        let (open, picking) = (self.wheel_open == Some(ink), self.color_picking == Some(ink));
        let small = |words: &'static str| {
            ui_text(words)
                .size(theme::text_size(DETAIL_TEXT_SIZE))
                .font(theme::small_font())
                .color(theme::TEXT_DIM)
        };
        let tool = |which: Icon, on: bool, message: Message| {
            let ink = if on { theme::on_accent() } else { theme::TEXT };
            button(icon(which, 16.0, ink))
                .padding(3)
                .style(if on { theme::on } else { theme::quiet })
                .on_press(message)
        };
        let wheel = tool(Icon::ColorWheel, open, Message::ColorWheelToggled(ink));
        let pick = tool(Icon::ColorPicker, picking, Message::ColorPicking((!picking).then_some(ink)));
        let typed = self.color_typed.as_ref().filter(|(typing, typed, _)| (*typing, *typed) == (clip, ink));
        let hex = typed.map_or_else(|| format!("#{red:02x}{green:02x}{blue:02x}"), |(.., typed)| typed.clone());
        let own = iced::widget::text_input("#rrggbb", &hex)
            .on_input(move |typed| Message::ColorTyped(clip, ink, typed))
            .font(theme::body_font())
            .size(theme::text_size(DETAIL_TEXT_SIZE))
            .padding([3, 6])
            .width(84);
        let mut choices: Vec<Element<'_, Message>> = vec![
            hint(wheel, "Colour wheel"),
            hint(pick, "Eyedropper: press anywhere in the window to take the colour there (Esc to stop)"),
        ];
        choices.extend(color_swatches(ink, color));
        choices.push(hint(own, "Any colour, as #rrggbb"));
        let choices = Row::with_children(choices).spacing(6).align_y(Center).wrap().vertical_spacing(6);
        let mut all = column![row![small("Colour").width(DETAIL_LABEL_WIDTH), choices].spacing(8)].spacing(10);
        if open {
            let hsv = crate::color_wheel::chosen([red, green, blue], self.wheel_color);
            let value = |key: NumberKey, shown: String| {
                number_box(key, shown, self.number_draft.as_ref(), TRANSFORM_VALUE_WIDTH)
            };
            let line = |words: &'static str, at: usize, key: NumberKey| {
                let slider = iced::widget::slider(0.0..=1.0, hsv[at], move |value| {
                    let mut made = hsv;
                    made[at] = value;
                    Message::ColorChanged(ink, made)
                })
                .step(0.005_f32)
                .on_release(Message::ColorReleased(ink));
                row![small(words).width(DETAIL_LABEL_WIDTH), slider, value(key, format!("{:.0}%", hsv[at] * 100.0))]
                    .spacing(8)
                    .align_y(Center)
            };
            let channel = |words: &'static str, key: NumberKey, now: u8| {
                row![small(words), value(key, now.to_string())].spacing(6).align_y(Center)
            };
            let wheel = canvas(crate::color_wheel::ColorWheel { ink, hsv }).width(COLOR_WHEEL).height(COLOR_WHEEL);
            let channels = column![
                channel("R", NumberKey::Channel(ink, 0), red),
                channel("G", NumberKey::Channel(ink, 1), green),
                channel("B", NumberKey::Channel(ink, 2), blue),
            ]
            .spacing(8)
            .align_x(iced::alignment::Horizontal::Right);
            all = all
                .push(row![space().width(DETAIL_LABEL_WIDTH), wheel, channels].spacing(12).align_y(Center))
                .push(line("Saturation", 1, NumberKey::Saturation(ink)))
                .push(line("Brightness", 2, NumberKey::Brightness(ink)));
        }
        all.into()
    }

    /// The colour of words or a shape.
    fn fill_controls(&self, clip: ClipId, title: &Title) -> Element<'_, Message> {
        // As it is dragged, before that is an edit.
        let [red, green, blue, _] = (self.title_drag.as_ref().and(self.preview.as_ref()))
            .and_then(|preview| Some(preview.timeline.clip(clip)?.1.media.title.as_ref()?.color))
            .unwrap_or(title.color);
        self.color_controls(clip, Ink::Fill, [red, green, blue])
    }

    /// Whether a text clip's words light up as they are spoken, and in what colour.
    fn highlight_controls(&self, clip: ClipId, title: &Title) -> Element<'_, Message> {
        // As its colour is dragged, before that is an edit.
        let dragged = (self.title_drag.as_ref().and(self.preview.as_ref()))
            .and_then(|preview| preview.timeline.clip(clip)?.1.media.title.as_ref()?.highlight.as_ref());
        let highlight = dragged.or(title.highlight.as_ref());
        let on = highlight.is_some_and(|highlight| highlight.on);
        let small = |words: String| {
            ui_text(words).size(theme::text_size(DETAIL_TEXT_SIZE)).font(theme::small_font()).color(theme::TEXT_DIM)
        };
        let switch = button(ui_text(if on { "On" } else { "Off" }).size(theme::text_size(DETAIL_TEXT_SIZE)))
            .padding([4, 8])
            .style(if on { theme::on } else { theme::normal })
            .on_press(Message::HighlightSet(!on));
        let mut rows = column![
            row![
                small("Spoken word".to_string()).width(DETAIL_LABEL_WIDTH),
                hint(switch, "Lights up each word in a colour of its own as it is spoken"),
            ]
            .spacing(8)
            .align_y(Center),
        ]
        .spacing(8);
        if let Some(highlight) = highlight.filter(|highlight| highlight.on) {
            let timed = highlight.starts.len() == title.text.split_whitespace().count() && !highlight.starts.is_empty();
            let about = if timed {
                "Each word has a time of its own."
            } else {
                "The words share the line's time, longer ones more of it. Captions with word times (.vtt, or Whisper's .srt) are exact."
            };
            rows = rows.push(self.color_controls(clip, Ink::Spoken, highlight.color)).push(small(about.to_string()));
        }
        rows.into()
    }

    /// A shape's size, colour and corners.
    fn shape_controls(&self, clip: ClipId, title: &Title, plate: Plate) -> Element<'_, Message> {
        // As its slider is dragged, before that is an edit.
        let plate = (self.title_drag.as_ref().and(self.preview.as_ref()))
            .and_then(|preview| preview.timeline.clip(clip)?.1.media.title.as_ref()?.plate)
            .unwrap_or(plate);
        let line = |words: &'static str, value: f32, key: NumberKey, make: Box<dyn Fn(f32) -> Plate>| {
            let least = if matches!(key, NumberKey::PlateRound(_)) { 0.0 } else { *Plate::SIDES.start() };
            row![
                ui_text(words)
                    .size(theme::text_size(DETAIL_TEXT_SIZE))
                    .font(theme::small_font())
                    .color(theme::TEXT_DIM)
                    .width(DETAIL_LABEL_WIDTH),
                iced::widget::slider(least..=1.0, value, move |value| Message::PlateChanged(make(value)))
                    .step(0.005_f32)
                    .on_release(Message::TitleSizeReleased),
                number_box(key, format!("{:.0}%", value * 100.0), self.number_draft.as_ref(), TRANSFORM_VALUE_WIDTH),
            ]
            .spacing(8)
            .align_y(Center)
        };
        let mean = plate.round.iter().sum::<f32>() / 4.0;
        let linked = self.corners_linked;
        let corner = |words, at: usize| {
            line(words, plate.round[at], NumberKey::PlateRound(Some(at)), Box::new(move |value| {
                let mut made = plate;
                if linked {
                    made.round = [value; 4];
                } else {
                    made.round[at] = value;
                }
                made
            }))
        };
        let link = button(icon(
            if linked { Icon::Linked } else { Icon::Unlinked },
            KEY_ICON_SIZE,
            if linked { theme::accent() } else { theme::TEXT_DIM },
        ))
        .padding([2, 3])
        .style(theme::quiet)
        .on_press(Message::CornerLinkToggled);
        let link = hint(link, if linked {
            "Linked: all corners change together. Tap to change each on its own"
        } else {
            "Not linked: each corner on its own. Tap to change them together"
        });
        let ways = [None, Some(HideWay::Blur), Some(HideWay::Pixels)].map(|way| {
            let words = match way {
                None => "Colour",
                Some(HideWay::Blur) => "Blur",
                Some(HideWay::Pixels) => "Pixels",
            };
            let hides = way.map(|way| Hide { way, ..plate.hides.unwrap_or(Hide::new(way)) });
            button(ui_text(words).size(theme::text_size(DETAIL_TEXT_SIZE)))
                .padding([4, 8])
                .style(if way == plate.hides.map(|hide| hide.way) { theme::on } else { theme::quiet })
                .on_press(Message::PlateFilled(Plate { hides, ..plate }))
                .into()
        });
        let fill: Element<'_, Message> = match plate.hides {
            None => self.fill_controls(clip, title),
            Some(hide) => {
                let small = |words: String| {
                    ui_text(words).size(theme::text_size(DETAIL_TEXT_SIZE)).font(theme::small_font()).color(theme::TEXT_DIM)
                };
                let strength = iced::widget::slider(Hide::SIZES, hide.size, move |size| {
                    Message::PlateChanged(Plate { hides: Some(Hide { size, ..hide }), ..plate })
                })
                .step(0.005_f32)
                .on_release(Message::TitleSizeReleased);
                column![
                    row![
                        small("Strength".to_string()).width(DETAIL_LABEL_WIDTH),
                        strength,
                        small(format!("{:.0}%", hide.size * 100.0)).width(TRANSFORM_VALUE_WIDTH),
                    ]
                    .spacing(8)
                    .align_y(Center),
                    small("For a password or an address a box in one colour is safest.".to_string()),
                ]
                .spacing(8)
                .into()
            }
        };
        column![
            section("Shape".to_string()),
            line("Width", plate.width, NumberKey::PlateWidth, Box::new(move |width| Plate { width, ..plate })),
            line("Height", plate.height, NumberKey::PlateHeight, Box::new(move |height| Plate { height, ..plate })),
            Row::with_children(ways).spacing(4),
            fill,
            rule(),
            row![section("Round corners".to_string()), link].spacing(6).align_y(Center),
            line("All", mean, NumberKey::PlateRound(None), Box::new(move |value| Plate { round: [value; 4], ..plate })),
            corner("Top left", 0),
            corner("Top right", 1),
            corner("Bottom left", 3),
            corner("Bottom right", 2),
        ]
        .spacing(8)
        .into()
    }

    /// The selected text clip's words and how they look.
    fn title_controls(&self, title: &Title) -> Element<'_, Message> {
        let label = |words: &'static str| {
            ui_text(words)
                .size(theme::text_size(DETAIL_TEXT_SIZE))
                .font(theme::small_font())
                .color(theme::TEXT_DIM)
                .width(DETAIL_LABEL_WIDTH)
        };
        // Several lines: Enter starts a new one.
        let words: Element<'_, Message> = match &self.title_editor {
            Some((_, content)) => text_editor(content)
                .placeholder("Words")
                .font(theme::body_font())
                .on_action(Message::TitleEdited)
                .size(theme::text_size(DETAIL_TEXT_SIZE + 2.0))
                .height(iced::Length::Shrink)
                .into(),
            None => ui_text(title.text.clone()).into(),
        };
        // Each has its own.
        let words = (self.selected.len() == 1).then(|| row![label("Words"), words].spacing(8));
        let faces = TitleFont::ALL.map(|font| {
            let lit = title.font == font;
            button(ui_text(font.name().to_string()).size(theme::text_size(DETAIL_TEXT_SIZE)))
                .padding([4, 8])
                .style(if lit { theme::on } else { theme::quiet })
                .on_press(Message::TitleFontChosen(font))
                .into()
        });
        // Or any face on this computer, found by typing part of its name.
        let installed = match &title.font {
            TitleFont::Installed(name) => Some(name.clone()),
            _ => None,
        };
        let missing = installed.as_ref().is_some_and(|name| {
            cannotcut_export::installed_font(name).is_none() && !self.installed_fonts.options().is_empty()
        });
        let placeholder = if self.installed_fonts.options().is_empty() {
            "Looking through installed fonts…"
        } else {
            "Installed font: type to search"
        };
        let picker = combo_box(&self.installed_fonts, placeholder, installed.as_ref(), |name| {
            Message::TitleFontChosen(TitleFont::Installed(name))
        })
        .font(theme::body_font())
        .size(theme::text_size(DETAIL_TEXT_SIZE))
        .padding([4, 8])
        // The arrow the other lists have, as this opens one too.
        .icon(iced::widget::text_input::Icon {
            font: <iced::Renderer as iced::advanced::text::Renderer>::ICON_FONT,
            code_point: <iced::Renderer as iced::advanced::text::Renderer>::ARROW_DOWN_ICON,
            size: None,
            spacing: 8.0,
            side: iced::widget::text_input::Side::Right,
        })
        .width(Fill);
        let mut installed_row = column![picker].spacing(4);
        if let Some(name) = installed.as_ref().filter(|_| missing) {
            let small = |words: &'static str| ui_text(words).size(theme::text_size(DETAIL_TEXT_SIZE));
            let copy = button(small("Copy name"))
                .padding([4, 8])
                .style(theme::quiet)
                .on_press(Message::FontNameCopied(name.clone()));
            let search = button(small("Search the web"))
                .padding([4, 8])
                .style(theme::quiet)
                .on_press(Message::FontSearched(name.clone()));
            installed_row = installed_row
                .push(
                    ui_text("Not installed here: drawn in Oswald until it is.")
                        .size(theme::text_size(DETAIL_TEXT_SIZE))
                        .font(theme::small_font())
                        .color(theme::TEXT_DIM),
                )
                .push(
                    row![
                        hint(copy, "Copy the font's name, to look for it or ask for it"),
                        hint(search, "Look the font up in your web browser"),
                    ]
                    .spacing(4),
                );
        }
        let size = self
            .title_drag
            .as_ref()
            .and_then(|_| self.preview.as_ref())
            .and_then(|preview| preview.timeline.clip(self.selected_clip()?))
            .and_then(|(_, clip, _)| clip.media.title.as_ref().map(|title| title.size))
            .unwrap_or(title.size);
        let slider = iced::widget::slider(Title::SIZES, size, Message::TitleSizeChanged)
            .step(0.005_f32)
            .on_release(Message::TitleSizeReleased);
        // As its slider is dragged, like the size.
        let wrap = self
            .title_drag
            .as_ref()
            .and_then(|_| self.preview.as_ref())
            .and_then(|preview| preview.timeline.clip(self.selected_clip()?))
            .and_then(|(_, clip, _)| clip.media.title.as_ref().map(|title| title.wrap))
            .unwrap_or(title.wrap);
        let switch = hint(
            button(ui_text(if wrap.is_some() { "On" } else { "Off" }).size(theme::text_size(DETAIL_TEXT_SIZE)))
                .padding([4, 8])
                .style(if wrap.is_some() { theme::on } else { theme::normal })
                .on_press(Message::TitleWrapSet(wrap.is_none())),
            "Whether long lines go on in the next, kept within this much of the frame's width",
        );
        let mut wrap_row = row![label("Wrap"), switch].spacing(8).align_y(Center);
        if let Some(width) = wrap {
            wrap_row = wrap_row
                .push(
                    iced::widget::slider(Title::WRAPS, width, Message::TitleWrapChanged)
                        .step(0.01_f32)
                        .on_release(Message::TitleSizeReleased),
                )
                .push(number_box(NumberKey::TitleWrap, format!("{:.0}%", width * 100.0), self.number_draft.as_ref(), TRANSFORM_VALUE_WIDTH));
        }
        let wrap = wrap_row;
        let color = self.selected_clip().map(|clip| self.fill_controls(clip, title));
        let highlight = self.selected_clip().map(|clip| self.highlight_controls(clip, title));
        let look = column![
            row![label("Face"), Row::with_children(faces).spacing(4)].spacing(8).align_y(Center),
            row![label(""), installed_row].spacing(8).align_y(Center),
            row![
                label("Size"),
                slider,
                number_box(NumberKey::TitleSize, format!("{:.0}%", size * 100.0), self.number_draft.as_ref(), TRANSFORM_VALUE_WIDTH),
            ]
            .spacing(8)
            .align_y(Center),
            wrap,
        ]
        .spacing(8);
        column![section("Text".to_string())].push(words).push(look).push(color).push(highlight)
        .spacing(8)
        .into()
    }

    /// The ways a clip can come in over the one before it, or go out, by the switch on top: the
    /// user's own first, then the built-in ones by group. Picking one gives it to the selected
    /// clip.
    fn transition_list(&self) -> Element<'_, Message> {
        let edge = self.transition_edge;
        let chosen = self
            .clip_at_playhead()
            .and_then(|(clip, ..)| crate::way_at(clip, edge))
            .map(|way| way.recipe);
        let can = self.selected_clip().is_some();
        let entry = |name: String, recipe: Recipe| -> Element<'_, Message> {
            let lit = chosen == Some(recipe);
            let grabbed = Message::TransitionGrabbed(recipe, name.clone());
            let words = row![
                icon(Icon::Transitions, ENTRY_ICON_SIZE, theme::TEXT_DIM),
                ui_text(name).wrapping(text::Wrapping::None),
            ]
            .spacing(BAR_PADDING)
            .align_y(Center);
            button(words)
                .width(Fill)
                .style(if lit { theme::on } else { theme::quiet })
                .on_down(grabbed)
                .on_press(Message::TransitionChosen(recipe))
                .into()
        };
        let heading = |words: &str| -> Element<'_, Message> {
            ui_text(words.to_string())
                .size(theme::text_size(DETAIL_TEXT_SIZE))
                .font(theme::small_font())
                .color(theme::TEXT_DIM)
                .into()
        };
        let about = match (can, edge) {
            (true, ClipEdge::Start) => {
                "Drag one onto a crossfade or a cut, or pick how the selected clip comes in over the \
                 clip before it. Change it, and keep your own, in Details."
            }
            (true, ClipEdge::End) => {
                "Pick how the selected clip goes out, or drag one onto the end of a clip with \
                 nothing right after it. Change it, and keep your own, in Details."
            }
            (false, ClipEdge::Start) => {
                "Drag one onto a crossfade or a cut in the timeline. Push two clips into each other \
                 there to crossfade them."
            }
            (false, ClipEdge::End) => {
                "Drag one onto the end of a clip with nothing right after it, or select a clip and \
                 pick how it goes out."
            }
        };
        let switch = tab_row([
            ("Coming in", edge == ClipEdge::Start, Message::TransitionEdge(ClipEdge::Start)),
            ("Going out", edge == ClipEdge::End, Message::TransitionEdge(ClipEdge::End)),
        ]);
        let mut list = column![
            switch,
            ui_text(about)
                .size(theme::text_size(DETAIL_TEXT_SIZE))
                .font(theme::small_font())
                .color(theme::TEXT_DIM),
        ]
        .spacing(4);
        let own = &self.settings.transition_presets;
        if !own.is_empty() {
            list = list.push(heading("My presets"));
            for (place, (name, recipe)) in own.iter().enumerate() {
                let forget = hint(
                    icon_button(Icon::Delete, theme::TEXT_DIM)
                        .style(theme::quiet)
                        .on_press(Message::PresetDeleted(place)),
                    "Forget this preset",
                );
                list = list.push(row![entry(name.clone(), *recipe), forget].align_y(Center));
            }
        }
        for group in GROUPS {
            list = list.push(heading(group));
            for preset in presets().iter().filter(|preset| preset.group == group) {
                list = list.push(entry(way_name(preset.name, edge), preset.recipe));
            }
        }
        // Too many to fit: they scroll.
        scrollable(list.padding(PANEL_PADDING)).height(Fill).into()
    }

    /// The selected clip's way in, or out: which, how long, each of its settings, the way to
    /// keep it under a name, or none.
    fn transition_controls(&self, clip: &Clip, edge: ClipEdge) -> Element<'_, Message> {
        let goes = edge == ClipEdge::End;
        let heading = if goes { "Transition out" } else { "Transition in" };
        let mut rows = column![section(heading.to_string())].spacing(8);
        let about = |words: &'static str| {
            ui_text(words).size(theme::text_size(DETAIL_TEXT_SIZE)).font(theme::small_font()).color(theme::TEXT_DIM)
        };
        let Some(way) = crate::way_at(clip, edge) else {
            let none = if goes {
                "Cuts straight out. Pick one under Going out in the Transitions tab."
            } else {
                "Cuts straight in. Pick a transition in the Transitions tab."
            };
            return rows.push(about(none)).into();
        };
        let timeline = self.history.timeline();
        let met = goes && timeline.clip(clip.id).and_then(|(track, ..)| timeline.track(track)).is_some_and(|track| {
            track.ways().any(|(_, seen, _, way_out)| seen.id == clip.id && way_out.is_none())
        });
        if met {
            rows = rows.push(about("Not seen now: the next clip comes in over this one by its own transition."));
        }
        let rate = self.history.timeline().rate().as_f64() as f32;
        let frames = self.transition_drag.filter(|(at, _)| *at == edge).map_or(way.duration.min(clip.duration), |(_, frames)| frames);
        let seconds = frames as f32 / rate;
        let most = (clip.duration as f32 / rate).max(1.0 / rate);
        let range = 1.0 / rate..=most.min(MOST_TRANSITION_SECONDS);
        let slider = iced::widget::slider(range, seconds, move |seconds| Message::TransitionLengthChanged(edge, seconds))
        .step(1.0 / rate)
        .on_release(Message::TransitionLengthReleased);
        let recipe = self.recipe_drag.filter(|(at, _)| *at == edge).map_or(way.recipe, |(_, recipe)| recipe);
        let own_name = self
            .settings
            .transition_presets
            .iter()
            .find(|(_, kept)| *kept == recipe)
            .map(|(name, _)| name.clone());
        rows = rows.push(ui_text(own_name.unwrap_or_else(|| way_name(&recipe.name(), edge))));
        let label = |words: &'static str| {
            ui_text(words)
                .size(theme::text_size(DETAIL_TEXT_SIZE))
                .font(theme::small_font())
                .color(theme::TEXT_DIM)
                .width(DETAIL_LABEL_WIDTH)
        };
        let draft = self.number_draft.clone();
        let value = move |key: NumberKey, words: String| number_box(key, words, draft.as_ref(), TRANSFORM_VALUE_WIDTH);
        let line = |words: &'static str, control: Element<'static, Message>| -> Element<'static, Message> {
            row![label(words), control].spacing(8).align_y(Center).into()
        };
        let dragged = |words: &'static str,
                       key: NumberKey,
                       range: std::ops::RangeInclusive<f32>,
                       now: f32,
                       shown: String,
                       make: fn(Recipe, f32) -> Recipe|
         -> Element<'static, Message> {
            row![
                label(words),
                iced::widget::slider(range, now, move |value| {
                    Message::TransitionRecipeChanged(edge, make(recipe, value))
                })
                .step(0.01f32)
                .on_release(Message::TransitionRecipeReleased),
                value(key, shown),
            ]
            .spacing(8)
            .align_y(Center)
            .into()
        };
        rows = rows.push(
            row![label("Length"), slider, value(NumberKey::TransitionLength(edge), format!("{seconds:.2} s"))]
                .spacing(8)
                .align_y(Center),
        );
        rows = rows.push(line(
            "Motion",
            recipe_choice(&Motion::ALL, recipe.motion, edge, recipe, |recipe, motion| Recipe { motion, ..recipe }),
        ));
        rows = rows.push(line(
            "Shape",
            recipe_choice(&Shape::ALL, recipe.shape, edge, recipe, |recipe, shape| Recipe { shape, ..recipe }),
        ));
        if recipe.motion.has_side() || recipe.shape.has_side() {
            rows = rows.push(line(
                if goes { "Goes out" } else { "Comes in" },
                recipe_choice(&From::ALL, recipe.from, edge, recipe, |recipe, from| Recipe { from, ..recipe }),
            ));
        }
        if recipe.shape != Shape::None {
            rows = rows.push(dragged(
                "Edge",
                NumberKey::Softness(edge),
                0.0..=1.0,
                recipe.softness,
                format!("{:.0}%", recipe.softness * 100.0),
                |recipe, softness| Recipe { softness, ..recipe },
            ));
        }
        let fades = button(
            ui_text(match (recipe.dissolve, goes) {
                (true, false) => "Fades in",
                (true, true) => "Fades out",
                (false, _) => "Doesn't fade",
            })
                .size(theme::text_size(DETAIL_TEXT_SIZE)),
        )
        .style(if recipe.dissolve { theme::on } else { theme::normal })
        .on_press(Message::TransitionRecipeSet(edge, Recipe {
            dissolve: !recipe.dissolve,
            ..recipe
        }));
        rows = rows.push(line("Fade", fades.into()));
        rows = rows.push(line(
            "Dip",
            recipe_choice(&Dip::ALL, recipe.dip, edge, recipe, |recipe, dip| Recipe { dip, ..recipe }),
        ));
        rows = rows.push(dragged(
            "Flash",
            NumberKey::Flash(edge),
            0.0..=1.0,
            recipe.flash,
            format!("{:.0}%", recipe.flash * 100.0),
            |recipe, flash| Recipe { flash, ..recipe },
        ));
        rows = rows.push(dragged(
            "Blur",
            NumberKey::TransitionBlur(edge),
            0.0..=MOST_BLUR,
            recipe.blur,
            format!("{:.0}%", recipe.blur / MOST_BLUR * 100.0),
            |recipe, blur| Recipe { blur, ..recipe },
        ));
        rows = rows.push(line(
            "Speed",
            recipe_choice(&Ease::ALL, recipe.ease, edge, recipe, |recipe, ease| Recipe { ease, ..recipe }),
        ));
        // What is typed for the other end of the clip is not for this one.
        let typed = if self.preset_name.0 == edge { self.preset_name.1.as_str() } else { "" };
        let named = !typed.trim().is_empty();
        let name = iced::widget::text_input("Name it to keep it", typed)
            .on_input(move |name| Message::PresetNameChanged(edge, name))
            .on_submit_maybe(named.then_some(Message::PresetSaved))
            .font(theme::body_font())
            .size(theme::text_size(DETAIL_TEXT_SIZE))
            .padding([4, 8]);
        let keep = button(theme::display("Save as preset"))
            .style(theme::normal)
            .on_press_maybe(named.then_some(Message::PresetSaved));
        rows = rows.push(row![name, keep].spacing(8).align_y(Center));
        rows.push(
            button(theme::display("Remove"))
                .style(theme::normal)
                .on_press(Message::TransitionRemoved(edge)),
        )
        .into()
    }

    /// Sliders placing the clip's picture in the frame, over the tracks below it: each with a
    /// diamond to key it at the playhead, and the way to its keyframes either side while it
    /// has some.
    fn transform_controls(&self, clip: &Clip) -> Element<'_, Message> {
        let offset = self
            .clip_at_playhead()
            .map_or(0, |(_, _, offset)| offset);
        let now = self
            .transform_drag
            .as_ref()
            .map_or_else(|| clip.transform_at(offset), |(transform, _)| *transform);
        let here = clip.source_at(offset);
        let linked = self.scale_linked;
        let percent = |share: f32| format!("{:.0}%", share * 100.0);
        let degrees = |value: f32| format!("{value:.0}°");
        let line = |property: Property, label: &'static str, range, step, shown: String| {
            let keying = Keying {
                keyed: clip.keyframes.is_keyed(property),
                here: clip.keyframes.key_at(property, here).is_some(),
                before: self.next_key(Some(property), false).is_some(),
                after: self.next_key(Some(property), true).is_some(),
            offered: self.selected.len() == 1,
            };
            transform_row(property, label, range, step, now, shown, keying, linked, self.number_draft.as_ref())
        };
        let skew = -Transform::MOST_SKEW..=Transform::MOST_SKEW;
        let scale = Transform::LEAST_SCALE..=gizmo::MOST_SCALE;
        let link = button(
            row![
                icon(
                    if linked { Icon::Linked } else { Icon::Unlinked },
                    KEY_ICON_SIZE,
                    if linked { theme::accent() } else { theme::TEXT_DIM },
                ),
                ui_text(if linked {
                    "Width and height together"
                } else {
                    "Width and height apart"
                })
                .size(theme::text_size(DETAIL_TEXT_SIZE))
                .font(theme::small_font())
                .color(theme::TEXT_DIM),
            ]
            .spacing(6)
            .align_y(Center),
        )
        .padding([2, 3])
        .style(theme::quiet)
        .on_press(Message::ScaleLinkToggled);
        let rows: Vec<Element<'_, Message>> = vec![
            line(Property::X, "Position X", -1.0..=1.0, 0.005, percent(now.x)),
            line(Property::Y, "Position Y", -1.0..=1.0, 0.005, percent(now.y)),
            line(Property::ScaleX, "Scale X", scale.clone(), 0.01, percent(now.scale_x)),
            line(Property::ScaleY, "Scale Y", scale, 0.01, percent(now.scale_y)),
            link.into(),
            line(Property::Rotation, "Rotation", -180.0..=180.0, 1.0, degrees(now.rotation)),
            line(Property::SkewX, "Skew X", skew.clone(), 1.0, degrees(now.skew_x)),
            line(Property::SkewY, "Skew Y", skew, 1.0, degrees(now.skew_y)),
            line(Property::Opacity, "Opacity", 0.0..=1.0, 0.01, percent(now.opacity)),
        ];
        let untouched = clip.keyframes.is_empty() && clip.transform.is_identity();
        let reset = button(theme::display("Reset"))
            .style(theme::normal)
            .on_press_maybe((!untouched).then_some(Message::TransformReset));
        let fill = hint(
            button(theme::display("Fill")).style(theme::normal).on_press(Message::FillFrame),
            "Make it just large enough to fill the frame; move it with X and Y",
        );
        // The way to the keyframes either side, of whichever property.
        let step = |which: Icon, forward: bool, words: &'static str| {
            hint(
                key_button(which, ink(self.next_key(None, forward).is_some()))
                    .on_press_maybe(
                        self.next_key(None, forward)
                            .map(|_| Message::KeyStepped(None, forward)),
                    ),
                words,
            )
        };
        let keyed = Property::ALL
            .iter()
            .filter(|property| clip.keyframes.is_keyed(**property))
            .count();
        let about = match keyed {
            0 => "Click a diamond to key that value here; key it again elsewhere to move it \
                  over time. Or drag the picture's handles in the viewer."
                .to_string(),
            1 => "1 value keyed: changing it here keys it at the playhead.".to_string(),
            count => format!("{count} values keyed: changing them here keys them at the playhead."),
        };
        let heading = row![
            section("Transform".to_string()),
            space().width(Fill),
            step(Icon::Previous, false, "Previous keyframe"),
            step(Icon::Next, true, "Next keyframe"),
            fill,
            reset,
        ]
        .spacing(4)
        .align_y(Center);
        column![
            heading,
            ui_text(about)
                .size(theme::text_size(DETAIL_TEXT_SIZE))
                .font(theme::small_font())
                .color(theme::TEXT_DIM),
        ]
        .extend(rows)
        .spacing(8)
        .into()
    }

    /// The selected clip's shadows and lines: a drop shadow, an outline, an inner line and an
    /// inner shadow, and for words a backdrop, each turned on with its colour, and its numbers keyable as the transform's.
    fn style_controls(&self, clip: &Clip) -> Element<'_, Message> {
        let offset = self.clip_at_playhead().map_or(0, |(_, _, offset)| offset);
        let now = self
            .style_drag
            .as_ref()
            .map_or_else(|| clip.style_at(offset), |(style, _)| *style);
        let here = clip.source_at(offset);
        let keying = |property: StyleProperty| Keying {
            keyed: clip.style_keys.is_keyed(property),
            here: clip.style_keys.key_at(property, here).is_some(),
            before: self.next_style_key(property, false).is_some(),
            after: self.next_style_key(property, true).is_some(),
            offered: self.selected.len() == 1,
        };
        let percent = |share: f32| format!("{:.0}%", share * 100.0);
        // Sizes are shares of the frame's height, shown as such to a tenth of a percent.
        let size = |share: f32| format!("{:.1}%", share * 100.0);
        let degrees = |angle: f32| format!("{angle:.0}°");
        let line = |property: StyleProperty, label: &'static str, shown: String| {
            style_row(property, label, now, shown, keying(property), self.number_draft.as_ref())
        };
        let switch = |on: bool, make: fn(Style, bool) -> Style| -> Element<'_, Message> {
            button(ui_text(if on { "On" } else { "Off" }).size(theme::text_size(DETAIL_TEXT_SIZE)))
                .style(if on { theme::on } else { theme::normal })
                .on_press(Message::StyleSet(make(now, !on)))
                .into()
        };
        let swatches = |ink: Ink, color: [u8; 3]| self.color_controls(clip.id, ink, color);
        let heading = |words: &'static str, on: Element<'static, Message>| -> Element<'static, Message> {
            row![section(words.to_string()), space().width(Fill), on]
                .align_y(Center)
                .into()
        };
        let aims = self.aim_choices(clip.id);
        let aim_list = |aim: Aim, make: fn(Style, Aim) -> Style| -> Element<'_, Message> {
            let chosen = aims.iter().find(|choice| choice.aim() == aim).cloned();
            row![
                ui_text("Direction from")
                    .size(theme::text_size(DETAIL_TEXT_SIZE))
                    .font(theme::small_font())
                    .color(theme::TEXT_DIM)
                    .width(DETAIL_LABEL_WIDTH),
                pick_list(aims.clone(), chosen, move |picked: AimChoice| {
                    Message::StyleSet(make(now, picked.aim()))
                })
                .font(theme::body_font())
                .text_size(theme::text_size(DETAIL_TEXT_SIZE))
                .width(Fill),
            ]
            .spacing(8)
            .align_y(Center)
            .into()
        };

        let mut rows = column![
            ui_text(
                "Shadows and lines follow the picture's shape: the letters of words, otherwise \
                 its rectangle. Sizes are shares of the frame's height."
            )
            .size(theme::text_size(DETAIL_TEXT_SIZE))
            .font(theme::small_font())
            .color(theme::TEXT_DIM),
        ]
        .spacing(8);

        let shadow = now.shadow;
        rows = rows.push(heading(
            "Drop shadow",
            switch(shadow.on, |mut style, on| {
                style.shadow.on = on;
                style
            }),
        ));
        if shadow.on {
            rows = rows
                .push(swatches(Ink::Shadow, shadow.color))
                .push(line(StyleProperty::ShadowOpacity, "Opacity", percent(shadow.opacity)))
                .push(line(StyleProperty::ShadowDistance, "Distance", size(shadow.distance)))
                .push(line(StyleProperty::ShadowRadius, "Radius", size(shadow.radius)))
                .push(line(StyleProperty::ShadowBlur, "Blur", size(shadow.blur)))
                .push(aim_list(shadow.aim, |mut style, aim| {
                    style.shadow.aim = aim;
                    style
                }));
            if shadow.aim == Aim::Own {
                rows = rows.push(line(StyleProperty::ShadowAngle, "Direction", degrees(shadow.angle)));
            }
        }

        rows = rows.push(rule());
        let outline = now.outline;
        rows = rows.push(heading(
            "Outline",
            switch(outline.on, |mut style, on| {
                style.outline.on = on;
                style
            }),
        ));
        if outline.on {
            rows = rows
                .push(swatches(Ink::Outline, outline.color))
                .push(line(StyleProperty::OutlineOpacity, "Opacity", percent(outline.opacity)))
                .push(line(StyleProperty::OutlineWidth, "Width", size(outline.width)));
        }

        rows = rows.push(rule());
        let inner_line = now.inner_line;
        rows = rows.push(heading(
            "Inner line",
            switch(inner_line.on, |mut style, on| {
                style.inner_line.on = on;
                style
            }),
        ));
        if inner_line.on {
            rows = rows
                .push(swatches(Ink::InnerLine, inner_line.color))
                .push(line(StyleProperty::InnerLineOpacity, "Opacity", percent(inner_line.opacity)))
                .push(line(StyleProperty::InnerLineWidth, "Width", size(inner_line.width)));
        }

        rows = rows.push(rule());
        let inner = now.inner_shadow;
        rows = rows.push(heading(
            "Inner shadow",
            switch(inner.on, |mut style, on| {
                style.inner_shadow.on = on;
                style
            }),
        ));
        if inner.on {
            rows = rows
                .push(swatches(Ink::InnerShadow, inner.color))
                .push(line(StyleProperty::InnerShadowOpacity, "Opacity", percent(inner.opacity)))
                .push(line(StyleProperty::InnerShadowDistance, "Distance", size(inner.distance)))
                .push(line(StyleProperty::InnerShadowRadius, "Radius", size(inner.radius)))
                .push(line(StyleProperty::InnerShadowBlur, "Blur", size(inner.blur)))
                .push(aim_list(inner.aim, |mut style, aim| {
                    style.inner_shadow.aim = aim;
                    style
                }));
            if inner.aim == Aim::Own {
                rows = rows.push(line(StyleProperty::InnerShadowAngle, "Direction", degrees(inner.angle)));
            }
        }

        if clip.media.title.as_ref().is_some_and(|title| title.plate.is_none()) {
            rows = rows.push(rule());
            let backdrop = now.backdrop;
            rows = rows.push(heading(
                "Backdrop",
                switch(backdrop.on, |mut style, on| {
                    style.backdrop.on = on;
                    style
                }),
            ));
            if backdrop.on {
                rows = rows
                    .push(
                        ui_text("A box behind the words that fits itself to them. Its space is in heights of a line.")
                            .size(theme::text_size(DETAIL_TEXT_SIZE))
                            .font(theme::small_font())
                            .color(theme::TEXT_DIM),
                    )
                    .push(swatches(Ink::Backdrop, backdrop.color))
                    .push(line(StyleProperty::BackdropOpacity, "Opacity", percent(backdrop.opacity)))
                    .push(line(StyleProperty::BackdropSide, "Side space", percent(backdrop.side)))
                    .push(line(StyleProperty::BackdropTop, "Top space", percent(backdrop.top)))
                    .push(line(StyleProperty::BackdropRound, "Roundness", percent(backdrop.round)));
            }
        }
        scrollable(rows.padding(PANEL_PADDING)).height(Fill).into()
    }

    /// Where a shadow can take its direction from: its own, the project's light, or another
    /// clip on a video track, by name.
    fn aim_choices(&self, own: ClipId) -> Vec<AimChoice> {
        let timeline = self.history.timeline();
        let mut choices = vec![AimChoice::Own, AimChoice::Light];
        for (index, track) in timeline.tracks().enumerate() {
            if track.kind != TrackKind::Video {
                continue;
            }
            for (_, clip) in track.clips().filter(|(_, clip)| clip.id != own) {
                choices.push(AimChoice::Clip(clip.id, format!("{} (track {})", clip.name, index + 1)));
            }
        }
        choices
    }

    /// How the selected text clip's words come in, go out and loop: one of the three shown at
    /// a time, from a ready-made one or set by hand, its numbers keyable.
    fn animation_controls(&self, clip: &Clip) -> Element<'_, Message> {
        let offset = self.clip_at_playhead().map_or(0, |(_, _, offset)| offset);
        let now = self
            .animation_drag
            .as_ref()
            .map_or_else(|| clip.animation_at(offset), |(animation, _)| *animation);
        let shown = self.animator_shown;
        let tabs = Slot::ALL.map(|slot| {
            let words = if now.get(slot).is_some() {
                format!("{slot} \u{2022}")
            } else {
                slot.to_string()
            };
            button(ui_text(words).size(theme::text_size(DETAIL_TEXT_SIZE)))
                .style(if slot == shown { theme::on } else { theme::normal })
                .on_press(Message::AnimatorShown(slot))
                .into()
        });
        let label = |words: &'static str| {
            ui_text(words)
                .size(theme::text_size(DETAIL_TEXT_SIZE))
                .font(theme::small_font())
                .color(theme::TEXT_DIM)
                .width(DETAIL_LABEL_WIDTH)
        };
        let presets = text_presets(shown);
        let mut names = vec!["None".to_string()];
        names.extend(presets.iter().map(|(name, _)| name.to_string()));
        names.push("Custom".to_string());
        let animator = now.get(shown);
        let chosen = match animator {
            None => "None".to_string(),
            Some(animator) => {
                let base = Animator { duration: animator.duration, ..animator };
                presets
                    .iter()
                    .find(|(_, preset)| Animator { duration: animator.duration, ..*preset } == base)
                    .map_or_else(|| "Custom".to_string(), |(name, _)| name.to_string())
            }
        };
        let preset_list = pick_list(names, Some(chosen), move |picked: String| {
            let mut made = now;
            let found = text_presets(shown).into_iter().find(|(name, _)| *name == picked);
            match (picked.as_str(), found) {
                ("None", _) => made.set(shown, None),
                (_, Some((_, preset))) => made.set(shown, Some(preset)),
                _ => made.set(shown, Some(made.get(shown).unwrap_or(Animator::STILL))),
            }
            Message::AnimationSet(made)
        })
        .font(theme::body_font())
        .text_size(theme::text_size(DETAIL_TEXT_SIZE))
        .width(Fill);
        let mut rows = column![
            section("Animation".to_string()),
            ui_text(
                "In plays from the clip's start, Out ends at its end, Loop repeats while it is \
                 on screen; each sweeps across the words a unit at a time."
            )
            .size(theme::text_size(DETAIL_TEXT_SIZE))
            .font(theme::small_font())
            .color(theme::TEXT_DIM),
            Row::with_children(tabs).spacing(6),
            row![label("Preset"), preset_list].spacing(8).align_y(Center),
        ]
        .spacing(8);
        let Some(animator) = animator else {
            return rows.into();
        };
        let set = move |made: Animator| {
            let mut animation = now;
            animation.set(shown, Some(made));
            animation
        };
        let choice = |words: &'static str, list: Element<'static, Message>| -> Element<'static, Message> {
            row![label(words), list].spacing(8).align_y(Center).into()
        };
        rows = rows.push(choice(
            "Unit",
            pick_list(&Unit::ALL[..], Some(animator.unit), move |unit| {
                Message::AnimationSet(set(Animator { unit, ..animator }))
            })
            .font(theme::body_font())
            .text_size(theme::text_size(DETAIL_TEXT_SIZE))
            .width(Fill)
            .into(),
        ));
        rows = rows.push(choice(
            "Order",
            pick_list(&Order::ALL[..], Some(animator.order), move |order| {
                Message::AnimationSet(set(Animator { order, ..animator }))
            })
            .font(theme::body_font())
            .text_size(theme::text_size(DETAIL_TEXT_SIZE))
            .width(Fill)
            .into(),
        ));
        if shown != Slot::Loop {
            rows = rows.push(choice(
                "Speed",
                pick_list(&Curve::ALL[..], Some(animator.curve), move |curve| {
                    Message::AnimationSet(set(Animator { curve, ..animator }))
                })
                .font(theme::body_font())
                .text_size(theme::text_size(DETAIL_TEXT_SIZE))
                .width(Fill)
                .into(),
            ));
        }
        let here = clip.source_at(offset);
        let percent = |share: f32| format!("{:.0}%", share * 100.0);
        for field in Field::ALL {
            let property = TextProperty { slot: shown, field };
            let keying = Keying {
                keyed: clip.animation_keys.is_keyed(property),
                here: clip.animation_keys.key_at(property, here).is_some(),
                before: self.next_animation_key(property, false).is_some(),
                after: self.next_animation_key(property, true).is_some(),
            offered: self.selected.len() == 1,
            };
            let value = field.of(&animator);
            let (words, shown_value) = match field {
                Field::Duration if shown == Slot::Loop => ("Period", format!("{value:.2} s")),
                Field::Duration => ("Length", format!("{value:.2} s")),
                Field::Overlap => ("Overlap", percent(value)),
                Field::MoveX => ("Move X", percent(value)),
                Field::MoveY => ("Move Y", percent(value)),
                Field::Scale => ("Scale", percent(value)),
                Field::Rotation => ("Rotation", format!("{value:.0}°")),
                Field::Opacity => ("Opacity", percent(value)),
                Field::Blur => ("Blur", format!("{:.1}%", value * 100.0)),
            };
            rows = rows.push(animation_row(property, words, now, animator, shown_value, keying, self.number_draft.as_ref()));
        }
        rows.into()
    }

    /// The selected clip's sound: its volume, and its track's.
    fn clip_sound(&self, clip: &Clip, track: usize) -> Element<'_, Message> {
        let muted = self
            .history
            .timeline()
            .tracks()
            .nth(track)
            .is_some_and(|track| track.muted);
        let (which, words) = if muted {
            (Icon::Muted, "Track muted")
        } else {
            (Icon::Mute, "Mute track")
        };
        let ink = if muted { theme::ON_DANGER } else { theme::ON_BUTTON };
        let mute = button(labelled(which, words, ink))
            .style(if muted { theme::danger } else { theme::normal })
            .on_press(Message::ToggleMute(track));
        let mut rows = column![section("Volume".to_string())].spacing(PANEL_PADDING);
        let offset = self.clip_at_playhead().map_or(0, |(_, _, offset)| offset);
        let keying = Keying {
            keyed: clip.volume_keys.is_keyed(VolumeProperty),
            here: clip.volume_keys.key_at(VolumeProperty, clip.source_at(offset)).is_some(),
            before: self.next_volume_key(false).is_some(),
            after: self.next_volume_key(true).is_some(),
            offered: self.selected.len() == 1,
        };
        let volume = self.volume_drag.unwrap_or_else(|| clip.volume_at(offset));
        rows = rows.push(volume_row(volume, keying, self.number_draft.as_ref()));
        let about = if keying.keyed {
            "Changing the volume here keys it at the playhead: it goes from one keyframe to the next."
        } else {
            "Click the diamond to key the volume here; key it again elsewhere to fade or dip it."
        };
        rows = rows.push(keying.offered.then(|| {
            ui_text(about)
                .size(theme::text_size(DETAIL_TEXT_SIZE))
                .font(theme::small_font())
                .color(theme::TEXT_DIM)
        }));
        if clip.media.title.is_none() {
            rows = rows.push(self.sound_extras(clip, track));
        }
        let choices = Vocals::ALL.map(|vocals| {
            let words = match vocals {
                Vocals::Keep => "Off",
                Vocals::Remove => "Remove vocals",
                Vocals::Only => "Vocals only",
            };
            button(ui_text(words).size(theme::text_size(DETAIL_TEXT_SIZE)))
                .padding([4, 8])
                .style(if clip.vocals == vocals { theme::on } else { theme::quiet })
                .on_press(Message::VocalsChosen(vocals))
                .into()
        });
        rows = rows
            .push(rule())
            .push(section("Vocals".to_string()))
            .push(Row::with_children(choices).spacing(4).wrap())
            .push(
                ui_text(
                    "For stereo songs with the singer in the middle. Some echo can stay, and \
                     mono recordings are taken as all voice.",
                )
                .size(theme::text_size(DETAIL_TEXT_SIZE))
                .font(theme::small_font())
                .color(theme::TEXT_DIM),
            );
        if self.selected.len() == 1 {
            rows = rows.push(rule()).push(section("Track".to_string())).push(mute);
        }
        scrollable(container(rows).padding(PANEL_PADDING)).height(Fill).into()
    }

    /// The project, while no clip is selected.
    fn project_details(&self) -> Element<'_, Message> {
        let timeline = self.history.timeline();
        let rate = timeline.rate();
        let file = self
            .project_path
            .as_deref()
            .map_or_else(|| "Not saved yet".to_string(), file_name);
        column![
            section(project_name(self.project_path.as_deref(), timeline)),
            detail("File", file),
            self.rate_control(),
            detail("Length", timecode(timeline.duration(), rate)),
            detail("Tracks", timeline.tracks().len().to_string()),
            self.canvas_control(),
            self.light_control(),
            ui_text("Select a clip to see its details.")
                .size(theme::text_size(DETAIL_TEXT_SIZE)).font(theme::small_font())
                .color(theme::TEXT_DIM),
        ]
        .spacing(8)
        .padding(PANEL_PADDING)
        .into()
    }

    /// How many frames a second the film has: a usual rate to pick, or the first clip's.
    fn rate_control(&self) -> Element<'_, Message> {
        let timeline = self.history.timeline();
        let own = RateChoice::FirstClip(timeline.first_clip_rate());
        let now = if timeline.is_rate_chosen() { RateChoice::Rate(timeline.rate()) } else { own };
        let mut choices = vec![own];
        choices.extend(FRAME_RATES.map(|(num, den)| RateChoice::Rate(Rate::new(num, den))));
        // One from a file, or an agent, is there too.
        if !choices.contains(&now) {
            choices.push(now);
        }
        let list = iced::widget::pick_list(choices, Some(now), Message::RateChosen)
            .font(theme::body_font())
            .text_size(theme::text_size(DETAIL_TEXT_SIZE))
            .width(Fill);
        row![
            ui_text("Frame rate")
                .size(theme::text_size(DETAIL_TEXT_SIZE))
                .font(theme::small_font())
                .color(theme::TEXT_DIM)
                .width(DETAIL_LABEL_WIDTH),
            list,
        ]
        .spacing(8)
        .align_y(Center)
        .into()
    }

    /// The film's width and height: a common shape to pick, or typed; or the first clip's.
    fn canvas_control(&self) -> Element<'_, Message> {
        let canvas = self.history.timeline().canvas();
        let label = |words: &'static str| {
            ui_text(words)
                .size(theme::text_size(DETAIL_TEXT_SIZE))
                .font(theme::small_font())
                .color(theme::TEXT_DIM)
                .width(DETAIL_LABEL_WIDTH)
        };
        let list = iced::widget::pick_list(CANVASES, Some(CanvasChoice(canvas)), |CanvasChoice(size)| {
            Message::CanvasChosen(size)
        })
        .font(theme::body_font())
        .text_size(theme::text_size(DETAIL_TEXT_SIZE))
        .width(Fill);
        let mut rows = column![row![label("Canvas"), list].spacing(8).align_y(Center)].spacing(8);
        if let Some((width, height)) = canvas {
            let side = |key: NumberKey, side: u32| {
                number_box(key, side.to_string(), self.number_draft.as_ref(), TRANSFORM_VALUE_WIDTH)
            };
            let times = ui_text("x").size(theme::text_size(DETAIL_TEXT_SIZE)).color(theme::TEXT_DIM);
            rows = rows.push(
                row![label(""), side(NumberKey::CanvasWidth, width), times, side(NumberKey::CanvasHeight, height)]
                    .spacing(8)
                    .align_y(Center),
            );
        }
        rows.into()
    }

    /// The way the project's light falls: the shadows that follow it fall that way.
    fn light_control(&self) -> Element<'_, Message> {
        let angle = self.light_drag.unwrap_or(self.history.timeline().light());
        row![
            ui_text("Light")
                .size(theme::text_size(DETAIL_TEXT_SIZE))
                .font(theme::small_font())
                .color(theme::TEXT_DIM)
                .width(DETAIL_LABEL_WIDTH),
            hint(
                iced::widget::slider(-180.0..=180.0, angle, Message::LightChanged)
                    .step(1.0f32)
                    .on_release(Message::LightReleased),
                "The way shadows that follow the project's light fall",
            ),
            number_box(NumberKey::Light, format!("{angle:.0}°"), self.number_draft.as_ref(), TRANSFORM_VALUE_WIDTH),
        ]
        .spacing(8)
        .align_y(Center)
        .into()
    }

    /// The tools above the tracks, fitted to `room`; those with no room go to a menu.
    fn tools(&self, room: f32) -> Fitted<'_, Message> {
        let tool = |which: Icon, words: &'static str, does: Option<Message>, keep: u8| {
            tool_control(which, words, words, does, keep)
        };
        let mut controls = vec![
            tool(Icon::Undo, "Undo (Ctrl+Z)", self.history.undo_label().map(|_| Message::Undo), 6),
            tool(Icon::Redo, "Redo (Ctrl+Y)", self.history.redo_label().map(|_| Message::Redo), 5),
            tool(Icon::Split, "Split (Ctrl+B)", self.split_edit().map(|_| Message::Split), 7),
            tool(Icon::Delete, "Delete (Del)", (!self.selected.is_empty()).then_some(Message::Delete), 7),
            tool(
                Icon::Copy,
                "Copy (Ctrl+C)",
                (!self.selected.is_empty()).then_some(Message::Copy),
                4,
            ),
            tool(
                Icon::Paste,
                "Paste at the playhead (Ctrl+V)",
                (!self.copied.is_empty()).then_some(Message::Paste),
                4,
            ),
        ];
        controls.extend(self.select_control());
        controls.extend(self.step_inside_control());
        controls.extend(self.compound_control());
        controls.push(tool_control(
            Icon::AddTrack,
            "Add track",
            "Add track",
            Some(Message::AddTrack(false)),
            2,
        ));
        let menu_after = controls.len();
        fit(
            controls,
            room,
            ROW_SPACING,
            more_button(Bar::Tools, self.more),
            ICON_BUTTON_WIDTH,
            menu_after,
        )
    }

    /// What the last edit left behind on other tracks, with the button to move it along.
    fn behind_card(&self, behind: &cannotcut_timeline::LeftBehind) -> Element<'_, Message> {
        let card = row![
            ui_text(behind_words(behind, self.history.timeline().rate().as_f64())).size(theme::text_size(DETAIL_TEXT_SIZE)),
            button(ui_text("Move them too").size(theme::text_size(DETAIL_TEXT_SIZE)).color(theme::on_accent()))
                .padding([4, 10])
                .style(theme::on)
                .on_press(Message::BehindMoved),
            button(ui_text("Leave them").size(theme::text_size(DETAIL_TEXT_SIZE)))
                .padding([4, 8])
                .style(theme::quiet)
                .on_press(Message::BehindLeft),
        ]
        .spacing(10)
        .align_y(Center);
        container(card).padding([8, 12]).style(theme::card).into()
    }

    /// Along the bottom: what went wrong, if anything, and the readouts.
    fn status_line(&self) -> Element<'_, Message> {
        // What went wrong, or else what an AI agent did last, in the accent colour.
        let said = match (&self.notice, &self.agent_note) {
            (Some(notice), _) => Some((notice.clone(), theme::DANGER)),
            (None, Some(note)) => Some((note.clone(), theme::accent())),
            (None, None) => None,
        };
        let notice = said.map(|(notice, color)| {
            ui_text(notice)
                .size(theme::text_size(STATUS_TEXT_SIZE)).font(theme::small_font())
                .color(color)
                .wrapping(text::Wrapping::None)
        });
        let readout = container(
            ui_text(self.readout())
                .size(theme::text_size(STATUS_TEXT_SIZE)).font(theme::small_font())
                .color(theme::TEXT_DIM)
                .wrapping(text::Wrapping::None),
        )
        .clip(true)
        .align_right(Fill);
        row![Element::from(notice), readout]
            .spacing(ROW_SPACING)
            .padding([0.0, BAR_PADDING])
            .height(STATUS_HEIGHT)
            .align_y(Center)
            .into()
    }
}

/// What was left behind, in words, at `rate` frames a second.
fn behind_words(behind: &cannotcut_timeline::LeftBehind, rate: f64) -> String {
    let count = |count: usize, what: &str| format!("{count} {what}{}", if count == 1 { "" } else { "s" });
    let way = if behind.frames < 0 { "earlier" } else { "later" };
    let seconds = behind.frames.unsigned_abs() as f64 / rate;
    let far = if seconds < 0.095 { count(behind.frames.unsigned_abs() as usize, "frame") } else { format!("{seconds:.1} s") };
    let left = match (behind.clips, behind.markers) {
        (0, markers) => count(markers, "marker"),
        (clips, 0) => format!("{} on {}", count(clips, "clip"), count(behind.tracks, "other track")),
        (clips, markers) => {
            format!("{} on {} and {}", count(clips, "clip"), count(behind.tracks, "other track"), count(markers, "marker"))
        }
    };
    let they = if behind.clips + behind.markers == 1 { "it was" } else { "they were" };
    format!("What follows moved {far} {way}. {left} stayed where {they}.")
}

/// A tab naming a panel in a panel window: lit while it is the one shown.
fn text_tab<'a>(name: &'a str, shown: bool, show: Option<Message>) -> Element<'a, Message> {
    button(ui_text(name).size(theme::text_size(TAB_TEXT_SIZE)).font(theme::small_font()))
        .padding([4, 10])
        .style(theme::tab(shown))
        .on_press_maybe(show)
        .into()
}

/// The buttons at the end of a window's own title bar: minimise, maximise, and `close`.
const WINDOW_CONTROL_PADDING: [f32; 2] = [7.0, 12.0];
const WINDOW_CONTROLS_WIDTH: f32 = 3.0 * (ICON_SIZE + 2.0 * WINDOW_CONTROL_PADDING[1]) + 4.0;

fn window_controls<'a>(
    window: iced::window::Id,
    maximized: bool,
    close: Message,
) -> Element<'a, Message> {
    let control = |which: Icon, words: &'static str, does: Message, closes: bool| {
        let pressed = button(glyph(which, theme::TEXT))
            .padding(WINDOW_CONTROL_PADDING)
            .style(if closes { theme::closing } else { theme::quiet })
            .on_press(does);
        hint_below(pressed, words)
    };
    row![
        control(Icon::WindowMinimize, "Minimise", Message::WindowMinimized(window), false),
        // Where Windows 11 offers its snap layouts.
        title_bar::MaximizeSpot::new(
            window,
            if maximized {
                control(Icon::WindowRestore, "Restore", Message::WindowMaximized(window), false)
            } else {
                control(Icon::WindowMaximize, "Maximise", Message::WindowMaximized(window), false)
            },
        ),
        control(Icon::WindowClose, "Close", close, true),
    ]
    .spacing(2)
    .align_y(Center)
    .into()
}

/// How far in from a window's edge it can be taken hold of to size it, and from a corner.
const EDGE_GRIP: f32 = 5.0;
const CORNER_GRIP: f32 = 12.0;

/// A layer over a window with no system frame: its edges and corners, to size it by.
fn window_edges<'a>(window: iced::window::Id) -> Element<'a, Message> {
    use iced::window::Direction;
    let grip = |width: iced::Length, height: iced::Length, edge: Direction| -> Element<'a, Message> {
        let look = match edge {
            Direction::North | Direction::South => mouse::Interaction::ResizingVertically,
            Direction::East | Direction::West => mouse::Interaction::ResizingHorizontally,
            Direction::NorthWest | Direction::SouthEast => {
                mouse::Interaction::ResizingDiagonallyDown
            }
            Direction::NorthEast | Direction::SouthWest => mouse::Interaction::ResizingDiagonallyUp,
        };
        mouse_area(space().width(width).height(height))
            .interaction(look)
            .on_press(Message::WindowEdgeDragged(window, edge))
            .into()
    };
    let (edge, corner) = (iced::Length::Fixed(EDGE_GRIP), iced::Length::Fixed(CORNER_GRIP));
    column![
        row![
            grip(corner, edge, Direction::NorthWest),
            grip(Fill.into(), edge, Direction::North),
            grip(corner, edge, Direction::NorthEast),
        ],
        row![
            grip(edge, Fill.into(), Direction::West),
            space().width(Fill).height(Fill),
            grip(edge, Fill.into(), Direction::East),
        ]
        .height(Fill),
        row![
            grip(corner, edge, Direction::SouthWest),
            grip(Fill.into(), edge, Direction::South),
            grip(corner, edge, Direction::SouthEast),
        ],
    ]
    .into()
}

/// `element`, moved by `by` while that is not nothing: drawn over the rest as it moves.
fn slid<'a>(element: impl Into<Element<'a, Message>>, by: Vector) -> Element<'a, Message> {
    if by == Vector::ZERO {
        element.into()
    } else {
        iced::widget::float(element).translate(move |_, _| by).into()
    }
}

/// A slider from 0 to 1 to zoom with, `width` wide, over `ground`. A ring in its middle marks the
/// usual zoom: pressing it goes there, and the handle stops there when dragged near.
pub(crate) fn zoom_slider<'a>(
    width: f32,
    place: f32,
    ground: Color,
    to: impl Fn(f32) -> Message + 'a,
    released: Option<Message>,
) -> Element<'a, Message> {
    let reach = ZOOM_RING / 2.0 / width;
    let near = move |place: f32| (place - 0.5).abs() <= reach;
    let mut slider = slider(0.0..=1.0, place, move |place| to(if near(place) { 0.5 } else { place }))
        .step(0.002_f32)
        .width(width);
    if let Some(released) = released {
        slider = slider.on_release(released);
    }
    // Hollow, but for the handle when that is there. It takes no presses: the slider does.
    let ring = container(space().width(ZOOM_RING).height(ZOOM_RING)).style(move |_| container::Style {
        background: (!near(place)).then_some(ground.into()),
        border: iced::Border {
            color: if near(place) { theme::on_accent() } else { theme::accent() },
            width: 2.0,
            radius: (ZOOM_RING / 2.0).into(),
        },
        ..container::Style::default()
    });
    stack![slider, center(hint(ring, "Default zoom"))].into()
}

/// The `tools` above the tracks, as tall as their bar.
fn tools_strip(tools: Element<'_, Message>) -> Element<'_, Message> {
    container(tools)
        .padding([0.0, BAR_PADDING])
        .height(TOOLS_HEIGHT)
        .center_y(TOOLS_HEIGHT)
        .into()
}

/// The button on a docked panel's title bar, `height` tall, that takes `part` into a window
/// of its own.
fn pop_out<'a>(part: Part, height: f32) -> Element<'a, Message> {
    let open = button(icon(Icon::PopOut, POP_OUT_ICON_SIZE, theme::TEXT_DIM))
        .padding(POP_OUT_PADDING)
        .style(theme::quiet)
        .on_press(Message::PopOut(part));
    container(hint_below(open, "Open in a window of its own, to move to another screen"))
        .padding([0.0, BAR_PADDING])
        .center_y(height)
        .into()
}

/// `content` on a bar across the top of a panel.
fn across(content: Element<'_, Message>) -> Element<'_, Message> {
    container(content).width(Fill).style(theme::bar).into()
}

/// The colours a title can take: white, black, and bright ones that read over most pictures.
const TITLE_COLORS: [[u8; 4]; 8] = [
    [255, 255, 255, 255],
    [0, 0, 0, 255],
    [255, 214, 0, 255],
    [255, 72, 72, 255],
    [72, 220, 120, 255],
    [64, 200, 255, 255],
    [180, 120, 255, 255],
    [255, 128, 200, 255],
];
/// A button for each of those, the one in use ringed.
fn color_swatches<'a>(ink: Ink, chosen: [u8; 3]) -> [Element<'a, Message>; TITLE_COLORS.len()] {
    TITLE_COLORS.map(|color| {
        let [red, green, blue, _] = color;
        let color = [red, green, blue];
        let face = Color::from_rgb8(red, green, blue);
        let ring = if chosen == color { theme::TEXT } else { Color::TRANSPARENT };
        button(space().width(SWATCH).height(SWATCH))
            .padding(0)
            .style(move |_, _| button::Style {
                background: Some(face.into()),
                border: iced::Border { color: ring, width: 2.0, radius: 4.0.into() },
                ..button::Style::default()
            })
            .on_press(Message::ColorChosen(ink, color))
            .into()
    })
}

/// Speeds a clip can be given with one press.
const SPEED_PRESETS: [f64; 7] = [0.25, 0.5, 1.0, 1.5, 2.0, 4.0, 8.0];
/// The slider that zooms the viewer, and how much room beside the play buttons it takes, with
/// the time or without the slider.
const VIEW_SLIDER: f32 = 90.0;
const VIEW_SLIDER_ROOM: f32 = 290.0;
const VIEW_BUTTONS_ROOM: f32 = 190.0;
/// The colour wheel, across.
const COLOR_WHEEL: f32 = 136.0;
/// The side of a colour swatch.
const SWATCH: f32 = 22.0;
/// The longest a transition's slider goes, in seconds.
const MOST_TRANSITION_SECONDS: f32 = 5.0;
/// Wide enough for "-100%" and "-180°", so the slider beside it stays put.
const TRANSFORM_VALUE_WIDTH: f32 = 52.0;
/// The labels of a transform's numbers, after their diamonds.
const TRANSFORM_LABEL_WIDTH: f32 = 62.0;
/// The keyframe diamonds and arrows beside a transform's numbers.
const KEY_ICON_SIZE: f32 = 14.0;
const KEY_PADDING: f32 = 3.0;
const KEY_BUTTON_WIDTH: f32 = KEY_ICON_SIZE + 2.0 * KEY_PADDING;

/// How one of a clip's transform's numbers stands with its keyframes, at the playhead.
#[derive(Clone, Copy)]
struct Keying {
    /// It has keyframes.
    keyed: bool,
    /// It has one at the playhead.
    here: bool,
    /// It has one before the playhead, and after it, in the clip.
    before: bool,
    after: bool,
    /// Whether to show the way to keyframes: not for several clips, which are at different
    /// places under the playhead.
    offered: bool,
}

/// The keyframe diamond before a number, with a word on what it does.
fn key_diamond<'a>(keying: Keying, diamond: crate::motion::Button<'a, Message>, words: &'a str) -> Element<'a, Message> {
    if keying.offered { hint(diamond, words) } else { space().width(KEY_BUTTON_WIDTH).into() }
}

/// What the way in called `name` is called as a way out, which is it played backwards: what
/// comes from a side leaves to it, and what grows shrinks.
fn way_name(name: &str, edge: ClipEdge) -> String {
    if edge == ClipEdge::Start {
        return name.to_string();
    }
    match name.strip_prefix("Zoom ") {
        Some(rest) if rest.starts_with("in") => name.replacen("in", "out", 1),
        Some(rest) if rest.starts_with("out") => name.replacen("out", "in", 1),
        _ => name.replace(" from ", " to "),
    }
}

/// One of a way in's or out's settings in a list, under what it does at that end of the clip.
#[derive(Clone, PartialEq)]
struct Choice<T> {
    setting: T,
    words: String,
}

impl<T> std::fmt::Display for Choice<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.words)
    }
}

/// A list to pick one of a way in's or out's settings from, `now` as it is in `recipe`: picking
/// one sets the way to what `make` makes of it.
fn recipe_choice<T>(
    list: &'static [T],
    now: T,
    edge: ClipEdge,
    recipe: Recipe,
    make: fn(Recipe, T) -> Recipe,
) -> Element<'static, Message>
where
    T: ToString + PartialEq + Clone + 'static,
{
    let choice = move |setting: &T| {
        let words = setting.to_string();
        // Backwards, sides, zooms and changes of speed are the other way round.
        let words = match (edge, words.as_str()) {
            (ClipEdge::End, "Speed up") => "Slow down".to_string(),
            (ClipEdge::End, "Slow down") => "Speed up".to_string(),
            (ClipEdge::End, side) if side.starts_with("From ") => side.replacen("From ", "To ", 1),
            _ => way_name(&words, edge),
        };
        Choice { setting: setting.clone(), words }
    };
    let choices: Vec<Choice<T>> = list.iter().map(choice).collect();
    pick_list(choices, Some(choice(&now)), move |picked: Choice<T>| {
        Message::TransitionRecipeSet(edge, make(recipe, picked.setting))
    })
    .font(theme::body_font())
    .text_size(theme::text_size(DETAIL_TEXT_SIZE))
    .width(Fill)
    .into()
}

/// A labelled slider for one of a text animator's numbers, `animator` as it is at the playhead
/// in `now`: its keyframe diamond, the slider, its value, and while it has keyframes the way
/// to those either side.
fn animation_row<'a>(
    property: TextProperty,
    label: &'a str,
    now: TextAnimation,
    animator: Animator,
    shown: String,
    keying: Keying,
    draft: Option<&(NumberKey, String)>,
) -> Element<'a, Message> {
    let (low, high) = property.field.range();
    let slider = iced::widget::slider(low..=high, property.field.of(&animator), move |value| {
        let mut made = animator;
        property.field.set(&mut made, value);
        let mut animation = now;
        animation.set(property.slot, Some(made));
        Message::AnimationChanged(animation)
    })
    .step((high - low) / 400.0)
    .on_release(Message::AnimationReleased);
    let (diamond, ink, words) = match (keying.here, keying.keyed) {
        (true, _) => (Icon::Keyed, theme::accent(), "Remove the keyframe here"),
        (false, true) => (Icon::Key, theme::TEXT, "Add a keyframe here"),
        (false, false) => (Icon::Key, theme::TEXT_DIM, "Key this value here, to change it over time"),
    };
    let diamond = key_diamond(
        keying,
        key_button(diamond, ink).on_press(Message::AnimationKeyToggled(property)),
        words,
    );
    let steps: Element<'a, Message> = if keying.keyed && keying.offered {
        let step = |which: Icon, forward: bool, can: bool, words: &'static str| {
            hint(
                key_button(which, crate::icons::ink(can))
                    .on_press_maybe(can.then_some(Message::AnimationKeyStepped(property, forward))),
                words,
            )
        };
        row![
            step(Icon::Previous, false, keying.before, "Its previous keyframe"),
            step(Icon::Next, true, keying.after, "Its next keyframe"),
        ]
        .into()
    } else {
        space().width(2.0 * KEY_BUTTON_WIDTH).into()
    };
    row![
        diamond,
        ui_text(label)
            .size(theme::text_size(DETAIL_TEXT_SIZE))
            .font(theme::small_font())
            .color(if keying.keyed { theme::TEXT } else { theme::TEXT_DIM })
            .width(TRANSFORM_LABEL_WIDTH),
        slider,
        number_box(NumberKey::Text(property), shown, draft, TRANSFORM_VALUE_WIDTH),
        steps,
    ]
    .spacing(4)
    .align_y(Center)
    .into()
}

/// The colour bands' hues as shown on their swatches, in turns.
const BAND_HUES_SHOWN: [f32; 8] = [0.0, 30.0 / 360.0, 60.0 / 360.0, 120.0 / 360.0, 180.0 / 360.0, 240.0 / 360.0, 270.0 / 360.0, 300.0 / 360.0];
/// The side of a colour wheel, and the curve editor's height.
const WHEEL_SIZE: f32 = 78.0;
const CURVE_HEIGHT: f32 = 200.0;

/// A labelled slider for one of a grade's sliders, `grade` as it is at the playhead: its
/// keyframe diamond, the slider, its value, and while it has keyframes the way to those either
/// side.
fn grade_row<'a>(
    property: GradeProperty,
    grade: cannotcut_timeline::Grade,
    keying: Keying,
    draft: Option<&(NumberKey, String)>,
) -> Element<'a, Message> {
    let setting = property.setting();
    let value = setting.get(&grade);
    let slider = iced::widget::slider(setting.min..=setting.max, value, move |value| {
        Message::GradeChanged(setting.set(&grade, value))
    })
    .step((setting.max - setting.min) / 400.0)
    .on_release(Message::GradeReleased);
    let shown = if setting.key == "hue" {
        format!("{value:+.0}°")
    } else if setting.key == "exposure" {
        format!("{value:+.2}")
    } else if setting.neutral == 1.0 {
        format!("{:.0}%", value * 100.0)
    } else {
        format!("{:+.0}", value * 100.0)
    };
    // The bands' own names are on their swatches: here, what of the band.
    let label = setting.name.rsplit(' ').next().filter(|_| setting.section == Section::Bands).unwrap_or(setting.name);
    let (diamond, ink, words) = match (keying.here, keying.keyed) {
        (true, _) => (Icon::Keyed, theme::accent(), "Remove the keyframe here"),
        (false, true) => (Icon::Key, theme::TEXT, "Add a keyframe here"),
        (false, false) => (Icon::Key, theme::TEXT_DIM, "Key this value here, to change it over time"),
    };
    let diamond = key_diamond(
        keying,
        key_button(diamond, ink).on_press(Message::GradeKeyToggled(property)),
        words,
    );
    let steps: Element<'a, Message> = if keying.keyed && keying.offered {
        let step = |which: Icon, forward: bool, can: bool, words: &'static str| {
            hint(
                key_button(which, crate::icons::ink(can))
                    .on_press_maybe(can.then_some(Message::GradeKeyStepped(property, forward))),
                words,
            )
        };
        row![
            step(Icon::Previous, false, keying.before, "Its previous keyframe"),
            step(Icon::Next, true, keying.after, "Its next keyframe"),
        ]
        .into()
    } else {
        space().width(2.0 * KEY_BUTTON_WIDTH).into()
    };
    let label = if label == "lightness" || label == "saturation" || label == "hue" {
        let mut words = label.to_string();
        words[..1].make_ascii_uppercase();
        ui_text(words)
    } else {
        ui_text(label)
    };
    row![
        diamond,
        label
            .size(theme::text_size(DETAIL_TEXT_SIZE))
            .font(theme::small_font())
            .color(if keying.keyed { theme::TEXT } else { theme::TEXT_DIM })
            .width(TRANSFORM_LABEL_WIDTH),
        slider,
        number_box(NumberKey::Grade(property), shown, draft, TRANSFORM_VALUE_WIDTH),
        steps,
    ]
    .spacing(4)
    .align_y(Center)
    .into()
}

/// Where a shadow takes its direction from, as offered in a list.
#[derive(Clone, Debug)]
enum AimChoice {
    Own,
    Light,
    Clip(ClipId, String),
}

impl AimChoice {
    fn aim(&self) -> Aim {
        match self {
            Self::Own => Aim::Own,
            Self::Light => Aim::Light,
            Self::Clip(clip, _) => Aim::Clip(*clip),
        }
    }
}

impl PartialEq for AimChoice {
    fn eq(&self, other: &Self) -> bool {
        self.aim() == other.aim()
    }
}

impl std::fmt::Display for AimChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Own => f.write_str("Its own"),
            Self::Light => f.write_str("Project light"),
            Self::Clip(_, name) => write!(f, "Shadow of {name}"),
        }
    }
}

/// A labelled slider for one of a style's numbers, `now` as it is at the playhead: its
/// keyframe diamond, the slider, its value, and while it has keyframes the way to those
/// either side.
fn style_row<'a>(
    property: StyleProperty,
    label: &'a str,
    now: Style,
    shown: String,
    keying: Keying,
    draft: Option<&(NumberKey, String)>,
) -> Element<'a, Message> {
    let (low, high) = property.range();
    let slider = iced::widget::slider(low..=high, property.of(&now), move |value| {
        let mut made = now;
        property.set(&mut made, value);
        Message::StyleChanged(made)
    })
    .step((high - low) / 400.0)
    .on_release(Message::StyleReleased);
    let (diamond, ink, words) = match (keying.here, keying.keyed) {
        (true, _) => (Icon::Keyed, theme::accent(), "Remove the keyframe here"),
        (false, true) => (Icon::Key, theme::TEXT, "Add a keyframe here"),
        (false, false) => (Icon::Key, theme::TEXT_DIM, "Key this value here, to change it over time"),
    };
    let diamond = key_diamond(
        keying,
        key_button(diamond, ink).on_press(Message::StyleKeyToggled(property)),
        words,
    );
    let steps: Element<'a, Message> = if keying.keyed && keying.offered {
        let step = |which: Icon, forward: bool, can: bool, words: &'static str| {
            hint(
                key_button(which, crate::icons::ink(can))
                    .on_press_maybe(can.then_some(Message::StyleKeyStepped(property, forward))),
                words,
            )
        };
        row![
            step(Icon::Previous, false, keying.before, "Its previous keyframe"),
            step(Icon::Next, true, keying.after, "Its next keyframe"),
        ]
        .into()
    } else {
        space().width(2.0 * KEY_BUTTON_WIDTH).into()
    };
    row![
        diamond,
        ui_text(label)
            .size(theme::text_size(DETAIL_TEXT_SIZE))
            .font(theme::small_font())
            .color(if keying.keyed { theme::TEXT } else { theme::TEXT_DIM })
            .width(TRANSFORM_LABEL_WIDTH),
        slider,
        number_box(NumberKey::Style(property), shown, draft, TRANSFORM_VALUE_WIDTH),
        steps,
    ]
    .spacing(4)
    .align_y(Center)
    .into()
}

/// The volume of a clip at the playhead: its keyframe diamond, the slider, its value, and while
/// it has keyframes the way to those either side.
fn volume_row<'a>(volume: f32, keying: Keying, draft: Option<&(NumberKey, String)>) -> Element<'a, Message> {
    let slider = iced::widget::slider(0.0..=MAX_VOLUME, volume.min(MAX_VOLUME), Message::VolumeChanged)
        .step(0.01_f32)
        .on_release(Message::VolumeReleased);
    let (diamond, ink, words) = match (keying.here, keying.keyed) {
        (true, _) => (Icon::Keyed, theme::accent(), "Remove the keyframe here"),
        (false, true) => (Icon::Key, theme::TEXT, "Add a keyframe here"),
        (false, false) => (Icon::Key, theme::TEXT_DIM, "Key the volume here, to change it over time"),
    };
    let diamond = key_diamond(keying, key_button(diamond, ink).on_press(Message::VolumeKeyToggled), words);
    let steps: Element<'a, Message> = if keying.keyed && keying.offered {
        let step = |which: Icon, forward: bool, can: bool, words: &'static str| {
            hint(
                key_button(which, crate::icons::ink(can))
                    .on_press_maybe(can.then_some(Message::VolumeKeyStepped(forward))),
                words,
            )
        };
        row![
            step(Icon::Previous, false, keying.before, "Its previous keyframe"),
            step(Icon::Next, true, keying.after, "Its next keyframe"),
        ]
        .into()
    } else {
        space().width(2.0 * KEY_BUTTON_WIDTH).into()
    };
    row![
        diamond,
        slider,
        number_box(NumberKey::Volume, format!("{:.0}%", volume * 100.0), draft, TRANSFORM_VALUE_WIDTH),
        steps,
    ]
    .spacing(4)
    .align_y(Center)
    .into()
}

/// A shape for the film to pick, in Details while no clip is selected.
#[derive(Clone, Copy, Debug, PartialEq)]
struct CanvasChoice(Option<(u32, u32)>);

/// Frames a second, as fractions.
const FRAME_RATES: [(u32, u32); 9] =
    [(24000, 1001), (24, 1), (25, 1), (30000, 1001), (30, 1), (50, 1), (60000, 1001), (60, 1), (120, 1)];

/// A frame rate for the film, as listed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum RateChoice {
    /// The first clip's, when there is one.
    FirstClip(Option<Rate>),
    Rate(Rate),
}

impl std::fmt::Display for RateChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let fps = |rate: Rate| {
            if rate.den == 1 { rate.num.to_string() } else { format!("{:.3}", rate.as_f64()) }
        };
        match self {
            Self::FirstClip(None) => f.write_str("As the first clip"),
            Self::FirstClip(Some(rate)) => write!(f, "First clip's ({} fps)", fps(*rate)),
            Self::Rate(rate) => write!(f, "{} fps", fps(*rate)),
        }
    }
}

const CANVASES: &[CanvasChoice] = &[
    CanvasChoice(None),
    CanvasChoice(Some((1920, 1080))),
    CanvasChoice(Some((3840, 2160))),
    CanvasChoice(Some((1080, 1920))),
    CanvasChoice(Some((2160, 3840))),
    CanvasChoice(Some((1080, 1350))),
    CanvasChoice(Some((1080, 1080))),
];

impl std::fmt::Display for CanvasChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Some((width, height)) = self.0 else {
            return f.write_str("As the first clip");
        };
        let shape = match (width * 9 == height * 16, width * 16 == height * 9, width * 5 == height * 4, width == height) {
            (true, ..) => " (16:9)",
            (_, true, ..) => " (9:16)",
            (_, _, true, _) => " (4:5)",
            (_, _, _, true) => " (1:1)",
            _ => "",
        };
        write!(f, "{width} x {height}{shape}")
    }
}

/// A small button with nothing on it but an icon in `ink`, for keyframes.
fn key_button<'a>(which: Icon, ink: Color) -> crate::motion::Button<'a, Message> {
    button(icon(which, KEY_ICON_SIZE, ink))
        .padding(KEY_PADDING)
        .style(theme::quiet)
}

/// A labelled slider for one of a transform's numbers, `now` as it is at the playhead: its
/// keyframe diamond, filled where it has one at the playhead; the slider; its value; and while
/// it has keyframes, the way to those either side. With `linked`, Scale X and Scale Y move
/// together, keeping the picture's shape.
#[allow(clippy::too_many_arguments)]
fn transform_row<'a>(
    property: Property,
    label: &'a str,
    range: std::ops::RangeInclusive<f32>,
    step: f32,
    now: Transform,
    shown: String,
    keying: Keying,
    linked: bool,
    draft: Option<&(NumberKey, String)>,
) -> Element<'a, Message> {
    let value = property.of(&now);
    let slider = iced::widget::slider(range, value, move |value| {
        let mut made = now;
        property.set(&mut made, value);
        let other = match property {
            Property::ScaleX => Some(Property::ScaleY),
            Property::ScaleY => Some(Property::ScaleX),
            _ => None,
        };
        if let Some(other) = other.filter(|_| linked) {
            let ratio = value / property.of(&now).max(Transform::LEAST_SCALE);
            let kept = (other.of(&now) * ratio).clamp(Transform::LEAST_SCALE, gizmo::MOST_SCALE);
            other.set(&mut made, kept);
        }
        Message::TransformChanged(made)
    })
    .step(step)
    .on_release(Message::TransformReleased);
    let (diamond, ink, words) = match (keying.here, keying.keyed) {
        (true, _) => (Icon::Keyed, theme::accent(), "Remove the keyframe here"),
        (false, true) => (Icon::Key, theme::TEXT, "Add a keyframe here"),
        (false, false) => (Icon::Key, theme::TEXT_DIM, "Key this value here, to change it over time"),
    };
    let diamond = key_diamond(
        keying,
        key_button(diamond, ink).on_press(Message::KeyToggled(property)),
        words,
    );
    let steps: Element<'a, Message> = if keying.keyed && keying.offered {
        let step = |which: Icon, forward: bool, can: bool, words: &'static str| {
            hint(
                key_button(which, crate::icons::ink(can))
                    .on_press_maybe(can.then_some(Message::KeyStepped(Some(property), forward))),
                words,
            )
        };
        row![
            step(Icon::Previous, false, keying.before, "Its previous keyframe"),
            step(Icon::Next, true, keying.after, "Its next keyframe"),
        ]
        .into()
    } else {
        space().width(2.0 * KEY_BUTTON_WIDTH).into()
    };
    row![
        diamond,
        ui_text(label)
            .size(theme::text_size(DETAIL_TEXT_SIZE))
            .font(theme::small_font())
            .color(if keying.keyed { theme::TEXT } else { theme::TEXT_DIM })
            .width(TRANSFORM_LABEL_WIDTH),
        slider,
        number_box(NumberKey::Transform(property), shown, draft, TRANSFORM_VALUE_WIDTH),
        steps,
    ]
    .spacing(4)
    .align_y(Center)
    .into()
}

/// A row of tabs across the top of a panel: words, whether chosen, what choosing does.
fn tab_row<'a>(tabs: impl IntoIterator<Item = (&'static str, bool, Message)>) -> Element<'a, Message> {
    let tabs = tabs.into_iter().map(|(words, chosen, choose)| {
        button(ui_text(words).size(theme::text_size(TAB_TEXT_SIZE)).font(theme::small_font()))
            .padding([6, 8])
            .style(theme::tab(chosen))
            .on_press(choose)
            .into()
    });
    container(Row::with_children(tabs).spacing(2).align_y(Center))
        .padding([0.0, 4.0])
        .height(TAB_HEIGHT)
        .center_y(TAB_HEIGHT)
        .into()
}

/// A heading in a panel.
pub(super) fn section<'a>(words: String) -> Element<'a, Message> {
    container(ui_text(words).size(theme::text_size(SECTION_TEXT_SIZE)).wrapping(text::Wrapping::None))
        .clip(true)
        .into()
}

/// A line of the details panel: what, and its value.
fn detail<'a>(label: &'a str, value: String) -> Element<'a, Message> {
    row![
        ui_text(label)
            .size(theme::text_size(DETAIL_TEXT_SIZE)).font(theme::small_font())
            .color(theme::TEXT_DIM)
            .width(DETAIL_LABEL_WIDTH),
        one_line(value),
    ]
    .spacing(8)
    .into()
}

/// A line across a panel between its parts.
pub(super) fn rule<'a>() -> Element<'a, Message> {
    container(space().width(Fill).height(1.0))
        .style(|_| container::background(theme::LINE))
        .into()
}

/// An icon in `ink` and words beside it, to put on a button.
pub(crate) fn labelled<'a>(which: Icon, words: &'a str, ink: Color) -> Element<'a, Message> {
    row![glyph(which, ink), theme::display(words)]
        .spacing(ICON_GAP)
        .align_y(Center)
        .into()
}

/// A button with an icon and these words on it.
pub(crate) fn labelled_width(words: &str) -> f32 {
    ICON_SIZE + ICON_GAP + button_width(words)
}

/// A button on the play bar.
fn transport_button<'a>(which: Icon, ink: Color) -> crate::motion::Button<'a, Message> {
    button(icon(which, ICON_SIZE * TRANSPORT_SCALE, ink))
        .padding(crate::icons::ICON_PADDING * TRANSPORT_SCALE)
}

/// A button with nothing on it but an icon in `ink`.
pub(crate) fn icon_button<'a>(which: Icon, ink: Color) -> crate::motion::Button<'a, Message> {
    button(glyph(which, ink)).padding(crate::icons::ICON_PADDING)
}

/// A tool shown as an icon, with `about` shown while the pointer rests on it; when there is
/// no room in its row it goes to the row's menu as `words`, the lowest `keep` first.
pub(crate) fn tool_control<'a>(
    which: Icon,
    about: &'a str,
    words: &'a str,
    does: Option<Message>,
    keep: u8,
) -> Control<'a, Message> {
    let tool = icon_button(which, ink(does.is_some()))
        .style(theme::quiet)
        .on_press_maybe(does.clone());
    Control::new(hint(tool, about), ICON_BUTTON_WIDTH).or_in_menu(keep, words, does)
}

/// A row of tabs with an icon over each name: icon, name, whether chosen, what choosing does.
/// In `width` too narrow for the names, the icons alone, naming themselves under the pointer.
fn icon_tab_row<'a, const N: usize>(
    tabs: [(Icon, &'static str, bool, Message); N],
    width: f32,
) -> Element<'a, Message> {
    let named_width: f32 = tabs
        .iter()
        .map(|(_, words, _, _)| {
            let words = text_width(words) * ICON_TAB_TEXT_SIZE / 16.0;
            words.max(ICON_TAB_ICON_SIZE) + 2.0 * ICON_TAB_PADDING[1]
        })
        .sum::<f32>()
        + ICON_TAB_SPACING * (N.max(1) - 1) as f32
        + 2.0 * 4.0;
    let named = named_width <= width;
    let tabs = tabs.into_iter().map(|(which, words, chosen, choose)| {
        let ink = if chosen { theme::accent() } else { theme::TEXT };
        let face: Element<'a, Message> = if named {
            column![
                icon(which, ICON_TAB_ICON_SIZE, ink),
                ui_text(words)
                    .size(theme::text_size(ICON_TAB_TEXT_SIZE))
                    .font(theme::small_font())
                    .wrapping(text::Wrapping::None),
            ]
            .spacing(2)
            .align_x(Center)
            .into()
        } else {
            icon(which, ICON_TAB_ICON_SIZE, ink).into()
        };
        let tab = button(face)
            .padding(ICON_TAB_PADDING)
            .style(theme::tab(chosen))
            .on_press(choose);
        if named { tab.into() } else { hint(tab, words) }
    });
    container(Row::with_children(tabs).spacing(ICON_TAB_SPACING).align_y(Center))
        .padding([0.0, 4.0])
        .height(ICON_TAB_HEIGHT)
        .center_y(ICON_TAB_HEIGHT)
        .clip(true)
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_left_behind_is_told_in_words() {
        let told = |frames, clips, tracks, markers| {
            let edit = Edit::MoveAlong { clips: Vec::new(), markers: Vec::new() };
            behind_words(&cannotcut_timeline::LeftBehind { frames, clips, tracks, markers, short: 0, edit }, 60.0)
        };
        assert_eq!(told(-71, 116, 2, 0), "What follows moved 1.2 s earlier. 116 clips on 2 other tracks stayed where they were.");
        assert_eq!(told(2, 1, 1, 0), "What follows moved 2 frames later. 1 clip on 1 other track stayed where it was.");
        assert_eq!(told(-60, 2, 1, 1), "What follows moved 1.0 s earlier. 2 clips on 1 other track and 1 marker stayed where they were.");
        assert_eq!(told(1, 0, 0, 1), "What follows moved 1 frame later. 1 marker stayed where it was.");
    }

    #[test]
    fn ways_out_are_named_by_what_they_do() {
        let out = |name| way_name(name, ClipEdge::End);
        assert_eq!(out("Wipe from right"), "Wipe to right");
        assert_eq!(out("Zoom in, blurred"), "Zoom out, blurred");
        assert_eq!(out("Zoom out"), "Zoom in");
        assert_eq!(out("Cross dissolve"), "Cross dissolve");
        assert_eq!(way_name("Wipe from right", ClipEdge::Start), "Wipe from right");
    }
}
