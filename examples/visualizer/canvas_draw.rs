//! Canvas drawing and pointer input.

use super::*;

impl Visualizer {
    /// Draws the interactive canvas: motion, links, shapes, and pointer input.
    pub(super) fn draw_canvas(&mut self, ui: &mut egui::Ui) {
        self.sync_landmarks();
        let (response, painter) = ui.allocate_painter(ui.available_size(), egui::Sense::click_and_drag());
        let rect = response.rect;

        // Camera pan with keys
        let pan_speed = 220.0 * ui.input(|i| i.stable_dt);
        if ui.input(|i| i.key_down(egui::Key::ArrowLeft) || i.key_down(egui::Key::A)) {
            self.camera.x += pan_speed;
        }
        if ui.input(|i| i.key_down(egui::Key::ArrowRight) || i.key_down(egui::Key::D)) {
            self.camera.x -= pan_speed;
        }
        if ui.input(|i| i.key_down(egui::Key::ArrowUp) || i.key_down(egui::Key::W)) {
            self.camera.y += pan_speed;
        }
        if ui.input(|i| i.key_down(egui::Key::ArrowDown) || i.key_down(egui::Key::S)) {
            self.camera.y -= pan_speed;
        }

        // Background drag pans the view
        if let Some(pointer) = response.interact_pointer_pos() {
            if response.drag_started() && hit_test(&self.entities, (pointer - self.camera) / self.zoom).is_none() {
                self.panning = true;
                self.pan_start = pointer;
                self.pan_camera_start = self.camera;
            }
        }
        if self.panning {
            if let Some(pointer) = response.interact_pointer_pos() {
                self.camera = self.pan_camera_start + (pointer - self.pan_start);
            }
            if response.drag_stopped() {
                self.panning = false;
            }
        }

        // Lively pop motion (firms stay put unless dragged)
        let dt = ui.input(|i| i.stable_dt).max(0.001);
        let firm_pos: HashMap<usize, egui::Pos2> = self.entities.iter()
            .filter_map(|(k, e)| match k {
                ActorKey::Firm(id) => Some((*id, e.pos)),
                _ => None,
            })
            .collect();
        let frozen: std::collections::HashSet<ActorKey> = self.entities.keys()
            .filter(|k| self.popup_open_for(**k))
            .copied()
            .collect();

        // Soft current that shifts every few seconds
        self.current_timer -= dt;
        if self.current_timer <= 0.0 {
            self.current_timer = 5.0;
            let phase = self.state.turn as f32 * 0.7 + self.current_timer;
            self.current = egui::vec2(phase.sin() * 10.0, phase.cos() * 7.0);
        }

        // How many shapes are currently in the view
        let view_min = (rect.min - self.camera) / self.zoom;
        let view_max = (rect.max - self.camera) / self.zoom;
        let on_screen = self.entities.values().filter(|e| {
            e.pos.x >= view_min.x && e.pos.x <= view_max.x
                && e.pos.y >= view_min.y && e.pos.y <= view_max.y
        }).count();
        let sparse = on_screen < 6;
        let view_center = egui::pos2(
            (view_min.x + view_max.x) * 0.5,
            (view_min.y + view_max.y) * 0.5,
        );
        self.view_center = view_center;

        for (key, ent) in self.entities.iter_mut() {
            if let Some(life) = ent.dying.as_mut() {
                *life -= dt;
                continue;
            }
            if !key.is_pop() || ent.dragging || frozen.contains(key) {
                continue;
            }
            ent.angle += dt as f64 * 0.6;
            // Per-pop force that changes periodically
            ent.force_timer -= dt;
            if ent.force_timer <= 0.0 {
                ent.force_timer = 2.5 + (ent.angle as f32 * 0.3).abs() % 2.0;
                let phase = ent.angle as f32 + ent.force_timer;
                ent.force = egui::vec2(phase.sin() * 16.0, phase.cos() * 16.0);
            }
            ent.vel += self.current * dt;
            ent.vel += ent.force * dt;
            // Gentle drift toward the view so pops don't wander off
            let to_center = view_center - ent.pos;
            let dist = to_center.length();
            if dist > 40.0 {
                ent.vel += to_center.normalized() * (dist * 0.04).min(30.0) * dt;
            }
            // Pull pulse draws scattered pops inward
            if let Some((origin, strength)) = self.pulse {
                let to = origin - ent.pos;
                if to.length() > 1.0 {
                    ent.vel += to.normalized() * (strength * 40.0) * dt;
                }
            }
            // Firm fields: outward push plus a stronger orbital slide
            for firm in firm_pos.values() {
                let delta = ent.pos - *firm;
                let dist = delta.length();
                if dist < 100.0 && dist > 1.0 {
                    let n = delta / dist;
                    let strength = (100.0 - dist) / 100.0;
                    // soft outward so they don't sit on the firm
                    ent.vel += n * strength * 28.0 * dt;
                    // stronger tangential so they keep moving even when boxed in
                    let tangent = egui::vec2(-n.y, n.x);
                    ent.vel += tangent * strength * 42.0 * dt;
                }
            }
            // Only pull off-screen pops toward the view when the screen is sparse
            if sparse {
                let on = ent.pos.x >= view_min.x && ent.pos.x <= view_max.x
                    && ent.pos.y >= view_min.y && ent.pos.y <= view_max.y;
                if !on {
                    let to_view = view_center - ent.pos;
                    ent.vel += to_view.normalized() * 20.0 * dt;
                }
            }
            let speed = ent.vel.length();
            // higher cap so a throw actually travels
            let max_speed = if ent.owns.is_some() { 160.0 } else { 200.0 };
            if speed > max_speed {
                ent.vel *= max_speed / speed;
            }
            // lighter damping so throws coast instead of dying immediately
            ent.vel *= 0.985;
            ent.pos += ent.vel * dt;
            if ent.firm {
                ent.vel *= 0.8;
            }
        }
        self.entities.retain(|_, e| e.dying.map(|l| l > 0.0).unwrap_or(true));
        // Firms only move on a pull; they still push apart if they overlap
        let firm_keys: Vec<ActorKey> = self.entities.keys().filter(|k| k.is_firm()).copied().collect();
        let firm_gap = 70.0;
        for i in 0..firm_keys.len() {
            for j in (i + 1)..firm_keys.len() {
                let (Some(ea), Some(eb)) = (self.entities.get(&firm_keys[i]), self.entities.get(&firm_keys[j])) else { continue; };
                let delta = eb.pos - ea.pos;
                let dist = delta.length();
                if dist < firm_gap && dist > 0.1 {
                    let push = (firm_gap - dist) * 0.5;
                    let n = delta / dist;
                    if let Some(ea) = self.entities.get_mut(&firm_keys[i]) { ea.pos -= n * push; }
                    if let Some(eb) = self.entities.get_mut(&firm_keys[j]) { eb.pos += n * push; }
                }
            }
        }
        for anim in &mut self.anims {
            anim.life -= dt;
        }
        self.anims.retain(|a| a.life > 0.0);
        // decay the pulse
        if let Some((_, strength)) = &mut self.pulse {
            *strength *= 0.9;
            if *strength < 0.4 {
                self.pulse = None;
            }
        }

        // Pop-pop and pop-firm collision so they don't stack
        let pop_keys: Vec<ActorKey> = self.entities.keys()
            .filter(|k| k.is_pop())
            .copied()
            .collect();
        let firm_keys: Vec<ActorKey> = self.entities.keys()
            .filter(|k| k.is_firm())
            .copied()
            .collect();
        let pop_min = 48.0;
        for i in 0..pop_keys.len() {
            for j in (i + 1)..pop_keys.len() {
                let a = pop_keys[i];
                let b = pop_keys[j];
                let (Some(ea), Some(eb)) = (self.entities.get(&a), self.entities.get(&b)) else { continue; };
                let delta = eb.pos - ea.pos;
                let dist = delta.length();
                if dist < pop_min && dist > 0.1 {
                    let overlap = (pop_min - dist) * 0.55;
                    let n = delta / dist;
                    if let Some(ea) = self.entities.get_mut(&a) {
                        ea.pos -= n * overlap;
                        ea.vel -= n * 10.0;
                    }
                    if let Some(eb) = self.entities.get_mut(&b) {
                        eb.pos += n * overlap;
                        eb.vel += n * 10.0;
                    }
                }
            }
        }
        let firm_min = 52.0;
        for pop_key in &pop_keys {
            for firm_key in &firm_keys {
                let (Some(ep), Some(ef)) = (self.entities.get(pop_key), self.entities.get(firm_key)) else { continue; };
                let delta = ep.pos - ef.pos;
                let dist = delta.length();
                if dist < firm_min && dist > 0.1 {
                    let overlap = (firm_min - dist) * 0.6;
                    let n = delta / dist;
                    if let Some(ep) = self.entities.get_mut(pop_key) {
                        ep.pos += n * overlap;
                        ep.vel += n * 12.0;
                    }
                }
            }
        }

        // Scroll wheel zooms toward the pointer
        if let Some(pointer) = response.hover_pos() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll.abs() > 0.1 {
                let old_zoom = self.zoom;
                self.zoom = (self.zoom * (1.0 + scroll * 0.001)).clamp(0.3, 3.0);
                let world = (pointer - self.camera) / old_zoom;
                self.camera = pointer - world * self.zoom;
            }
        }

