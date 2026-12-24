//! Scenario window: export the current world, or load a scenario folder.

use std::path::{Path, PathBuf};

use crate::export::{default_export_dir, export_scenario, EXPORTS_DIR};
use crate::load::EXPORT_MARKER;
use crate::Visualizer;

/// Scenario window state.
pub(crate) struct ScenarioUi {
    pub(crate) open: bool,
    pub(crate) export_dir: String,
    pub(crate) custom_path: String,
    pub(crate) message: Option<(bool, String)>,
    /// Folder the current world was loaded from.
    pub(crate) source: PathBuf,
    /// Config file the current world runs with.
    pub(crate) config: PathBuf,
    /// A scenario the user asked to load.
    pub(crate) pending_load: Option<PathBuf>,
}

impl ScenarioUi {
    pub(crate) fn new(source: PathBuf, config: PathBuf) -> Self {
        Self {
            open: false,
            export_dir: String::new(),
            custom_path: String::new(),
            message: None,
            source,
            config,
            pending_load: None,
        }
    }
}

fn data_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("data")
}

/// Scenario folders under `data/` and `exports/`.
pub(crate) fn detected_scenarios() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let roots = [data_root(), PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(EXPORTS_DIR)];
    for root in roots {
        let Ok(entries) = std::fs::read_dir(&root) else { continue };
        let mut dirs: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.is_dir()).collect();
        dirs.sort();
        for dir in dirs {
            if dir.join("pops.toml").exists() && dir.join("market.toml").exists() {
                out.push(dir);
            }
        }
    }
    out
}

/// Resolves a typed path: absolute, or relative to the crate root, or a
/// name under `data/`.
pub(crate) fn resolve_path(text: &str) -> PathBuf {
    let p = PathBuf::from(text.trim());
    if p.is_absolute() {
        return p;
    }
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    if root.join(&p).exists() {
        return root.join(p);
    }
    if data_root().join(&p).exists() {
        return data_root().join(p);
    }
    root.join(p)
}

fn label(path: &Path) -> String {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    path.strip_prefix(&root).unwrap_or(path).display().to_string()
}

impl Visualizer {
    /// # Scenario Window
    ///
    /// Export the current world, or pick a scenario to load.
    pub(crate) fn scenario_window(&mut self, ctx: &egui::Context) {
        if !self.scenario.open {
            return;
        }
        let mut open = self.scenario.open;
        egui::Window::new("Scenario (Load / Export)")
            .open(&mut open)
            .default_width(460.0)
            .show(ctx, |ui| {
                ui.label(format!("Current: {} (turn {})", label(&self.scenario.source), self.state.turn));
                ui.separator();
                ui.heading("Export current world");
                if self.scenario.export_dir.is_empty() {
                    self.scenario.export_dir = label(&default_export_dir(self.state.turn));
                }
                ui.horizontal(|ui| {
                    ui.label("Output folder:");
                    ui.text_edit_singleline(&mut self.scenario.export_dir);
                });
                if ui.button("Export").clicked() {
                    let out = resolve_path(&self.scenario.export_dir);
                    let world = data_root().join("world");
                    match export_scenario(&self.state, &self.scenario.source, &world, &self.scenario.config, &out) {
                        Ok(path) => self.scenario.message = Some((true, format!("Saved to {}", path.display()))),
                        Err(err) => self.scenario.message = Some((false, format!("Export failed: {err}"))),
                    }
                }
                ui.separator();
                ui.heading("Load scenario");
                for dir in detected_scenarios() {
                    let tag = if dir.join(EXPORT_MARKER).exists() { " (export)" } else { "" };
                    ui.horizontal(|ui| {
                        ui.label(format!("{}{tag}", label(&dir)));
                        if ui.button("Load").clicked() {
                            self.scenario.pending_load = Some(dir.clone());
                        }
                    });
                }
                ui.horizontal(|ui| {
                    ui.label("Custom path:");
                    ui.text_edit_singleline(&mut self.scenario.custom_path);
                    if ui.button("Load path").clicked() && !self.scenario.custom_path.trim().is_empty() {
                        self.scenario.pending_load = Some(resolve_path(&self.scenario.custom_path));
                    }
                });
                if let Some((ok, text)) = &self.scenario.message {
                    let color = if *ok { egui::Color32::from_rgb(120, 200, 120) } else { egui::Color32::from_rgb(230, 110, 100) };
                    ui.colored_label(color, text);
                }
            });
        self.scenario.open = open;
        if let Some(dir) = self.scenario.pending_load.take() {
            self.load_scenario_dir(&dir);
        }
    }

    /// # Load Scenario Dir
    ///
    /// Replaces the world with the scenario in `dir`, paused, with canvas
    /// entities, history and popups started over. Window layout stays.
    pub(crate) fn load_scenario_dir(&mut self, dir: &Path) {
        match crate::stand_up_dir(dir, &self.scenario.config, self.explicit_config) {
            Ok(state) => {
                let turn = state.turn;
                self.swap_state(state);
                self.scenario.source = dir.to_path_buf();
                self.scenario.export_dir.clear();
                self.scenario.message = Some((true, format!("Loaded {} at turn {turn}", dir.display())));
            }
            Err(err) => {
                self.scenario.message = Some((false, format!("Load failed: {err}")));
            }
        }
    }
}
