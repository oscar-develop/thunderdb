//! The list of connections of the sidebar: favorites, folders and the rest, with a search and
//! several chosen at once.

use std::collections::BTreeSet;

use eframe::egui::{
    self, Align, Color32, Context, Frame, Id, Key, Layout, Margin, Modifiers, Painter, Panel, Rect,
    RichText, Role, ScrollArea, Sense, Stroke, TextEdit, Ui, WidgetInfo, pos2, vec2,
};
use thunderdb_core::folders;
use thunderdb_core::module::Icon;
use thunderdb_core::search::fold;
use thunderdb_core::{Profile, ProfileId};

use crate::i18n::{self, tr};
use crate::theme::{self, Palette, dialog, palette};
use crate::widgets::controls;
use crate::widgets::drag::{self, Carry, Phase};
use crate::widgets::icons::{self, icon_button};
use crate::widgets::list::{line_job, paint_line};

/// What the list asks the window to do.
#[derive(Debug)]
pub enum ListOut {
    New,
    Open(Vec<ProfileId>),
    Edit(ProfileId),
    Favorite(Vec<ProfileId>, bool),
    Delete(Vec<ProfileId>),
    SetFolder(Vec<ProfileId>, String),
    /// Dragged next to `target`: before it, or after it if `after`.
    Move {
        id: ProfileId,
        target: ProfileId,
        after: bool,
    },
}

/// What a row shows besides the profile's own data.
pub struct RowInfo {
    pub icon: Icon,
    pub tint: Color32,
    pub summary: String,
    /// The state of the connection, if it is open.
    pub dot: Option<Color32>,
    /// It is the tab in sight.
    pub active: bool,
}

#[derive(Default)]
pub struct ConnectionList {
    pub filter: String,
    /// The chosen ones. Those out of sight because of the filter or the kind are left out of
    /// every action.
    picked: BTreeSet<ProfileId>,
    /// Where a range chosen with Shift starts.
    anchor: Option<ProfileId>,
    /// The folder being typed for these connections.
    moving: Option<Moving>,
    /// What the mouse is dragging.
    carry: Option<Carry<Carried>>,
}

#[derive(Clone, PartialEq, Eq)]
enum Carried {
    Connections(Vec<ProfileId>),
    Folder(String),
}

/// How the list is arranged, kept in the settings.
pub struct Arrangement<'a> {
    /// The collapsed folders.
    pub folded: &'a mut BTreeSet<String>,
    /// The folders in the user's order.
    pub order: &'a mut Vec<String>,
}

/// A group on screen: the place of the whole of it and of each of its rows.
struct Zone {
    rect: Rect,
    rows: Vec<(ProfileId, Rect)>,
}

fn row_id(id: ProfileId) -> Id {
    Id::unique(("profile-row", id))
}

fn folder_id(name: &str) -> Id {
    Id::unique(("connection-folder", name))
}

struct Moving {
    profiles: Vec<ProfileId>,
    folder: String,
}

/// Rows under the same title.
struct Group<'a> {
    kind: Kind<'a>,
    items: Vec<&'a Profile>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind<'a> {
    Favorites,
    Folder(&'a str),
    Others,
}

impl Group<'_> {
    /// The folder a connection dropped here goes to.
    fn folder(&self) -> Option<&str> {
        match self.kind {
            Kind::Favorites => None,
            Kind::Folder(name) => Some(name),
            Kind::Others => Some(""),
        }
    }
}

/// Favorites first, then the folders in the user's order, then the ones without a folder.
fn groups<'a>(shown: &[&'a Profile], order: &[String]) -> Vec<Group<'a>> {
    let grouped = shown.iter().filter(|p| !p.favorite);
    let folders = folders::ordered(grouped.map(|p| p.folder.as_str()), order);
    let mut kinds = vec![Kind::Favorites];
    kinds.extend(folders.into_iter().map(Kind::Folder));
    kinds.push(Kind::Others);
    kinds
        .into_iter()
        .map(|kind| Group {
            kind,
            items: shown
                .iter()
                .copied()
                .filter(|p| match kind {
                    Kind::Favorites => p.favorite,
                    Kind::Folder(name) => !p.favorite && p.folder == name,
                    Kind::Others => !p.favorite && p.folder.is_empty(),
                })
                .collect(),
        })
        .filter(|g| !g.items.is_empty())
        .collect()
}

