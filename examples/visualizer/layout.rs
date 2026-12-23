//! Resizable sections, floated sections, native windows, and chart plumbing.

use super::*;

impl Visualizer {
    /// # Section Open
    ///
    /// Draws a section header and reports whether its body should show.
    ///
    /// `key` is `scope/name`. The header has a collapse button, a pop or dock
    /// button, and `title`. The collapsed state is kept as `scope/section/name`
    /// with the charts', so it carries across turns and Reset. A popped
    /// section shows in its own window through [`Self::show_floated`], not here.
    pub(super) fn section_open(&mut self, ui: &mut egui::Ui, key: &str, title: &str) -> bool {
        let (scope, name) = key.split_once('/').unwrap_or((key, key));
        let collapse_key = format!("{scope}/section/{name}");
        self.charts.note_seen(&collapse_key);
        let open = !self.charts.is_collapsed(&collapse_key);
        let floated = self.floated.contains(key);
        ui.horizontal(|ui| {
            if ui.small_button(if open { "−" } else { "+" }).on_hover_text(if open { "Collapse this section" } else { "Expand this section" }).clicked() {
                self.charts.toggle(&collapse_key);
            }
            if ui.small_button(if floated { "dock" } else { "pop" }).on_hover_text(if floated { "Put this section back in its window." } else { "Move this section into its own window." }).clicked() {
                if floated { self.floated.remove(key); }
                else { self.floated.insert(key.to_string()); }
            }
            ui.strong(title);
        });
        open && !floated
    }

    /// # Show Section
    ///
    /// Draws the header of section `key` and, when it is open and docked,
    /// its body in a resizable frame. A collapsed or popped section has no
    /// body height here.
    pub(super) fn show_section(&mut self, ui: &mut egui::Ui, key: &str, title: &str) {
        if !self.section_open(ui, key, title) {
            return;
        }
        self.resize_body(ui, key, |this, ui| this.render_section(ui, key));
    }

