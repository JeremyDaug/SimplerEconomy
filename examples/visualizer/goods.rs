//! Goods window: market charts, good tables, and the window itself.

use super::*;

impl Visualizer {
    /// # Good Series
    ///
    /// One line per visible good, by `value`. Hidden goods and hidden tags are
    /// left out. The subsistence wage is a series like any other.
    pub(super) fn good_series(&self, value: impl Fn(&GoodDay) -> f64) -> Vec<Series> {
        let mut ids: Vec<usize> = self.history.keys().copied()
            .filter(|id| !self.hidden_goods.contains(id) && !self.tag_hidden(*id) && *id != simpler_economy::game::good::SHARE_BASE && !self.state.factuals.get_good(*id).is_some_and(|g| g.is_auctioned() || g.is_share()) && !self.state.market.is_currency(&self.state.factuals, *id))
            .collect();
        ids.sort_unstable();
        ids.into_iter().filter_map(|id| {
            let hist = self.history.get(&id)?;
            if hist.is_empty() {
                return None;
            }
            Some(Series::new(id, good_name(&self.state, id), hist.iter().map(|d| (d.day, value(d))).collect()))
        }).collect()
    }

    /// # Pop Series
    ///
    /// One line per shown pop, by `value`. Hidden pops, and dead pops when
    /// hide dead is on, are left out.
    pub(super) fn pop_series(&self, value: impl Fn(&PopDay) -> f64) -> Vec<Series> {
        let window = self.state.turn.saturating_sub(HISTORY_DAYS as u64);
        let mut ids: Vec<usize> = self.pop_history.keys().copied()
            .filter(|id| !self.hidden_pops.contains(id))
            .filter(|id| !(self.hide_dead && !self.state.actors.pops.contains_key(id)))
            .collect();
        ids.sort_unstable();
        ids.into_iter().filter_map(|id| {
            let hist = self.pop_history.get(&id)?;
            if hist.is_empty() {
                return None;
            }
            Some(Series::new(id, format!("Pop {id}"), hist.iter().filter(|d| d.day >= window).map(|d| (d.day, value(d))).collect()))
        }).collect()
    }

    /// # Firm Series
    ///
    /// One line per shown firm, by `value`, with the same hiding as
    /// [`Self::pop_series`].
    pub(super) fn firm_series(&self, value: impl Fn(&FirmDay) -> f64) -> Vec<Series> {
        let window = self.state.turn.saturating_sub(HISTORY_DAYS as u64);
        let mut ids: Vec<usize> = self.firm_history.keys().copied()
            .filter(|id| !self.hidden_firms.contains(id))
            .filter(|id| !(self.hide_dead && self.state.actors.firms.get(id).is_some_and(|f| f.dead)))
            .collect();
        ids.sort_unstable();
        ids.into_iter().filter_map(|id| {
            let hist = self.firm_history.get(&id)?;
            if hist.is_empty() {
                return None;
            }
            Some(Series::new(id, format!("Firm {id}"), hist.iter().filter(|d| d.day >= window).map(|d| (d.day, value(d))).collect()))
        }).collect()
    }

    /// # Compare Chart
    ///
    /// One chart of every visible good by `value`. Left-click selects a good
    /// and right-click hides it.
    pub(super) fn compare_chart(&mut self, ui: &mut egui::Ui, name: &str, title: &str, size: egui::Vec2, value: impl Fn(&GoodDay) -> f64) {
        let spec = ChartSpec::lines(format!("goods/compare/{name}"), title, self.good_series(value))
            .size(size)
            .clickable();
        let action = self.chart(ui, spec);
        self.handle_chart(action);
    }

    /// # Goods Compare Charts
    ///
    /// Price, supply, demand and exchange of every visible good, two to a row.
    pub(super) fn goods_compare_charts(&mut self, ui: &mut egui::Ui, size: egui::Vec2) {
        ui.horizontal(|ui| {
            self.compare_chart(ui, "price", "Compare Price", size, |d| d.price);
            self.compare_chart(ui, "supply", "Compare Supply", size, |d| d.supply);
        });
        ui.horizontal(|ui| {
            self.compare_chart(ui, "demand", "Compare Demand", size, |d| d.demand);
            self.compare_chart(ui, "exchange", "Compare Exchange", size, |d| d.trade);
        });
    }

