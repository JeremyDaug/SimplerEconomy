//! Canvas landmarks, labels, and ownership/alliance/trade overlays.

use super::*;

impl Visualizer {
    /// Adds nations, institutions, and the foreign market to the canvas the
    /// first time they exist, placed around the firms.
    pub(super) fn sync_landmarks(&mut self) {
        let mut want: Vec<(ActorKey, egui::Pos2)> = Vec::new();
        let mut nations: Vec<usize> = self.state.actors.nations.keys().copied().collect();
        nations.sort_unstable();
        for (i, id) in nations.into_iter().enumerate() {
            want.push((ActorKey::Nation(id), egui::pos2(60.0, 80.0 + i as f32 * 110.0)));
        }
        let mut insts: Vec<usize> = self.state.actors.institutions.keys().copied().collect();
        insts.sort_unstable();
        for (i, id) in insts.into_iter().enumerate() {
            want.push((ActorKey::Institution(id), egui::pos2(60.0 + i as f32 * 90.0, -20.0)));
        }
        want.push((ActorKey::Foreign, egui::pos2(1080.0, 260.0)));
        for (key, pos) in want {
            self.entities.entry(key).or_insert(Entity {
                pos,
                angle: 0.0,
                radius: 0.0,
                vel: egui::Vec2::ZERO,
                force: egui::Vec2::ZERO,
                force_timer: 0.0,
                dragging: false,
                owns: None,
                dying: None,
                firm: true,
            });
        }
        // Border merchants drift gently toward the foreign market.
        let Some(fm) = self.entities.get(&ActorKey::Foreign).map(|e| e.pos) else { return };
        let border: Vec<usize> = self.state.actors.firms.iter().filter(|(_, f)| !f.dead && f.is_border_merchant()).map(|(id, _)| *id).collect();
        for id in border {
            if let Some(e) = self.entities.get_mut(&ActorKey::Firm(id)) {
                if e.dragging {
                    continue;
                }
                let to = fm - e.pos;
                let d = to.length();
                if d > 140.0 {
                    e.pos += to / d * ((d - 140.0) * 0.01).min(2.0);
                }
            }
        }
    }

    /// Canvas label under a shape.
    pub(super) fn canvas_label(&self, key: ActorKey) -> String {
        match key {
            ActorKey::Firm(id) => firm_label(&self.state, id),
            ActorKey::Pop(id) => pop_label(&self.state, id),
            ActorKey::Nation(id) => nation_name(&self.state, id),
            ActorKey::Institution(id) => institution_name(&self.state, id),
            ActorKey::Foreign => "Foreign Market".to_string(),
        }
    }

    /// Notes a trade between two canvas actors for the trade-pulse overlay.
    pub(super) fn note_trade_link(&mut self, a: ActorKey, b: ActorKey) {
        if let Some(link) = self.trade_links.iter_mut().find(|l| (l.0 == a && l.1 == b) || (l.0 == b && l.1 == a)) {
            link.2 = 0.0;
            return;
        }
        self.trade_links.push((a, b, 0.0));
        if self.trade_links.len() > 300 {
            self.trade_links.remove(0);
        }
    }