impl ConnectionList {
    pub fn is_moving(&self) -> bool {
        self.moving.is_some()
    }

    /// Chooses a connection as a file manager does: `range` adds everything from the last one
    /// chosen, and otherwise it is added or taken out.
    fn choose(&mut self, id: ProfileId, range: bool, rows: &[ProfileId]) {
        let at = |id: ProfileId| rows.iter().position(|r| *r == id);
        if range
            && let Some(from) = self.anchor.and_then(at)
            && let Some(to) = at(id)
        {
            self.picked.extend(&rows[from.min(to)..=from.max(to)]);
            return;
        }
        if !self.picked.remove(&id) {
            self.picked.insert(id);
        }
        self.anchor = Some(id);
    }

    /// Draws the list. `profiles` are the ones of the kind in sight; `all_folders`, the folders of
    /// every kind, as they are arranged.
    pub fn ui(
        &mut self,
        ui: &mut Ui,
        profiles: Option<&[&Profile]>,
        all_folders: &[String],
        arrangement: Arrangement<'_>,
        info: &dyn Fn(&Profile) -> RowInfo,
    ) -> Option<ListOut> {
        let Arrangement { folded, order } = arrangement;
        let p = palette(ui);
        let mut out = None;
        let area = ui.available_rect_before_wrap();
        let all = profiles.unwrap_or_default();
        let folders: BTreeSet<&str> = all
            .iter()
            .filter(|p| !p.favorite && !p.folder.is_empty())
            .map(|p| p.folder.as_str())
            .collect();
        let filtering = !self.filter.trim().is_empty();
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(tr(i18n::CONNECTIONS))
                    .font(theme::semibold(12.0))
                    .color(p.muted),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                ui.add_enabled_ui(profiles.is_some(), |ui| {
                    if icon_button(ui, &icons::PLUS, tr(i18n::NEW_CONNECTION)).clicked() {
                        out = Some(ListOut::New);
                    }
                });
                // Not while the search shows what every folder has.
                if !folders.is_empty() && !filtering {
                    let fold = folders.iter().any(|f| !folded.contains(*f));
                    let (icon, text) = if fold {
                        (&icons::FOLD_ALL, i18n::FOLD_ALL)
                    } else {
                        (&icons::UNFOLD_ALL, i18n::UNFOLD_ALL)
                    };
                    if icon_button(ui, icon, tr(text)).clicked() {
                        for folder in &folders {
                            if fold {
                                folded.insert((*folder).to_owned());
                            } else {
                                folded.remove(*folder);
                            }
                        }
                    }
                }
            });
        });
        if profiles.is_none() {
            ui.weak(tr(i18n::LOADING));
            return out;
        }
        if all.is_empty() {
            ui.add_space(4.0);
            ui.weak(tr(i18n::NO_CONNECTIONS));
            return out;
        }
        ui.add_space(4.0);
        let width = ui.available_width();
        let hint = tr(i18n::SEARCH_CONNECTIONS);
        controls::search_field(ui, &mut self.filter, hint, width);
        ui.add_space(4.0);

        let needle = fold(self.filter.trim());
        let shown: Vec<&Profile> = all
            .iter()
            .copied()
            .filter(|p| {
                needle.is_empty()
                    || fold(&p.name).contains(&needle)
                    || fold(&p.folder).contains(&needle)
                    || fold(&info(p).summary).contains(&needle)
            })
            .collect();
        let groups = groups(&shown, order);
        let chosen: Vec<&Profile> = groups
            .iter()
            .flat_map(|g| g.items.iter().copied())
            .filter(|p| self.picked.contains(&p.id))
            .collect();
        if !chosen.is_empty()
            && let Some(o) = self.selection_bar(ui, &shown, &chosen)
        {
            out = Some(o);
        }
        if let Some(o) = self.keys(ui, area, &shown, &chosen) {
            out = Some(o);
        }

        if shown.is_empty() {
            ui.add_space(4.0);
            ui.weak(tr(i18n::NO_MATCHES));
        }
        // A range goes over what is in sight: not over what is inside a collapsed folder.
        let open = |g: &Group<'_>, folded: &BTreeSet<String>| match g.kind {
            Kind::Folder(name) => filtering || !folded.contains(name),
            _ => true,
        };
        let rows: Vec<ProfileId> = groups
            .iter()
            .filter(|g| open(g, folded))
            .flat_map(|g| g.items.iter().map(|p| p.id))
            .collect();
        let mut zones: Vec<Zone> = Vec::new();
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            for group in &groups {
                let top = ui.cursor().top();
                let mut zone_rows = Vec::new();
                match group.kind {
                    Kind::Folder(name) => {
                        let (o, to) = self.folder_header(ui, name, &group.items, filtering, folded);
                        out = out.take().or(o);
                        if let Some(down) = to {
                            // Next to the one beside it on screen: others may not be in sight.
                            let seen = |g: &Group<'_>| match g.kind {
                                Kind::Folder(f) => Some(f.to_owned()),
                                _ => None,
                            };
                            let names: Vec<String> = groups.iter().filter_map(seen).collect();
                            let at = names.iter().position(|f| f == name);
                            let beside =
                                at.and_then(|i| if down { Some(i + 1) } else { i.checked_sub(1) });
                            if let Some(target) = beside.and_then(|i| names.get(i)) {
                                folders::place(order, all_folders, name, target, down);
                            }
                        }
                    }
                    // Alone in the list it needs no title.
                    _ if groups.len() > 1 => {
                        let title = if group.kind == Kind::Favorites {
                            i18n::FAVORITE_CONNECTIONS
                        } else {
                            i18n::OTHER_CONNECTIONS
                        };
                        ui.add_space(6.0);
                        ui.label(RichText::new(tr(title)).small().color(p.muted));
                    }
                    _ => {}
                }
                if open(group, folded) {
                    for profile in &group.items {
                        let (response, o) = self.row(ui, profile, &info(profile), &chosen, &rows);
                        out = out.take().or(o);
                        zone_rows.push((profile.id, response.rect));
                        if response.drag_started_by(egui::PointerButton::Primary) {
                            // One of the chosen ones takes the others along.
                            let several = chosen.iter().any(|p| p.id == profile.id);
                            let ids = if several {
                                chosen.iter().map(|p| p.id).collect()
                            } else {
                                vec![profile.id]
                            };
                            let what = Carried::Connections(ids);
                            self.carry = Some(Carry::new(ui, &response, what));
                        }
                    }
                }
                let rect = Rect::from_min_max(
                    pos2(ui.max_rect().left(), top),
                    pos2(ui.max_rect().right(), ui.cursor().top()),
                );
                zones.push(Zone {
                    rect,
                    rows: zone_rows,
                });
            }
            let place = |name: &str, target: &str, after: bool| {
                folders::place(order, all_folders, name, target, after);
            };
            if let Some(o) = self.drag_over(ui, all, &groups, &zones, place, info) {
                out = Some(o);
            }
        });
        out
    }

    /// Follows what is being dragged and, when it is dropped, does it: a connection changes its
    /// place within its group, or its folder over another one; a folder goes between others.
    fn drag_over(
        &mut self,
        ui: &mut Ui,
        all: &[&Profile],
        groups: &[Group<'_>],
        zones: &[Zone],
        place: impl FnOnce(&str, &str, bool),
        info: &dyn Fn(&Profile) -> RowInfo,
    ) -> Option<ListOut> {
        let carry = self.carry.as_ref()?;
        let ctx = ui.ctx().clone();
        let phase = drag::phase(&ctx);
        let (Some(at), Some(pointer)) = (carry.rect(&ctx), ctx.pointer_latest_pos()) else {
            self.carry = None;
            return None;
        };
        if phase == Phase::Cancelled {
            self.carry = None;
            return None;
        }
        drag::edge_scroll(ui);
        let p = palette(ui);
        let mut out = None;
        match &carry.what {
            Carried::Connections(ids) => {
                let moving: Vec<&Profile> = all
                    .iter()
                    .copied()
                    .filter(|p| ids.contains(&p.id))
                    .collect();
                // A favorite is shown with the favorites whatever its folder: it stays there.
                let strip = (moving.iter().any(|p| !p.favorite && !p.folder.is_empty())
                    && !groups.iter().any(|g| g.kind == Kind::Others))
                .then(|| drag::no_folder_strip(ui, tr(i18n::DROP_NO_FOLDER)));
                let over = zones
                    .iter()
                    .position(|z| z.rect.y_range().contains(pointer.y));
                let from = groups
                    .iter()
                    .position(|g| ids.len() == 1 && g.items.iter().any(|p| p.id == ids[0]));
                if let Some(over) = over
                    && from == Some(over)
                {
                    let rows = &zones[over].rows;
                    let rects: Vec<Rect> = rows.iter().map(|(_, r)| *r).collect();
                    let was = rows.iter().position(|(id, _)| *id == ids[0]);
                    let gap = drag::gap(&rects, pointer.y);
                    if was.is_some_and(|was| gap != was && gap != was + 1) {
                        if phase == Phase::Dropped {
                            out = Some(ListOut::Move {
                                id: ids[0],
                                target: rows[gap.saturating_sub(1)].0,
                                after: gap > 0,
                            });
                        } else {
                            drag::mark_gap(ui, &rects, gap);
                        }
                    }
                } else {
                    let target = match (over, strip) {
                        (Some(over), _) => groups[over].folder().map(|f| (f, zones[over].rect)),
                        (None, Some(strip)) if strip.y_range().contains(pointer.y) => {
                            Some(("", strip))
                        }
                        _ => None,
                    };
                    let target = target
                        .filter(|(f, _)| moving.iter().any(|p| !p.favorite && p.folder != *f));
                    if let Some((folder, rect)) = target {
                        if phase == Phase::Dropped {
                            let ids = moving.iter().filter(|p| !p.favorite).map(|p| p.id);
                            out = Some(ListOut::SetFolder(ids.collect(), folder.to_owned()));
                        } else {
                            drag::mark_group(ui, rect);
                        }
                    }
                }
                if phase == Phase::Dropped {
                    for id in ids {
                        drag::land(ui, row_id(*id), at);
                    }
                } else if let Some(first) = moving.first() {
                    let info = info(first);
                    let several = (moving.len() > 1).then(|| {
                        i18n::count(moving.len(), i18n::CONNECTION_ONE, i18n::CONNECTION_MANY)
                    });
                    drag::card(ui, at, |painter, rect| {
                        painter.rect_filled(rect, 8.0, p.raised);
                        paint_tile(painter, rect, &info);
                        let (name, summary) = match &several {
                            Some(count) => (count.as_str(), first.name.as_str()),
                            None => (first.name.as_str(), info.summary.as_str()),
                        };
                        paint_text(painter, rect, name, summary, 0.0, p);
                    });
                }
            }
            Carried::Folder(name) => {
                let folders: Vec<(&str, Rect)> = groups
                    .iter()
                    .zip(zones)
                    .filter_map(|(g, z)| match g.kind {
                        Kind::Folder(f) => Some((f, z.rect)),
                        _ => None,
                    })
                    .collect();
                let rects: Vec<Rect> = folders.iter().map(|(_, r)| *r).collect();
                let from = folders.iter().position(|(f, _)| f == name);
                let gap = drag::gap(&rects, pointer.y);
                let moves = from.is_some_and(|from| gap != from && gap != from + 1);
                if phase == Phase::Dropped {
                    drag::land(ui, folder_id(name), at);
                    if moves && let Some((target, _)) = folders.get(gap.saturating_sub(1)) {
                        place(name, target, gap > 0);
                    }
                } else {
                    if moves {
                        drag::mark_gap(ui, &rects, gap);
                    }
                    drag::card(ui, at, |painter, rect| {
                        painter.rect_filled(rect, 8.0, p.raised);
                        paint_folder(painter, rect, name, None, rect.right() - 8.0, p);
                    });
                }
            }
        }
        if phase == Phase::Dropped {
            self.carry = None;
        }
        out
    }

    /// Whether this is in the air: its row stays behind, faded.
    fn carries(&self, what: impl Fn(&Carried) -> bool) -> bool {
        self.carry.as_ref().is_some_and(|c| what(&c.what))
    }

    /// What can be done with the chosen ones, at the bottom so choosing doesn't move the rows.
    fn selection_bar(
        &mut self,
        ui: &mut Ui,
        shown: &[&Profile],
        chosen: &[&Profile],
    ) -> Option<ListOut> {
        let p = palette(ui);
        let ids = || chosen.iter().map(|p| p.id).collect::<Vec<_>>();
        let mut out = None;
        Panel::bottom("connections-picked")
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::new().inner_margin(Margin {
                top: 8,
                ..Margin::ZERO
            }))
            .show(ui, |ui| {
                Frame::new()
                    .fill(p.raised)
                    .stroke(Stroke::new(1.0, p.line))
                    .corner_radius(theme::RADIUS_CARD)
                    .inner_margin(Margin::symmetric(9, 6))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let mut all = chosen.len() == shown.len();
                            let text =
                                i18n::count(chosen.len(), i18n::SELECTED_ONE, i18n::SELECTED_MANY);
                            if controls::check(ui, &mut all, text).changed() {
                                self.picked.clear();
                                if all {
                                    self.picked.extend(shown.iter().map(|p| p.id));
                                }
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let text = tr(i18n::CLEAR_SELECTION);
                                if icon_button(ui, &icons::CLOSE, text).clicked() {
                                    self.picked.clear();
                                }
                            });
                        });
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            if icon_button(ui, &icons::EXTERNAL, tr(i18n::OPEN)).clicked() {
                                out = Some(ListOut::Open(ids()));
                            }
                            let on = chosen.iter().all(|p| p.favorite);
                            let text = tr(favorite_text(on));
                            if icons::star(ui, on, text).clicked() {
                                out = Some(ListOut::Favorite(ids(), !on));
                            }
                            let text = tr(i18n::MOVE_TO_FOLDER);
                            if icon_button(ui, &icons::FOLDER, text).clicked() {
                                self.move_to_folder(chosen);
                            }
                            if icon_button(ui, &icons::TRASH, tr(i18n::DELETE)).clicked() {
                                out = Some(ListOut::Delete(ids()));
                            }
                        });
                    });
            });
        out
    }

    /// The keys of the list. The rest of the window has its own Ctrl+A and Delete, so they are
    /// only the list's while the mouse is over it and nothing has the keyboard.
    fn keys(
        &mut self,
        ui: &Ui,
        area: Rect,
        shown: &[&Profile],
        chosen: &[&Profile],
    ) -> Option<ListOut> {
        let ctx = ui.ctx();
        let over = ctx
            .pointer_latest_pos()
            .is_some_and(|pos| area.contains(pos));
        if !over
            || ctx.memory(|m| m.focused().is_some() || m.top_modal_layer().is_some())
            || egui::Popup::is_any_open(ctx)
        {
            return None;
        }
        let mut out = None;
        ctx.input_mut(|i| {
            if i.consume_key(Modifiers::COMMAND, Key::A) {
                self.picked.extend(shown.iter().map(|p| p.id));
            }
            if !chosen.is_empty() && i.consume_key(Modifiers::NONE, Key::Escape) {
                self.picked.clear();
            }
            if !chosen.is_empty() && i.consume_key(Modifiers::NONE, Key::Delete) {
                out = Some(ListOut::Delete(chosen.iter().map(|p| p.id).collect()));
            }
        });
        out
    }

    fn move_to_folder(&mut self, profiles: &[&Profile]) {
        // The folder they are in, if it is the same for all.
        let folder = profiles.first().map(|p| p.folder.as_str()).unwrap_or("");
        let same = profiles.iter().all(|p| p.folder == folder);
        self.moving = Some(Moving {
            profiles: profiles.iter().map(|p| p.id).collect(),
            folder: if same {
                folder.to_owned()
            } else {
                String::new()
            },
        });
    }

    /// The header of a folder: its box chooses everything in it, the rest collapses it. Also says
    /// whether to move it one place: `false`, up; `true`, down.
    fn folder_header(
        &mut self,
        ui: &mut Ui,
        name: &str,
        items: &[&Profile],
        filtering: bool,
        folded: &mut BTreeSet<String>,
    ) -> (Option<ListOut>, Option<bool>) {
        let p = palette(ui);
        let open = filtering || !folded.contains(name);
        ui.add_space(3.0);
        // What the search finds is always in sight: there is nothing to collapse or arrange
        // meanwhile.
        let sense = if filtering {
            Sense::hover()
        } else {
            Sense::click_and_drag()
        };
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
        let id = folder_id(name);
        let response = ui.interact(rect, id, sense);
        response.widget_info(|| WidgetInfo::selected(Role::Button, !filtering, open, name));
        let picked = items.iter().filter(|p| self.picked.contains(&p.id)).count();
        let all = picked == items.len();
        let hovered = response.contains_pointer();
        let right = Rect::from_min_max(pos2(rect.right() - 30.0, rect.top()), rect.max);
        let tick = ui.interact(right, response.id.with("tick"), Sense::click());
        tick.widget_info(|| {
            let label = format!("{} {name}", tr(i18n::SELECT));
            WidgetInfo::selected(Role::CheckBox, true, all, label)
        });
        if tick.clicked() {
            for profile in items {
                if all {
                    self.picked.remove(&profile.id);
                } else {
                    self.picked.insert(profile.id);
                }
            }
        } else if response.clicked() && !folded.remove(name) {
            folded.insert(name.to_owned());
        }
        if response.drag_started_by(egui::PointerButton::Primary) {
            let what = Carried::Folder(name.to_owned());
            self.carry = Some(Carry::new(ui, &response, what));
        }

        let mut painter = ui.painter().clone();
        if self.carries(|c| matches!(c, Carried::Folder(f) if f == name)) {
            painter.set_opacity(drag::LEFT_BEHIND);
        }
        let painter = &painter;
        let rect = drag::glide(ui, id, rect);
        let y = rect.center().y;
        if (hovered && !filtering) || response.has_focus() {
            painter.rect_filled(rect, 7.0, p.raised);
        }
        let square = |x: f32, size: f32| Rect::from_center_size(pos2(x, y), vec2(size, size));
        if hovered || tick.has_focus() || picked > 0 {
            let at = square(rect.right() - 15.0, 15.0);
            let t = f32::from(u8::from(all));
            controls::paint_check(painter, at, t, tick.hovered(), p);
            if picked > 0 && !all {
                painter.hline(at.shrink(4.0).x_range(), y, Stroke::new(2.0, p.accent_ink));
            }
        } else {
            painter.text(
                pos2(rect.right() - 15.0, y),
                egui::Align2::CENTER_CENTER,
                i18n::number(items.len()),
                theme::small(),
                p.muted,
            );
        }
        paint_folder(painter, rect, name, Some(open), right.left(), p);

        let (mut out, mut to) = (None, None);
        controls::context_menu(&response, |ui| {
            if ui.button(tr(i18n::OPEN_ALL)).clicked() {
                out = Some(ListOut::Open(items.iter().map(|p| p.id).collect()));
                ui.close();
            }
            if ui.button(tr(i18n::FOLDER_RENAME)).clicked() {
                self.move_to_folder(items);
                ui.close();
            }
            if !filtering {
                for (text, down) in [(i18n::MOVE_UP, false), (i18n::MOVE_DOWN, true)] {
                    if ui.button(tr(text)).clicked() {
                        to = Some(down);
                        ui.close();
                    }
                }
            }
        });
        (out, to)
    }

    /// A connection: its row, and the box that chooses it over its icon.
    fn row(
        &mut self,
        ui: &mut Ui,
        profile: &Profile,
        info: &RowInfo,
        chosen: &[&Profile],
        rows: &[ProfileId],
    ) -> (egui::Response, Option<ListOut>) {
        let p = palette(ui);
        let mut out = None;
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 46.0), Sense::hover());
        // Its own id: the hover buttons of another row change the automatic ones, and a drag
        // would be lost halfway.
        let id = row_id(profile.id);
        let response = ui.interact(rect, id, Sense::click_and_drag());
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &profile.name));
        let left = Rect::from_min_size(rect.min, vec2(40.0, rect.height()));
        let tick = ui.interact(left, id.with("tick"), Sense::click());
        let picked = self.picked.contains(&profile.id);
        tick.widget_info(|| {
            let label = format!("{} {}", tr(i18n::SELECT), profile.name);
            WidgetInfo::selected(Role::CheckBox, true, picked, label)
        });
        // While something is dragged, the rows under it stay still.
        let hovered = response.contains_pointer() && self.carry.is_none();
        let mut painter = ui.painter().clone();
        if self.carries(|c| matches!(c, Carried::Connections(ids) if ids.contains(&profile.id))) {
            painter.set_opacity(drag::LEFT_BEHIND);
        }
        let painter = &painter;
        let rect = drag::glide(ui, id, rect);
        if picked || info.active {
            painter.rect_filled(rect, 8.0, p.selection);
        } else if hovered || response.has_focus() {
            painter.rect_filled(rect, 8.0, p.raised);
        }
        if info.active {
            let bar = Rect::from_min_size(rect.min + vec2(0.0, 13.0), vec2(3.0, 20.0));
            painter.rect_filled(bar, 1.5, p.accent);
        }
        // The box takes the place of the icon when it is of use.
        if picked || !chosen.is_empty() || tick.hovered() || tick.has_focus() {
            let t = ui.ctx().animate_bool_with_time(tick.id, picked, 0.1);
            let at = Rect::from_center_size(tile_rect(rect).center(), vec2(16.0, 16.0));
            controls::paint_check(painter, at, t, tick.hovered(), p);
        } else {
            paint_tile(painter, rect, info);
        }
        if let Some(color) = info.dot {
            let at = tile_rect(rect).right_bottom() - vec2(1.5, 1.5);
            painter.circle(at, 4.0, color, Stroke::new(2.0, p.panel));
        }

        // With some chosen, what can be done is for all of them, at the bottom.
        let buttons = hovered && chosen.is_empty();
        let room = if buttons { 76.0 } else { 0.0 };
        paint_text(painter, rect, &profile.name, &info.summary, room, p);

        let favorite = favorite_text(profile.favorite);
        if buttons {
            let buttons = Rect::from_min_max(pos2(rect.right() - 80.0, rect.top()), rect.max);
            ui.scope_builder(egui::UiBuilder::new().max_rect(buttons), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                ui.horizontal_centered(|ui| {
                    if icons::star(ui, profile.favorite, tr(favorite)).clicked() {
                        out = Some(ListOut::Favorite(vec![profile.id], !profile.favorite));
                    }
                    if icon_button(ui, &icons::EDIT, tr(i18n::EDIT)).clicked() {
                        out = Some(ListOut::Edit(profile.id));
                    }
                    if icon_button(ui, &icons::TRASH, tr(i18n::DELETE)).clicked() {
                        out = Some(ListOut::Delete(vec![profile.id]));
                    }
                });
            });
        }

        // The menu is for all the chosen ones if it opens on one of them.
        let several = picked && chosen.len() > 1;
        let ids = || -> Vec<ProfileId> {
            if several {
                chosen.iter().map(|p| p.id).collect()
            } else {
                vec![profile.id]
            }
        };
        let on = if several {
            chosen.iter().all(|p| p.favorite)
        } else {
            profile.favorite
        };
        controls::context_menu(&response, |ui| {
            if several {
                let text = i18n::count(chosen.len(), i18n::CONNECTION_ONE, i18n::CONNECTION_MANY);
                ui.label(RichText::new(text).small().color(p.muted));
            }
            if ui.button(tr(i18n::OPEN)).clicked() {
                out = Some(ListOut::Open(ids()));
                ui.close();
            }
            if ui.button(tr(favorite_text(on))).clicked() {
                out = Some(ListOut::Favorite(ids(), !on));
                ui.close();
            }
            if ui.button(tr(i18n::MOVE_TO_FOLDER)).clicked() {
                let one = [profile];
                self.move_to_folder(if several { chosen } else { &one });
                ui.close();
            }
            ui.separator();
            if !several && ui.button(tr(i18n::EDIT)).clicked() {
                out = Some(ListOut::Edit(profile.id));
                ui.close();
            }
            if ui.button(tr(i18n::DELETE)).clicked() {
                out = Some(ListOut::Delete(ids()));
                ui.close();
            }
        });

        let mods = ui.input(|i| i.modifiers);
        if tick.clicked() || (response.clicked() && (mods.command || mods.shift)) {
            self.choose(profile.id, mods.shift, rows);
        } else if response.clicked() && out.is_none() {
            out = Some(ListOut::Open(vec![profile.id]));
        }
        (response, out)
    }

    /// Asks for the folder. `folders` are the ones there are, to choose with a click.
    pub fn dialog(
        &mut self,
        ctx: &Context,
        folders: &[String],
        profiles: &[Profile],
    ) -> Option<ListOut> {
        let moving = self.moving.as_mut()?;
        let (mut save, mut close) = (false, false);
        let modal = dialog(ctx, "connection-folder").show(ctx, |ui| {
            ui.set_width(340.0);
            ui.heading(tr(i18n::FOLDER));
            let count = i18n::count(
                moving.profiles.len(),
                i18n::CONNECTION_ONE,
                i18n::CONNECTION_MANY,
            );
            ui.label(RichText::new(count).small().weak());
            ui.add_space(6.0);
            let field = ui.add(
                TextEdit::singleline(&mut moving.folder)
                    .hint_text(tr(i18n::NEW_FOLDER))
                    .desired_width(f32::INFINITY),
            );
            field.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, tr(i18n::FOLDER)));
            // Enter is read before asking for the focus again, which would hide that it was lost.
            if field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                save = true;
            }
            field.request_focus();
            if !folders.is_empty() {
                ui.add_space(8.0);
                let p = palette(ui);
                ui.label(RichText::new(tr(i18n::FOLDERS)).small().color(p.muted));
                ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let inside = |f: &str| {
                        let mut moved = profiles.iter().filter(|p| moving.profiles.contains(&p.id));
                        moved.all(|p| p.folder == f)
                    };
                    for name in folders {
                        if controls::nav_item(ui, &icons::FOLDER, name, inside(name)).clicked() {
                            moving.folder.clone_from(name);
                            save = true;
                        }
                    }
                    if !inside("")
                        && controls::nav_item(ui, &icons::CLOSE, tr(i18n::OUT_OF_FOLDER), false)
                            .clicked()
                    {
                        moving.folder.clear();
                        save = true;
                    }
                });
            }
            ui.add_space(10.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                save |= ui.add(theme::primary_button(ui, tr(i18n::SAVE))).clicked();
                close = ui.button(tr(i18n::CANCEL)).clicked();
            });
        });
        let out = save
            .then(|| ListOut::SetFolder(moving.profiles.clone(), moving.folder.trim().to_owned()));
        if save || close || modal.should_close() {
            self.moving = None;
        }
        out
    }
}