        // Overlays first (under everything)
        self.draw_overlays(&painter, dt);

        // Draw owner lines first (under the shapes)
        for anim in &self.anims {
            if let AnimKind::Tug { a, b, money } = anim.kind {
                let (Some(ea), Some(eb)) = (self.entities.get(&a), self.entities.get(&b)) else { continue; };
                let pa = ea.pos * self.zoom + self.camera;
                let pb = eb.pos * self.zoom + self.camera;
                let selected = self.selected_actor.map(|(id, firm)| if firm { ActorKey::Firm(id) } else { ActorKey::Pop(id) });
                let color = match selected {
                    Some(s) if s == b => egui::Color32::from_rgb(80, 200, 120),
                    Some(s) if s == a => egui::Color32::from_rgb(220, 80, 80),
                    _ => egui::Color32::from_gray(160),
                };
                painter.line_segment([pa, pb], egui::Stroke::new(1.0, color));
                let delta = pb - pa;
                let dist = delta.length().max(1.0);
                let dir = delta / dist;
                let spacing = 28.0;
                let mut t = spacing * 0.5;
                while t < dist - 8.0 {
                    let tip = pa + dir * t;
                    let tail = tip - dir * 10.0;
                    painter.arrow(tail, tip - tail, egui::Stroke::new(1.5, color));
                    t += spacing;
                }
                let _ = money;
            }
            if let AnimKind::Birth { parent, child } = anim.kind {
                if let Some(ent) = self.entities.get(&child) {
                    let p = ent.pos * self.zoom + self.camera;
                    painter.circle_stroke(p, 28.0 * self.zoom, egui::Stroke::new(2.0, egui::Color32::from_rgb(240, 220, 80)));
                }
                let _ = parent;
            }
        }
        // Share lines only for the selected actor.
        if let Some((sel, is_firm)) = self.selected_actor {
            let from = if is_firm { ActorKey::Firm(sel) } else { ActorKey::Pop(sel) };
            if let Some(ent) = self.entities.get(&from) {
                let a = ent.pos * self.zoom + self.camera;
                let holdings: Vec<(usize, f64)> = if is_firm {
                    self.state.actors.firms.get(&sel).map(|f| {
                        f.property.iter().filter(|(g, r)| r.quantity >= 1.0 && self.state.factuals.get_good(**g).is_some_and(|good| good.is_share()))
                            .map(|(g, r)| (*g, r.quantity)).collect()
                    }).unwrap_or_default()
                } else {
                    self.state.actors.pops.get(&sel).map(|p| {
                        p.property.iter().filter(|(g, r)| r.quantity >= 1.0 && self.state.factuals.get_good(**g).is_some_and(|good| good.is_share()))
                            .map(|(g, r)| (*g, r.quantity)).collect()
                    }).unwrap_or_default()
                };
                for (good, qty) in holdings {
                    let firm_id = good.saturating_sub(simpler_economy::game::good::SHARE_BASE);
                    if let Some(firm_ent) = self.entities.get(&ActorKey::Firm(firm_id)) {
                        let b = firm_ent.pos * self.zoom + self.camera;
                        let width = ((1.0 + qty.ln().max(0.0)).min(4.0)) as f32;
                        painter.line_segment([a, b], egui::Stroke::new(width, egui::Color32::from_gray(120)));
                    }
                }
            }
        }