    /// Draws ownership, alliance, and trade-pulse overlays under the shapes.
    pub(super) fn draw_overlays(&mut self, painter: &egui::Painter, dt: f32) {
        let zoom = self.zoom;
        let camera = self.camera;
        let screen = |p: egui::Pos2| p * zoom + camera;
        if self.show_ownership_lines {
            let graph = common::ownership_graph(&self.state);
            for (&parent, children) in &graph.firm_children {
                let Some(pa) = self.entities.get(&ActorKey::Firm(parent)).map(|e| screen(e.pos)) else { continue };
                for (&child, &stake) in children {
                    let Some(pb) = self.entities.get(&ActorKey::Firm(child)).map(|e| screen(e.pos)) else { continue };
                    let controlling = graph.controlling_parent_of(child) == Some(parent);
                    let color = if controlling {
                        egui::Color32::from_rgba_unmultiplied(120, 170, 240, 150)
                    } else {
                        egui::Color32::from_rgba_unmultiplied(120, 170, 240, 70)
                    };
                    let width = (1.0 + 3.0 * stake as f32) * zoom.max(0.6);
                    painter.line_segment([pa, pb], egui::Stroke::new(width, color));
                    let d = pb - pa;
                    let len = d.length().max(1.0);
                    let dir = d / len;
                    let tip = pb - dir * 26.0 * zoom;
                    painter.arrow(tip - dir * 10.0, dir * 10.0, egui::Stroke::new(width, color));
                }
            }
        }
        if self.show_alliance_lines {
            let rel = &self.state.market.relations;
            let mut pairs: Vec<(usize, usize)> = self.state.market.active_partnerships.iter().copied().collect();
            for &(a, b) in rel.relations.keys() {
                let (Actor::Firm(x), Actor::Firm(y)) = (a, b) else { continue };
                if x == y {
                    continue;
                }
                let key = (x.min(y), x.max(y));
                if pairs.contains(&key) {
                    continue;
                }
                if rel.relation(Actor::Firm(x), Actor::Firm(y)) >= 0.25 && rel.relation(Actor::Firm(y), Actor::Firm(x)) >= 0.25 {
                    pairs.push(key);
                }
            }
            for g in graph_groups(&self.state) {
                for m in simpler_economy::game::mutual::group_member_firms(g, &self.state.factuals, &self.state.market, &self.state.actors.firms) {
                    let key = (g.min(m), g.max(m));
                    if !pairs.contains(&key) {
                        pairs.push(key);
                    }
                }
            }
            for (a, b) in pairs {
                let (Some(pa), Some(pb)) = (
                    self.entities.get(&ActorKey::Firm(a)).map(|e| screen(e.pos)),
                    self.entities.get(&ActorKey::Firm(b)).map(|e| screen(e.pos)),
                ) else { continue };
                dashed_line(painter, pa, pb, egui::Stroke::new(1.5 * zoom.max(0.6), egui::Color32::from_rgba_unmultiplied(110, 220, 140, 150)));
            }
        }
        for link in &mut self.trade_links {
            link.2 += dt;
        }
        self.trade_links.retain(|l| l.2 < 4.0);
        if self.show_trade_pulses {
            let t = painter.ctx().input(|i| i.time);
            for &(a, b, age) in &self.trade_links {
                let (Some(pa), Some(pb)) = (self.entities.get(&a).map(|e| screen(e.pos)), self.entities.get(&b).map(|e| screen(e.pos))) else { continue };
                let fade = (1.0 - age / 4.0).clamp(0.0, 1.0);
                let alpha = (90.0 * fade) as u8;
                painter.line_segment([pa, pb], egui::Stroke::new(1.0, egui::Color32::from_rgba_unmultiplied(240, 200, 90, alpha)));
                if self.playing {
                    let phase = ((t * 0.8 + (a.id() as f64) * 0.13) % 1.0) as f32;
                    let p = pa + (pb - pa) * phase;
                    painter.circle_filled(p, 3.5 * zoom.max(0.6), egui::Color32::from_rgba_unmultiplied(255, 220, 110, (230.0 * fade) as u8));
                }
            }
        }
    }
}

/// Live group firm ids (Association, Trust, Guild).
pub(super) fn graph_groups(state: &PlayState) -> Vec<usize> {
    let mut ids: Vec<usize> = state.actors.firms.iter().filter(|(_, f)| !f.dead && f.is_group_firm()).map(|(id, _)| *id).collect();
    ids.sort_unstable();
    ids
}

/// A regular n-gon shape with fill and outline.
pub(super) fn ngon(center: egui::Pos2, radius: f32, n: usize, start: f32, fill: egui::Color32, stroke: egui::Stroke) -> egui::Shape {
    let pts: Vec<egui::Pos2> = (0..n)
        .map(|i| {
            let a = start + i as f32 * std::f32::consts::TAU / n as f32;
            center + egui::vec2(a.cos(), a.sin()) * radius
        })
        .collect();
    egui::Shape::convex_polygon(pts, fill, stroke)
}

/// A dashed line between two points.
pub(super) fn dashed_line(painter: &egui::Painter, a: egui::Pos2, b: egui::Pos2, stroke: egui::Stroke) {
    let d = b - a;
    let len = d.length();
    if len < 1.0 {
        return;
    }
    let dir = d / len;
    let dash = 8.0;
    let gap = 6.0;
    let mut t = 0.0;
    while t < len {
        let e = (t + dash).min(len);
        painter.line_segment([a + dir * t, a + dir * e], stroke);
        t += dash + gap;
    }
}