    /// # Market Total Charts
    ///
    /// Market-wide offers, demand, buys, sells, and produced against
    /// consumed, valued at each good's AMV, split by pops and firms.
    pub(super) fn market_total_charts(&mut self, ui: &mut egui::Ui, size: egui::Vec2) {
        let days: Vec<u64> = self.agg_history.iter().map(|d| d.day).collect();
        let pair = |agg: &VecDeque<AggDay>, pop: fn(&AggDay) -> f64, firm: fn(&AggDay) -> f64| {
            vec![
                Layer::new("pop", charts::POP, Side::Up, agg.iter().map(pop)),
                Layer::new("firm", charts::FIRM, Side::Up, agg.iter().map(firm)),
            ]
        };
        let agg = &self.agg_history;
        let mut specs = vec![
            ChartSpec::stack("goods/totals/offers", "Offers", days.clone(), pair(agg, |d| d.pop_offers, |d| d.firm_offers)),
            ChartSpec::stack("goods/totals/demand", "Demand", days.clone(), pair(agg, |d| d.pop_demand, |d| d.firm_demand)),
            ChartSpec::stack("goods/totals/buys", "Buys", days.clone(), pair(agg, |d| d.pop_buys, |d| d.firm_buys)),
            ChartSpec::stack("goods/totals/sells", "Sells", days.clone(), pair(agg, |d| d.pop_sells, |d| d.firm_sells)),
        ];
        let mut layers = pair(agg, |d| d.pop_produced, |d| d.firm_produced);
        layers.push(Layer::new("used pop", charts::POP_USED, Side::Down, agg.iter().map(|d| d.pop_consumed)));
        layers.push(Layer::new("used firm", charts::FIRM_USED, Side::Down, agg.iter().map(|d| d.firm_consumed)));
        specs.push(ChartSpec::stack("goods/totals/produced", "Produced / Consumed", days, layers));
        let mut specs = specs.into_iter().map(|s| s.size(size));
        for _ in 0..2 {
            ui.horizontal(|ui| {
                for spec in specs.by_ref().take(3) {
                    self.chart(ui, spec);
                }
            });
        }
    }

    /// # Good Detail Charts
    ///
    /// Price, supply by actor, exchange and demand by actor for good `id`, in
    /// two columns.
    pub(super) fn good_detail_charts(&mut self, ui: &mut egui::Ui, id: usize, size: egui::Vec2) {
        let Some(hist) = self.history.get(&id) else { return };
        let days: Vec<u64> = hist.iter().map(|d| d.day).collect();
        let by_actor = |key: &str, title: &str, pop: fn(&GoodDay) -> f64, firm: fn(&GoodDay) -> f64| {
            ChartSpec::stack(key, title, days.clone(), vec![
                Layer::new("pop", charts::POP, Side::Up, hist.iter().map(pop)),
                Layer::new("firm", charts::FIRM, Side::Up, hist.iter().map(firm)),
            ]).size(size)
        };
        let price = ChartSpec::lines("goods/detail/price", "Price", vec![
            Series::new(id, "Price", hist.iter().map(|d| (d.day, d.price)).collect()).colored(charts::LINE),
        ]).size(size);
        let supply = by_actor("goods/detail/supply", "Supply by actor", |d| d.pop_supply, |d| d.firm_supply);
        let demand = by_actor("goods/detail/demand", "Demand by actor", |d| d.pop_demand, |d| d.firm_demand);
        // Double-sided: unmet demand below the axis, traded then unused supply above.
        let exchange = ChartSpec::stack("goods/detail/exchange", "Market exchange", days.clone(), vec![
            Layer::new("traded", charts::FIRM, Side::Up, hist.iter().map(|d| d.trade)),
            Layer::new("unused", charts::LINE, Side::Up, hist.iter().map(|d| (d.supply - d.trade).max(0.0))),
            Layer::new("unmet", charts::EXPENSES, Side::Down, hist.iter().map(|d| (d.demand - d.trade).max(0.0))),
        ]).size(size).symmetric();
        ui.vertical(|ui| {
            self.chart(ui, price);
            self.chart(ui, supply);
        });
        ui.vertical(|ui| {
            self.chart(ui, exchange);
            self.chart(ui, demand);
        });
    }

