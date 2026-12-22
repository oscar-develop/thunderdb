//! The list of connections of the sidebar: favorites, folders and the rest, with a search and
//! several chosen at once.

use std::collections::BTreeSet;

use eframe::egui::{
    self, Align, Color32, Context, Frame, Id, Key, Layout, Margin, Modifiers, Panel, Rect,
    RichText, Role, ScrollArea, Sense, Stroke, StrokeKind, TextEdit, Ui, WidgetInfo, pos2, vec2,
};
use thunderdb_core::module::Icon;
use thunderdb_core::search::fold;
use thunderdb_core::{Profile, ProfileId};

use crate::i18n::{self, tr};
use crate::theme::{self, Palette, dialog, palette};
use crate::widgets::controls;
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

/// Favorites first, then the folders by name, then the ones without a folder.
fn groups<'a>(shown: &[&'a Profile]) -> Vec<Group<'a>> {
    let folders: BTreeSet<&str> = shown
        .iter()
        .filter(|p| !p.favorite && !p.folder.is_empty())
        .map(|p| p.folder.as_str())
        .collect();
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

    /// Draws the list. `profiles` are the ones of the kind in sight; `folded` are the collapsed
    /// folders.
    pub fn ui(
        &mut self,
        ui: &mut Ui,
        profiles: Option<&[&Profile]>,
        folded: &mut BTreeSet<String>,
        info: &dyn Fn(&Profile) -> RowInfo,
    ) -> Option<ListOut> {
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
        let groups = groups(&shown);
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
        let mut drag = Drag::default();
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            for (index, group) in groups.iter().enumerate() {
                let top = ui.cursor().top();
                match group.kind {
                    Kind::Folder(name) => {
                        let o = self.folder_header(ui, name, &group.items, filtering, folded);
                        out = out.take().or(o);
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
                        drag.rows.push((index, profile.id, response.rect));
                        if response.dragged() {
                            drag.from = Some((index, profile.id, false));
                        } else if response.drag_stopped() {
                            drag.from = Some((index, profile.id, true));
                        }
                    }
                }
                let rect = Rect::from_min_max(
                    pos2(ui.max_rect().left(), top),
                    pos2(ui.max_rect().right(), ui.cursor().top()),
                );
                drag.groups.push(rect);
            }
            if let Some(o) = drag.finish(ui, &groups) {
                out = Some(o);
            }
        });
        out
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

    /// The header of a folder: its box chooses everything in it, the rest collapses it.
    fn folder_header(
        &mut self,
        ui: &mut Ui,
        name: &str,
        items: &[&Profile],
        filtering: bool,
        folded: &mut BTreeSet<String>,
    ) -> Option<ListOut> {
        let p = palette(ui);
        let open = filtering || !folded.contains(name);
        ui.add_space(3.0);
        // What the search finds is always in sight: there is nothing to collapse meanwhile.
        let sense = if filtering {
            Sense::hover()
        } else {
            Sense::click()
        };
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
        let response = ui.interact(rect, ui.scope_id().with(("folder", name)), sense);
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

        let painter = ui.painter();
        let y = rect.center().y;
        if (hovered && !filtering) || response.has_focus() {
            painter.rect_filled(rect, 7.0, p.raised);
        }
        let square = |x: f32, size: f32| Rect::from_center_size(pos2(x, y), vec2(size, size));
        let arrow = if open {
            &icons::CHEVRON_DOWN
        } else {
            &icons::CHEVRON_RIGHT
        };
        icons::paint(painter, square(rect.left() + 9.0, 12.0), arrow, p.muted);
        icons::paint(
            painter,
            square(rect.left() + 26.0, 15.0),
            &icons::FOLDER,
            p.muted,
        );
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
        let x = rect.left() + 39.0;
        let job = line_job(name, theme::semibold(13.0), p.ink, right.left() - x);
        let galley = painter.layout_job(job);
        painter.galley(pos2(x, y - galley.size().y / 2.0), galley, p.ink);

        let mut out = None;
        controls::context_menu(&response, |ui| {
            if ui.button(tr(i18n::OPEN_ALL)).clicked() {
                out = Some(ListOut::Open(items.iter().map(|p| p.id).collect()));
                ui.close();
            }
            if ui.button(tr(i18n::FOLDER_RENAME)).clicked() {
                self.move_to_folder(items);
                ui.close();
            }
        });
        out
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
        let id: Id = ui.scope_id().with(("profile-row", profile.id));
        let response = ui.interact(rect, id, Sense::click_and_drag());
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &profile.name));
        let left = Rect::from_min_size(rect.min, vec2(40.0, rect.height()));
        let tick = ui.interact(left, id.with("tick"), Sense::click());
        let picked = self.picked.contains(&profile.id);
        tick.widget_info(|| {
            let label = format!("{} {}", tr(i18n::SELECT), profile.name);
            WidgetInfo::selected(Role::CheckBox, true, picked, label)
        });
        let hovered = response.contains_pointer();
        let painter = ui.painter();
        if picked || info.active {
            painter.rect_filled(rect, 8.0, p.selection);
        } else if response.dragged() || hovered || response.has_focus() {
            painter.rect_filled(rect, 8.0, p.raised);
        }
        if info.active {
            let bar = Rect::from_min_size(rect.min + vec2(0.0, 13.0), vec2(3.0, 20.0));
            painter.rect_filled(bar, 1.5, p.accent);
        }
        let tile =
            Rect::from_center_size(pos2(rect.left() + 23.0, rect.center().y), vec2(28.0, 28.0));
        // The box takes the place of the icon when it is of use.
        if picked || !chosen.is_empty() || tick.hovered() || tick.has_focus() {
            let t = ui.ctx().animate_bool_with_time(tick.id, picked, 0.1);
            let at = Rect::from_center_size(tile.center(), vec2(16.0, 16.0));
            controls::paint_check(painter, at, t, tick.hovered(), p);
        } else {
            painter.rect_filled(tile, 7.0, info.tint.gamma_multiply(0.16));
            icons::paint(painter, tile.shrink(6.0), &info.icon, info.tint);
        }
        if let Some(color) = info.dot {
            let at = tile.right_bottom() - vec2(1.5, 1.5);
            painter.circle(at, 4.0, color, Stroke::new(2.0, p.panel));
        }

        let mut text = rect.shrink2(vec2(9.0, 5.0));
        text.min.x = tile.right() + 9.0;
        // With some chosen, what can be done is for all of them, at the bottom.
        let buttons = hovered && chosen.is_empty();
        if buttons {
            text.max.x -= 76.0;
        }
        let (top, bottom) = text.split_top_bottom_at_fraction(0.55);
        let name = theme::semibold(13.5);
        paint_line(painter, top, &profile.name, name, p.ink, false);
        paint_line(
            painter,
            bottom,
            &info.summary,
            theme::small(),
            p.muted,
            false,
        );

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

    /// Asks for the folder. `folders` are the ones there are, to choose without typing.
    pub fn dialog(&mut self, ctx: &Context, folders: &BTreeSet<String>) -> Option<ListOut> {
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
                    .hint_text(tr(i18n::NO_FOLDER))
                    .desired_width(f32::INFINITY),
            );
            field.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, tr(i18n::FOLDER)));
            // Enter is read before asking for the focus again, which would hide that it was lost.
            if field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                save = true;
            }
            field.request_focus();
            if !folders.is_empty() {
                ui.add_space(4.0);
                ScrollArea::vertical().max_height(150.0).show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for folder in folders {
                            if ui.add(controls::small_button(folder)).clicked() {
                                moving.folder.clone_from(folder);
                            }
                        }
                    });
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