fn favorite_text(on: bool) -> thunderdb_core::Text {
    if on {
        i18n::REMOVE_FAVORITE
    } else {
        i18n::ADD_FAVORITE
    }
}

fn tile_rect(row: Rect) -> Rect {
    Rect::from_center_size(pos2(row.left() + 23.0, row.center().y), vec2(28.0, 28.0))
}

/// The icon of a connection's kind, in its colour.
fn paint_tile(painter: &Painter, row: Rect, info: &RowInfo) {
    let tile = tile_rect(row);
    painter.rect_filled(tile, 7.0, info.tint.gamma_multiply(0.16));
    icons::paint(painter, tile.shrink(6.0), &info.icon, info.tint);
}

/// The two lines of a connection, leaving `room` on the right.
fn paint_text(painter: &Painter, row: Rect, name: &str, summary: &str, room: f32, p: &Palette) {
    let mut text = row.shrink2(vec2(9.0, 5.0));
    text.min.x = tile_rect(row).right() + 9.0;
    text.max.x -= room;
    let (top, bottom) = text.split_top_bottom_at_fraction(0.55);
    paint_line(painter, top, name, theme::semibold(13.5), p.ink, false);
    paint_line(painter, bottom, summary, theme::small(), p.muted, false);
}

/// The arrow (if it says whether it is open), the icon and the name of a folder.
fn paint_folder(
    painter: &Painter,
    rect: Rect,
    name: &str,
    open: Option<bool>,
    right: f32,
    p: &Palette,
) {
    let y = rect.center().y;
    let square = |x: f32, size: f32| Rect::from_center_size(pos2(x, y), vec2(size, size));
    if let Some(open) = open {
        let arrow = if open {
            &icons::CHEVRON_DOWN
        } else {
            &icons::CHEVRON_RIGHT
        };
        icons::paint(painter, square(rect.left() + 9.0, 12.0), arrow, p.muted);
    }
    let icon = square(rect.left() + 26.0, 15.0);
    icons::paint(painter, icon, &icons::FOLDER, p.muted);
    let x = rect.left() + 39.0;
    let job = line_job(name, theme::semibold(13.0), p.ink, right - x);
    let galley = painter.layout_job(job);
    painter.galley(pos2(x, y - galley.size().y / 2.0), galley, p.ink);
}

/// Puts `id` before or after `target`. Says whether anything changed.
pub fn move_profile(
    profiles: &mut Vec<Profile>,
    id: ProfileId,
    target: ProfileId,
    after: bool,
) -> bool {
    if id == target {
        return false;
    }
    let Some(from) = profiles.iter().position(|p| p.id == id) else {
        return false;
    };
    let profile = profiles.remove(from);
    let Some(to) = profiles.iter().position(|p| p.id == target) else {
        profiles.insert(from, profile);
        return false;
    };
    profiles.insert(to + usize::from(after), profile);
    true
}