        // Labels behind shapes by default
        for (key, ent) in &self.entities {
            if self.popup_open_for(*key) {
                continue;
            }
            let screen = ent.pos * self.zoom + self.camera;
            let label = self.canvas_label(*key);
            outlined_text(
                &painter,
                screen + egui::vec2(0.0, 22.0 * self.zoom),
                label,
                egui::FontId::proportional(10.0 * self.zoom.max(0.6)),
            );
        }

        // Draw actors
        let mut acting: std::collections::HashSet<ActorKey> = std::collections::HashSet::new();
        for anim in &self.anims {
            match anim.kind {
                AnimKind::Tug { a, b, .. } => { acting.insert(a); acting.insert(b); }
                AnimKind::Birth { parent, child } => { acting.insert(parent); acting.insert(child); }
            }
        }
        for (key, ent) in &self.entities {
            let screen = ent.pos * self.zoom + self.camera;
            let scale = self.zoom * ent.dying.map(|l| 1.0 + (1.2 - l).max(0.0) * 1.5).unwrap_or(1.0);
            let color = if ent.dying.is_some() {
                egui::Color32::from_rgb(220, 60, 60)
            } else {
                match key {
                    ActorKey::Firm(_) => egui::Color32::from_rgb(50, 110, 180),
                    ActorKey::Pop(_) => egui::Color32::from_rgb(50, 160, 80),
                    ActorKey::Nation(_) => egui::Color32::from_rgb(150, 80, 170),
                    ActorKey::Institution(_) => egui::Color32::from_rgb(200, 150, 50),
                    ActorKey::Foreign => egui::Color32::from_rgb(40, 140, 150),
                }
            };
            let frozen = !key.is_firm() && self.popup_open_for(*key);
            let stroke = if acting.contains(key) {
                egui::Stroke::new(3.0, egui::Color32::from_rgb(255, 220, 60))
            } else if frozen {
                egui::Stroke::new(2.5, egui::Color32::WHITE)
            } else {
                egui::Stroke::new(1.5, egui::Color32::from_gray(30))
            };

            match key {
                ActorKey::Firm(_) => {
                    let r = egui::Rect::from_center_size(screen, egui::vec2(44.0 * scale, 44.0 * scale));
                    painter.rect_filled(r, 3.0, color);
                    painter.rect_stroke(r, 3.0, stroke, egui::StrokeKind::Inside);
                }
                ActorKey::Pop(_) => {
                    painter.circle_filled(screen, 18.0 * scale, color);
                    painter.circle_stroke(screen, 18.0 * scale, stroke);
                }
                ActorKey::Nation(_) => {
                    painter.add(ngon(screen, 32.0 * scale, 6, 0.0, color, stroke));
                }
                ActorKey::Institution(_) => {
                    painter.add(ngon(screen, 25.0 * scale, 5, -std::f32::consts::FRAC_PI_2, color, stroke));
                }
                ActorKey::Foreign => {
                    painter.add(ngon(screen, 56.0 * scale, 3, -std::f32::consts::FRAC_PI_2, color, stroke));
                }
            }

            // Structure / role badge and reputation ring on firms.
            if let ActorKey::Firm(id) = key {
                if let Some(firm) = self.state.actors.firms.get(id) {
                    if let Some(badge) = common::firm_badge(firm) {
                        let at = screen + egui::vec2(22.0 * scale, -22.0 * scale);
                        painter.circle_filled(at, 9.0 * scale.max(0.6), egui::Color32::from_rgb(30, 30, 36));
                        painter.text(
                            at,
                            egui::Align2::CENTER_CENTER,
                            badge,
                            egui::FontId::proportional(7.5 * scale.max(0.7)),
                            egui::Color32::from_rgb(245, 225, 150),
                        );
                    }
                    let rep = self.state.market.relations.effective_local_reputation(Actor::Firm(*id));
                    if rep.abs() > 0.05 {
                        let ring = if rep > 0.0 {
                            egui::Color32::from_rgba_unmultiplied(90, 210, 120, 170)
                        } else {
                            egui::Color32::from_rgba_unmultiplied(225, 90, 80, 170)
                        };
                        let r = egui::Rect::from_center_size(screen, egui::vec2(52.0 * scale, 52.0 * scale));
                        painter.rect_stroke(r, 5.0, egui::Stroke::new((1.0 + 2.0 * rep.abs() as f32) * scale.max(0.6), ring), egui::StrokeKind::Outside);
                    }
                }
            }

            let text = match key {
                ActorKey::Foreign => "FM".to_string(),
                _ => format!("{}", key.id()),
            };
            painter.text(
                screen + if matches!(key, ActorKey::Foreign) { egui::vec2(0.0, 8.0 * scale) } else { egui::Vec2::ZERO },
                egui::Align2::CENTER_CENTER,
                text,
                egui::FontId::proportional(13.0 * scale.max(0.6)),
                egui::Color32::WHITE,
            );
        }

