//! Action Book window: the action-step event log.

use super::*;

impl Visualizer {
    pub(super) fn show_action_book(&mut self, ctx: &egui::Context) {
        let follow = self.playing;
        let current_turn = self.state.turn;
        let pending = self.action_queue.len();
        egui::Window::new("Action Book")
            .default_width(420.0)
            .default_height(520.0)
            .show(ctx, |ui| {
                ui.label(format!("Turn {}   {} done   {} queued", current_turn, self.action_done.len(), pending));
                ui.separator();
                egui::ScrollArea::vertical().id_salt("action_book").show(ui, |ui| {
                    let mut last_day = None;
                    for (day, ev) in &self.action_done {
                        if last_day != Some(*day) {
                            ui.strong(format!("Day {}", day));
                            last_day = Some(*day);
                        }
                        ui.label(event_label(&self.state, ev));
                    }
                    if !self.action_queue.is_empty() {
                        ui.separator();
                        ui.strong("Up next");
                        let mut shown_day = None;
                        for (i, (day, ev)) in self.action_queue.iter().enumerate() {
                            if shown_day != Some(*day) {
                                ui.label(format!("Day {}", day));
                                shown_day = Some(*day);
                            }
                            let active = i == 0;
                            let mark = if active { "> " } else { "  " };
                            let label = ui.label(format!("{}{}", mark, event_label(&self.state, ev)));
                            if active && follow {
                                label.scroll_to_me(Some(egui::Align::Center));
                            }
                        }
                    }
                });
            });
    }
}