/// A row being dragged: within its group it changes the order; over another one, the folder.
#[derive(Default)]
struct Drag {
    /// Group, connection and place of every row in sight.
    rows: Vec<(usize, ProfileId, Rect)>,
    groups: Vec<Rect>,
    /// Group and connection of the dragged one, and whether it has just been let go.
    from: Option<(usize, ProfileId, bool)>,
}

impl Drag {
    fn finish(&self, ui: &Ui, groups: &[Group<'_>]) -> Option<ListOut> {
        let (from, id, dropped) = self.from?;
        let pointer = ui.input(|i| i.pointer.latest_pos())?;
        let p: &Palette = palette(ui);
        if !dropped {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        }
        let over = self
            .groups
            .iter()
            .position(|r| r.y_range().contains(pointer.y))
            .unwrap_or(from);
        if over != from {
            // A favorite is shown with the favorites whatever its folder.
            let folder = groups.get(over)?.folder()?;
            if groups.get(from)?.kind == Kind::Favorites {
                return None;
            }
            if dropped {
                return Some(ListOut::SetFolder(vec![id], folder.to_owned()));
            }
            ui.painter().rect_stroke(
                self.groups[over],
                8.0,
                Stroke::new(1.5, p.accent),
                StrokeKind::Inside,
            );
            return None;
        }
        let rows: Vec<(ProfileId, Rect)> = self
            .rows
            .iter()
            .filter(|(group, ..)| *group == from)
            .map(|(_, id, rect)| (*id, *rect))
            .collect();
        let at = rows.iter().position(|(row, _)| *row == id)?;
        // The gap the pointer is over: 0 is before the first row.
        let slot = rows
            .iter()
            .filter(|(_, r)| r.center().y < pointer.y)
            .count();
        if slot == at || slot == at + 1 {
            return None;
        }
        let (target, rect) = rows[slot.saturating_sub(1)];
        if dropped {
            return Some(ListOut::Move {
                id,
                target,
                after: slot > 0,
            });
        }
        let y = if slot == 0 {
            rect.top() - 1.0
        } else {
            rect.bottom() + 1.0
        };
        ui.painter()
            .hline(rect.x_range(), y, Stroke::new(2.0, p.accent));
        None
    }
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