        // Selected labels on top
        for (key, ent) in &self.entities {
            if !self.popup_open_for(*key) {
                continue;
            }
            let screen = ent.pos * self.zoom + self.camera;
            let label = self.canvas_label(*key);
            outlined_text(
                &painter,
                screen + egui::vec2(0.0, 22.0 * self.zoom),
                label,
                egui::FontId::proportional(10.0 * self.zoom.max(0.6)),
            );
        }

        // Interaction: drag actors or open details
        // Left+right click pulls scattered pops toward the pointer
        if response.clicked() && ui.input(|i| i.pointer.secondary_down()) {
            if let Some(pointer) = response.interact_pointer_pos() {
                let world = (pointer - self.camera) / self.zoom;
                self.pulse = Some((world, 10.0));
            }
        }
        if let Some(pointer) = response.interact_pointer_pos() {
            let world = (pointer - self.camera) / self.zoom;
            if response.drag_started() && !self.panning {
                if let Some(key) = hit_test(&self.entities, world) {
                    self.drag_key = Some(key);
                    self.drag_prev = Some(world);
                    self.drag_vel = egui::Vec2::ZERO;
                    if let Some(ent) = self.entities.get_mut(&key) {
                        ent.dragging = true;
                        self.drag_offset = world - ent.pos;
                        ent.vel = egui::Vec2::ZERO;
                    }
                }
            }
            if response.dragged() && !self.panning {
                if let Some(key) = self.drag_key {
                    if let Some(ent) = self.entities.get_mut(&key) {
                        let prev = self.drag_prev.unwrap_or(ent.pos);
                        ent.pos = world - self.drag_offset;
                        if !key.is_firm() {
                            let dt = ui.input(|i| i.stable_dt).max(0.001);
                            let frame_vel = (ent.pos - prev) / dt;
                            // smooth so a release frame with zero delta doesn't kill the throw
                            self.drag_vel = self.drag_vel * 0.6 + frame_vel * 0.4;
                        }
                        self.drag_prev = Some(ent.pos);
                    }
                }
            }
            if response.drag_stopped() {
                if let Some(key) = self.drag_key.take() {
                    if let Some(ent) = self.entities.get_mut(&key) {
                        ent.dragging = false;
                        if !key.is_firm() {
                            let speed = self.drag_vel.length();
                            ent.vel = if speed > 20.0 {
                                self.drag_vel * (speed.min(220.0) / speed)
                            } else {
                                egui::Vec2::ZERO
                            };
                        }
                    }
                }
                self.drag_prev = None;
                self.drag_vel = egui::Vec2::ZERO;
            }
            if response.clicked() && self.drag_key.is_none() && !self.panning {
                if let Some(key) = hit_test(&self.entities, world) {
                    // don't open a second window for the same actor
                    if !self.popup_open_for(key) {
                        if key.is_landmark() {
                            self.popups.push(Popup::Landmark(key));
                            if let ActorKey::Institution(id) = key {
                                self.selected_institution = Some(id);
                            }
                        } else {
                            self.popups.push(Popup::Actor(key.id(), key.is_firm()));
                            self.selected_actor = Some((key.id(), key.is_firm()));
                        }
                    }
                }
            }
        }
    }
}