    /// # Resize Body
    ///
    /// Draws `body` with a drag handle under it, and for Coin held a handle
    /// on its right edge.
    ///
    /// Until the user drags a handle, the section keeps its natural size:
    /// the full content, with no inner scroll. A stored size in
    /// [`Self::section_size`] is used only after a drag, and then content
    /// that does not fit scrolls inside. Double-clicking a handle clears
    /// that axis and the section returns to its natural size. The goods
    /// table, when docked, still fills the leftover height in the window.
    pub(super) fn resize_body(&mut self, ui: &mut egui::Ui, key: &str, body: impl FnOnce(&mut Self, &mut egui::Ui)) {
        let stored = self.section_size.get(key).copied();
        let avail_w = ui.available_width();
        let leftover = ui.available_height();
        // The goods table fills leftover height so shrinking a section above
        // it, or docking the table back, gives the table a usable size.
        let height = if key == "goods/table" {
            Some(leftover.max(SECTION_MIN_H))
        } else {
            stored.map(|s| s.y).filter(|&y| y > 0.0).map(|y| y.clamp(SECTION_MIN_H, SECTION_MAX_H))
        };
        let width_fixed = stored.map(|s| s.x).filter(|&x| x > 0.0);
        let width = if section_resize_width(key) {
            width_fixed
                .map(|w| w.clamp(SECTION_MIN_W, avail_w.max(SECTION_MIN_W)))
                .unwrap_or(avail_w)
        } else {
            avail_w
        };

        let mut next = stored.unwrap_or(egui::Vec2::ZERO);
        let mut changed = false;
        let mut clear_y = false;
        let mut clear_x = false;
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                let content_h = if let Some(h) = height {
                    let body_h = (h - SECTION_HANDLE).max(SECTION_MIN_H);
                    ui.allocate_ui(egui::vec2(width, body_h), |ui| {
                        ui.set_min_size(egui::vec2(width, body_h));
                        ui.set_max_size(egui::vec2(width, body_h));
                        ui.set_clip_rect(ui.max_rect().intersect(ui.clip_rect()));
                        if section_scrolls(key) {
                            egui::ScrollArea::both()
                                .id_salt(format!("section_scroll/{key}"))
                                .auto_shrink([false, false])
                                .show(ui, |ui| body(self, ui));
                        } else {
                            body(self, ui);
                        }
                    });
                    body_h
                } else {
                    let inner = ui.scope(|ui| {
                        ui.set_min_width(width);
                        ui.set_max_width(width);
                        body(self, ui);
                    });
                    inner.response.rect.height()
                };
                let (handle, resp) = ui.allocate_exact_size(egui::vec2(width, SECTION_HANDLE), egui::Sense::click_and_drag());
                let hover = resp.hovered() || resp.dragged();
                if hover {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
                }
                let color = if hover {
                    ui.visuals().widgets.active.bg_fill
                } else {
                    ui.visuals().widgets.noninteractive.bg_stroke.color
                };
                let mid = handle.center();
                ui.painter().hline(mid.x - 18.0..=mid.x + 18.0, mid.y, egui::Stroke::new(2.0, color));
                if resp.double_clicked() {
                    clear_y = true;
                } else if resp.dragged() {
                    let base = height.unwrap_or(content_h + SECTION_HANDLE);
                    next.y = (base + resp.drag_delta().y).clamp(SECTION_MIN_H, SECTION_MAX_H);
                    changed = true;
                }
                resp.on_hover_text("Drag to change this section's height. Double-click to restore its natural height.");
            });
            if section_resize_width(key) {
                let side_h = height.unwrap_or(0.0).max(SECTION_MIN_H + SECTION_HANDLE);
                // When height is natural, the vertical layout already ran and
                // this side handle cannot see its content height, so it uses
                // the leftover of this row, which is enough to grab.
                let side_h = if height.is_some() { side_h } else { ui.available_height().max(SECTION_HANDLE) };
                let (handle, resp) = ui.allocate_exact_size(egui::vec2(SECTION_HANDLE, side_h), egui::Sense::click_and_drag());
                let hover = resp.hovered() || resp.dragged();
                if hover {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                }
                let color = if hover {
                    ui.visuals().widgets.active.bg_fill
                } else {
                    ui.visuals().widgets.noninteractive.bg_stroke.color
                };
                let mid = handle.center();
                ui.painter().vline(mid.x, mid.y - 18.0..=mid.y + 18.0, egui::Stroke::new(2.0, color));
                if resp.double_clicked() {
                    clear_x = true;
                } else if resp.dragged() {
                    next.x = (width + resp.drag_delta().x).clamp(SECTION_MIN_W, 4000.0);
                    changed = true;
                }
                resp.on_hover_text("Drag to change this section's width. Double-click to restore its natural width.");
            }
        });
        if clear_y {
            next.y = 0.0;
            changed = true;
        }
        if clear_x {
            next.x = 0.0;
            changed = true;
        }
        if changed {
            if next.x <= 0.0 && next.y <= 0.0 {
                self.section_size.remove(key);
            } else {
                self.section_size.insert(key.to_string(), next);
            }
        }
    }

    /// # Section Title
    ///
    /// The title of the section `key`, which follows the selected good or actor.
    pub(super) fn section_title(&self, key: &str) -> String {
        let good = self.selected_good.map(|id| good_name(&self.state, id)).unwrap_or_else(|| "good".to_string());
        match key {
            "goods/compare" => "All visible goods".to_string(),
            "goods/totals" => "Market totals (AMV)".to_string(),
            "goods/coin" => "Coin held".to_string(),
            "goods/detail" => format!("{good} — detail"),
            "goods/actors" => format!("Producers and buyers — {good}"),
            "goods/table" => "Goods table".to_string(),
            "auction/owners" => "Auction goods — who owns what".to_string(),
            "actors/detail" => match self.selected_actor {
                Some((id, true)) => format!("Firm {id} detail"),
                Some((id, false)) => format!("Pop {id} detail"),
                None => "Actor detail".to_string(),
            },
            "actors/pop-charts" => "Pop charts".to_string(),
            "actors/firm-charts" => "Firm charts".to_string(),
            "actors/pop-table" => "Pops".to_string(),
            "actors/firm-table" => "Firms".to_string(),
            "actors/life" => "Foundings and deaths".to_string(),
            "institutions/list" => "Institutions".to_string(),
            "institutions/detail" => match self.selected_institution {
                Some(id) => format!("{} — detail", institution_name(&self.state, id)),
                None => "Institution detail".to_string(),
            },
            "government/overview" => "Government".to_string(),
            other => other.to_string(),
        }
    }

    /// # Chart Controls
    ///
    /// Buttons that collapse or expand every chart under `scope`.
    ///
    /// Collapse reaches the charts drawn so far. Expand also opens sections.
    pub(super) fn chart_controls(&mut self, ui: &mut egui::Ui, scope: &str) {
        if ui.button("Collapse charts").on_hover_text("Collapse every chart in this window.").clicked() {
            self.charts.collapse_scope(scope);
        }
        if ui.button("Expand charts").on_hover_text("Expand every chart and section in this window.").clicked() {
            self.charts.expand_scope(scope);
        }
    }

    /// # Chart
    ///
    /// Draws one chart with its collapse header. Reports a click on a line.
    pub(super) fn chart(&mut self, ui: &mut egui::Ui, spec: ChartSpec) -> Option<ChartAction> {
        charts::show(ui, &mut self.charts, spec)
    }

    /// # Show Floated
    ///
    /// Opens every popped section in its own native window.
    ///
    /// Each section is drawn by [`Self::render_section`], the same function
    /// its docked form calls, inside the shared window frame of
    /// [`Self::show_native`]. Closing the window or pressing Dock back docks
    /// the section again.
    pub(super) fn show_floated(&mut self, ctx: &egui::Context) {
        let mut keys: Vec<String> = self.floated.iter().cloned().collect();
        keys.sort();
        for key in keys {
            let title = self.section_title(&key);
            let scale = self.chart_scale;
            let size = match key.as_str() {
                "goods/totals" => [1020.0 * scale, 600.0 * scale],
                "goods/coin" => [1560.0 * scale.max(1.0), 560.0 * scale],
                "goods/detail" => [720.0 * scale, 520.0 * scale],
                "goods/actors" => [520.0, 480.0],
                "goods/table" => [720.0, 560.0],
                "actors/detail" => [980.0, 640.0],
                "actors/pop-charts" | "actors/firm-charts" => [980.0, 560.0],
                "actors/pop-table" | "actors/firm-table" => [1100.0, 500.0],
                "actors/life" => [520.0, 400.0],
                "institutions/list" => [620.0, 420.0],
                "institutions/detail" => [560.0 * scale, 540.0 * scale],
                "government/overview" => [780.0 * scale, 640.0 * scale],
                _ => [720.0 * scale, 520.0 * scale],
            };
            let scope = section_chart_scope(&key);
            let exit = self.show_native(ctx, &format!("section/{key}"), &title, size, |this, ui| {
                if let Some(scope) = scope {
                    ui.horizontal(|ui| this.chart_controls(ui, scope));
                    ui.separator();
                }
                egui::ScrollArea::both()
                    .id_salt(format!("float_{key}"))
                    .auto_shrink([false, false])
                    .show(ui, |ui| this.render_section(ui, &key));
            });
            if exit != NativeExit::Open {
                self.floated.remove(&key);
            }
        }
    }

    /// # Show Native
    ///
    /// Shows `body` in its own native window and reports how it ended.
    ///
    /// Every popped window goes through here, so they share one look. The
    /// shared style is applied to the window's context, the content sits on
    /// the same panel as the main window's, and the first row is a Dock back
    /// button. Closing the window reports [`NativeExit::Closed`] and the
    /// button [`NativeExit::Docked`].
    pub(super) fn show_native(
        &mut self,
        ctx: &egui::Context,
        id: &str,
        title: &str,
        size: [f32; 2],
        mut body: impl FnMut(&mut Self, &mut egui::Ui),
    ) -> NativeExit {
        let mut exit = NativeExit::Open;
        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of(id),
            egui::ViewportBuilder::default()
                .with_title(title)
                .with_inner_size(size)
                .with_min_inner_size([360.0, 240.0]),
            |ui, _class| {
                apply_style(ui.ctx());
                if ui.input(|i| i.viewport().close_requested()) {
                    exit = NativeExit::Closed;
                }
                egui::CentralPanel::default().show(ui, |ui| {
                    if ui.button("Dock back").on_hover_text("Close this window and put its contents back where they came from.").clicked() {
                        exit = NativeExit::Docked;
                    }
                    ui.separator();
                    body(self, ui);
                });
            },
        );
        exit
    }

    /// # Render Section
    ///
    /// Draws the body of the section `key`. The docked and the popped form
    /// both call this, so they cannot drift apart.
    pub(super) fn render_section(&mut self, ui: &mut egui::Ui, key: &str) {
        let size = egui::vec2(320.0 * self.chart_scale, 180.0 * self.chart_scale);
        match key {
            "goods/compare" => self.goods_compare_charts(ui, size),
            "goods/totals" => self.market_total_charts(ui, size),
            "goods/coin" => self.coin_section(ui, size),
            "goods/detail" => match self.selected_good {
                Some(id) => {
                    ui.horizontal(|ui| self.good_detail_charts(ui, id, size));
                }
                None => {
                    ui.label("Select a good in the goods window to see its detail.");
                }
            },
            "goods/actors" => match self.selected_good {
                Some(id) => self.good_actor_tables(ui, id, size),
                None => {
                    ui.label("Select a good in the goods window to see its producers and buyers.");
                }
            },
            "goods/table" => self.goods_table_section(ui),
            "auction/owners" => self.auction_owners_section(ui),
            "actors/detail" => self.actor_detail_section(ui),
            "actors/pop-charts" => self.pop_charts_section(ui),
            "actors/firm-charts" => self.firm_charts_section(ui),
            "actors/pop-table" => self.pop_table(ui),
            "actors/firm-table" => self.firm_table(ui),
            "actors/life" => self.life_table(ui),
            "institutions/list" => self.institutions_list_section(ui),
            "institutions/detail" => match self.selected_institution {
                Some(id) => self.institution_detail_body(ui, id),
                None => {
                    ui.label("Select an institution to see its detail.");
                }
            },
            "government/overview" => self.government_overview_section(ui),
            other => {
                ui.label(other);
            }
        }
    }
}