    /// # Good Actor Tables
    ///
    /// The producers and the buyers of good `id`, each a table of actors that
    /// opens the actor's records on a click.
    pub(super) fn good_actor_tables(&mut self, ui: &mut egui::Ui, id: usize, size: egui::Vec2) {
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.label("Producers");
                egui::ScrollArea::vertical().id_salt("producers").max_height(size.y).show(ui, |ui| {
                    let producers = producers_of(&self.state, id);
                    egui::Grid::new("producer_grid").striped(true).min_col_width(52.0).show(ui, |ui| {
                        ui.label("actor");
                        ui.label("offered");
                        ui.label("produced");
                        ui.label("sold");
                        ui.end_row();
                        if producers.is_empty() {
                            ui.label("none");
                            ui.end_row();
                        }
                        for (pid, is_firm, offered, produced, sold) in producers {
                            let name = if is_firm { format!("firm {}", pid) } else { format!("pop {}", pid) };
                            if ui.small_button(name).clicked() {
                                if !self.popups.iter().any(|p| matches!(p, Popup::Actor(a, f) if *a == pid && *f == is_firm)) {
                                    self.popups.push(Popup::Actor(pid, is_firm));
                                }
                                self.selected_actor = Some((pid, is_firm));
                            }
                            ui.label(format!("{:.0}", offered));
                            ui.label(format!("{:.0}", produced));
                            ui.label(format!("{:.0}", sold));
                            ui.end_row();
                        }
                    });
                });
            });
            ui.vertical(|ui| {
                ui.label("Buyers");
                egui::ScrollArea::vertical().id_salt("buyers").max_height(size.y).show(ui, |ui| {
                    let buyers = buyers_of(&self.state, id);
                    egui::Grid::new("buyer_grid").striped(true).min_col_width(52.0).show(ui, |ui| {
                        ui.label("actor");
                        ui.label("demanded");
                        ui.label("received");
                        ui.end_row();
                        if buyers.is_empty() {
                            ui.label("none");
                            ui.end_row();
                        }
                        for (pid, is_firm, demanded, received) in buyers {
                            let name = if is_firm { format!("firm {}", pid) } else { format!("pop {}", pid) };
                            if ui.small_button(name).clicked() {
                                if !self.popups.iter().any(|p| matches!(p, Popup::Actor(a, f) if *a == pid && *f == is_firm)) {
                                    self.popups.push(Popup::Actor(pid, is_firm));
                                }
                                self.selected_actor = Some((pid, is_firm));
                            }
                            ui.label(format!("{:.0}", demanded));
                            ui.label(format!("{:.0}", received));
                            ui.end_row();
                        }
                    });
                });
            });
        });
    }

    pub(super) fn goods_table_section(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Search");
            ui.add(egui::TextEdit::singleline(&mut self.goods_search).hint_text("part of a good's name"))
                .on_hover_text("Shows only goods whose name contains this text, ignoring case.");
            if ui.button("Show all").on_hover_text("Bring back every good hidden by a click on a chart line or a right-click in the table.").clicked() {
                self.hidden_goods.clear();
            }
            ui.label(format!("{} hidden", self.hidden_goods.len()));
        });
        let query = self.goods_search.to_lowercase();
        let mut rows: Vec<(usize, String, f64, f64, f64, f64)> = Vec::new();
        for id in self.history.keys().copied() {
            if self.hidden_goods.contains(&id) || self.tag_hidden(id) || id == simpler_economy::game::good::SHARE_BASE || self.state.factuals.get_good(id).is_some_and(|g| g.is_auctioned() || g.is_share()) || self.state.market.is_currency(&self.state.factuals, id) {
                continue;
            }
            let name = good_name(&self.state, id);
            if !query.is_empty() && !name.to_lowercase().contains(&query) {
                continue;
            }
            let latest = self.history.get(&id).and_then(|h| h.back());
            rows.push((
                id,
                name,
                latest.map(|d| d.price).unwrap_or(0.0),
                latest.map(|d| d.supply).unwrap_or(0.0),
                latest.map(|d| d.demand).unwrap_or(0.0),
                latest.map(|d| d.trade).unwrap_or(0.0),
            ));
        }
        let asc = self.sort_asc;
        rows.sort_by(|a, b| {
            let ord = match self.sort_col {
                SortCol::Name => a.1.to_lowercase().cmp(&b.1.to_lowercase()),
                SortCol::Price => a.2.partial_cmp(&b.2).unwrap_or(std::cmp::Ordering::Equal),
                SortCol::Supply => a.3.partial_cmp(&b.3).unwrap_or(std::cmp::Ordering::Equal),
                SortCol::Demand => a.4.partial_cmp(&b.4).unwrap_or(std::cmp::Ordering::Equal),
                SortCol::Trade => a.5.partial_cmp(&b.5).unwrap_or(std::cmp::Ordering::Equal),
            };
            if asc { ord } else { ord.reverse() }
        });
        let mut to_hide = None;
        let mut to_select = None;
        let mut sort_click = None;
        // The header sits outside the scroll area so it stays in view.
        // Both grids use one fixed column width so the columns line up.
        const GOODS_COL: f32 = 110.0;
        egui::Grid::new("goods_grid_head")
            .min_col_width(GOODS_COL)
            .max_col_width(GOODS_COL)
            .show(ui, |ui| {
                let mut header = |ui: &mut egui::Ui, label: &str, col: SortCol, tip: &str| {
                    let arrow = if self.sort_col == col { if self.sort_asc { " ↑" } else { " ↓" } } else { "" };
                    if ui.button(format!("{}{}", label, arrow)).on_hover_text(tip).clicked() {
                        sort_click = Some(col);
                    }
                };
                header(ui, "Good", SortCol::Name, "Sort by good name.");
                header(ui, "Price", SortCol::Price, "Latest market price. Sort by it.");
                header(ui, "Supply", SortCol::Supply, "Units offered for sale today. Sort by it.");
                header(ui, "Demand", SortCol::Demand, "Units sought today. Sort by it.");
                header(ui, "Trade", SortCol::Trade, "Units traded today. Sort by it.");
                ui.end_row();
            });
        egui::ScrollArea::vertical()
            .id_salt("goods_table")
            .auto_shrink([false, false])
            .max_height(ui.available_height().max(80.0))
            .show(ui, |ui| {
                if rows.is_empty() {
                    ui.label("No goods match.");
                }
                egui::Grid::new("goods_grid")
                    .striped(true)
                    .min_col_width(GOODS_COL)
                    .max_col_width(GOODS_COL)
                    .show(ui, |ui| {
                        for (id, name, price, supply, demand, trade) in rows {
                            let selected = self.selected_good == Some(id);
                            let label = if selected {
                                egui::RichText::new(&name).strong()
                            } else {
                                egui::RichText::new(&name)
                            };
                            let resp = ui.add(egui::Label::new(label).truncate().sense(egui::Sense::click()));
                            if resp.secondary_clicked() {
                                to_hide = Some(id);
                            }
                            if resp.clicked() {
                                to_select = Some(id);
                            }
                            ui.label(format!("{:.4}", price));
                            ui.label(format!("{:.1}", supply));
                            ui.label(format!("{:.1}", demand));
                            ui.label(format!("{:.1}", trade));
                            ui.end_row();
                        }
                    });
            });
        if let Some(col) = sort_click {
            if self.sort_col == col {
                self.sort_asc = !self.sort_asc;
            } else {
                self.sort_col = col;
                self.sort_asc = true;
            }
        }
        if let Some(id) = to_hide {
            self.hidden_goods.insert(id);
            if self.selected_good == Some(id) {
                self.selected_good = None;
            }
        }
        if let Some(id) = to_select {
            self.selected_good = Some(id);
        }
        ui.label("Left-click a name to select it. Right-click to hide it. Show all brings them back. Clicking a line on a comparison chart works the same way: left-click selects, right-click hides.");
    }

    pub(super) fn show_goods_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_goods;
        egui::Window::new("Goods History")
            .open(&mut open)
            .default_width(1160.0)
            .default_height(800.0)
            .show(ctx, |ui| {
                self.goods_body(ui, true);
            });
        self.show_goods = open;
    }

    pub(super) fn goods_body(&mut self, ui: &mut egui::Ui, allow_popout: bool) {
        egui::ScrollArea::vertical().id_salt("goods_body").auto_shrink([false, false]).show(ui, |ui| {
                ui.horizontal(|ui| {
                    if ui.selectable_label(self.goods_tab == 0, "Market").clicked() {
                        self.goods_tab = 0;
                    }
                    if ui.selectable_label(self.goods_tab == 1, "Auction").clicked() {
                        self.goods_tab = 1;
                    }
                    if ui.selectable_label(self.goods_tab == 2, "Currency").clicked() {
                        self.goods_tab = 2;
                    }
                    if allow_popout && ui.button("Pop out").clicked() {
                        self.goods_detached = true;
                    }
                });
                ui.separator();
                if self.goods_tab == 1 {
                    self.auction_tab(ui);
                    return;
                }
                if self.goods_tab == 2 {
                    self.currency_tab(ui);
                    return;
                }

                ui.horizontal(|ui| {
                    ui.label("Search");
                    ui.add(egui::TextEdit::singleline(&mut self.goods_search).hint_text("part of a good's name"))
                        .on_hover_text("Shows only goods whose name contains this text, ignoring case.");
                    if ui.button("Show all").on_hover_text("Bring back every good hidden by a click on a chart line or a right-click in the table.").clicked() {
                        self.hidden_goods.clear();
                    }
                    ui.label(format!("{} hidden", self.hidden_goods.len()));
                    self.chart_controls(ui, "goods");
                    if allow_popout && ui.button("Pop out").on_hover_text("Move this window into its own OS window.").clicked() {
                        self.goods_detached = true;
                    }
                    if let Some(id) = self.selected_good {
                        if ui.button("Clear selection").on_hover_text("Close the detail charts for the selected good.").clicked() {
                            self.selected_good = None;
                        }
                        let name = good_name(&self.state, id);
                        ui.label(format!("Selected: {}", name));
                    }
                });
                ui.separator();

                // Tag filters
                ui.horizontal_wrapped(|ui| {
                    ui.label("Hide tags:");
                    let mut tags: Vec<String> = Vec::new();
                    for good in self.state.factuals.goods.values() {
                        for tag in &good.tags {
                            let name = tag_name(tag);
                            if !tags.contains(&name) {
                                tags.push(name);
                            }
                        }
                    }
                    tags.sort();
                    for tag in tags {
                        let hidden = self.tag_hide.contains(&tag);
                        if ui.selectable_label(hidden, &tag).on_hover_text("Click to hide every good with this tag from the charts and table.").clicked() {
                            if hidden {
                                self.tag_hide.remove(&tag);
                            } else {
                                self.tag_hide.insert(tag);
                            }
                        }
                    }
                });
                ui.separator();

                // Comparative graphs for non-hidden goods
                ui.horizontal(|ui| {
                    ui.label("Chart size");
                    if ui.button("−").clicked() {
                        self.chart_scale = (self.chart_scale - 0.1).max(0.6);
                    }
                    if ui.button("+").clicked() {
                        self.chart_scale = (self.chart_scale + 0.1).min(2.5);
                    }
                });
                self.show_section(ui, "goods/compare", "All visible goods");
                self.show_section(ui, "goods/totals", "Market totals (AMV)");

                // Individual graphs and actor tables for the selected good
                if let Some(id) = self.selected_good {
                    if self.history.contains_key(&id) {
                        let title = self.section_title("goods/detail");
                        self.show_section(ui, "goods/detail", &title);
                        let title = self.section_title("goods/actors");
                        self.show_section(ui, "goods/actors", &title);
                    }
                }

                self.show_section(ui, "goods/table", "Goods table");
                self.show_section(ui, "auction/owners", "Auction goods — who owns what");
        });
    }
}
