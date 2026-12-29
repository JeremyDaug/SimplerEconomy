use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use simpler_economy::game::factuals::Factuals;

/// Old firm-tester tech ids that the comprehensive tree on main replaced,
/// mapped to the tech with the same role now. 2 steelmaking -> 32
/// steelmaking, 3 steel toolmaking -> 66 tool steel, 4 fine steelwork ->
/// 32 steelmaking, 5 machining -> 17 machine tools.
const OLD_TECH_IDS: [(i64, i64); 4] = [(2, 32), (3, 66), (4, 32), (5, 17)];

/// Suffix added to a scenario good whose name the world already uses.
const RENAME_SUFFIX: &str = " (firm tester)";

static ADAPT_COUNTER: AtomicUsize = AtomicUsize::new(0);

/// # Read Toml
///
/// `path` is a TOML file.
///
/// Parses it into a table. Returns the table, or the read or parse error
/// with the path.
fn read_toml(path: &Path) -> Result<toml::Table, String> {
    let text = std::fs::read_to_string(path).map_err(|err| format!("read {}: {err}", path.display()))?;
    text.parse::<toml::Table>().map_err(|err| format!("parse {}: {err}", path.display()))
}

/// # Table Rows
///
/// `table` is a parsed TOML document and `key` an array-of-tables key.
///
/// Returns the tables under `key`, or an empty list when it is missing.
fn table_rows<'a>(table: &'a toml::Table, key: &str) -> Vec<&'a toml::Table> {
    table
        .get(key)
        .and_then(|v| v.as_array())
        .map(|rows| rows.iter().filter_map(|row| row.as_table()).collect())
        .unwrap_or_default()
}

/// # Next Free Id
///
/// `used` holds ids already taken and `next` is the first candidate.
///
/// Moves `next` up past every used id and returns it, leaving `next` one
/// past the id returned.
fn next_free_id(used: &BTreeSet<i64>, next: &mut i64) -> i64 {
    while used.contains(next) {
        *next += 1;
    }
    let id = *next;
    *next += 1;
    id
}

/// # Remap Good Refs
///
/// `value` is part of a process row and `good_map` maps scenario good ids
/// to the ids they load under.
///
/// Rewrites every `good` id and every id in a `bucket` list through
/// `good_map`, recursing into arrays and tables. Other numbers stay.
fn remap_good_refs(value: &mut toml::Value, good_map: &BTreeMap<i64, i64>) {
    match value {
        toml::Value::Array(items) => {
            for item in items {
                remap_good_refs(item, good_map);
            }
        }
        toml::Value::Table(table) => {
            for (key, item) in table.iter_mut() {
                if key == "good" {
                    if let Some(id) = item.as_integer() {
                        if let Some(new) = good_map.get(&id) {
                            *item = toml::Value::Integer(*new);
                        }
                    }
                } else if key == "bucket" {
                    if let Some(list) = item.as_array_mut() {
                        for entry in list {
                            if let Some(id) = entry.as_integer() {
                                if let Some(new) = good_map.get(&id) {
                                    *entry = toml::Value::Integer(*new);
                                }
                            }
                        }
                    }
                } else {
                    remap_good_refs(item, good_map);
                }
            }
        }
        _ => {}
    }
}

/// # Rename Goods In Text
///
/// `text` is a scenario file and `renames` maps old good names to new ones.
///
/// Replaces each quoted old name with its quoted new name, so name
/// references such as a desire's furniture entry follow the rename.
/// Returns the rewritten text.
fn rename_goods_in_text(text: &str, renames: &BTreeMap<String, String>) -> String {
    let mut out = text.to_string();
    for (old, new) in renames {
        out = out.replace(&format!("\"{old}\""), &format!("\"{new}\""));
    }
    out
}

/// # Adapt Scenario
///
/// `scenario` is a scenario folder laid over the loaded `factuals` world.
///
/// The firm tester's goods and processes were numbered before the world
/// grew into the same ids (goods 200-204, processes 330-333), and the
/// world now also names a good `furniture`. When nothing collides, returns
/// `scenario` unchanged. Otherwise copies the folder to a temp folder and
/// rewrites the copies: a colliding good or process id moves to a free id
/// and the scenario processes' good references follow, a good whose name
/// the world uses gets the firm tester suffix, and a `tech_source` naming
/// a tech the tree does not have moves to the tech with the same role in
/// the old tech id table. Returns the folder to load, or the error text.
pub fn adapt_scenario(scenario: &Path, factuals: &Factuals) -> Result<PathBuf, String> {
    let goods_path = scenario.join("goods.toml");
    let processes_path = scenario.join("processes.toml");
    let scenario_goods = if goods_path.exists() { read_toml(&goods_path)? } else { toml::Table::new() };
    let scenario_processes = if processes_path.exists() { read_toml(&processes_path)? } else { toml::Table::new() };

    let world_good_ids: BTreeSet<i64> = factuals.goods.keys().map(|id| *id as i64).collect();
    let world_good_names: BTreeSet<String> = factuals.goods.values().map(|good| good.name.clone()).collect();
    let world_process_ids: BTreeSet<i64> = factuals.processes.keys().map(|id| *id as i64).collect();
    let tech_ids: BTreeSet<i64> = factuals.tech_tree.techs.keys().map(|id| *id as i64).collect();

    // Plan the good id moves and name changes.
    let mut good_map = BTreeMap::new();
    let mut renames = BTreeMap::new();
    let mut used_goods = world_good_ids.clone();
    for good in table_rows(&scenario_goods, "goods") {
        if let Some(id) = good.get("id").and_then(|v| v.as_integer()) {
            used_goods.insert(id);
        }
    }
    // Start above the scenario's own ids but below the skill goods (10000+),
    // so moved goods stay clear of firm share goods (firm id + 10000).
    let mut next_good = table_rows(&scenario_goods, "goods")
        .iter()
        .filter_map(|good| good.get("id").and_then(|v| v.as_integer()))
        .max()
        .unwrap_or(0)
        + 1;
    for good in table_rows(&scenario_goods, "goods") {
        let Some(id) = good.get("id").and_then(|v| v.as_integer()) else { continue };
        if world_good_ids.contains(&id) {
            let new = next_free_id(&used_goods, &mut next_good);
            good_map.insert(id, new);
            used_goods.insert(new);
        }
        if let Some(name) = good.get("name").and_then(|v| v.as_str()) {
            if world_good_names.contains(name) {
                renames.insert(name.to_string(), format!("{name}{RENAME_SUFFIX}"));
            }
        }
    }

    // Plan the process id moves.
    let mut process_map = BTreeMap::new();
    let mut used_processes = world_process_ids.clone();
    for process in table_rows(&scenario_processes, "processes") {
        if let Some(id) = process.get("id").and_then(|v| v.as_integer()) {
            used_processes.insert(id);
        }
    }
    let mut next_process = used_processes.iter().next_back().copied().unwrap_or(0) + 1;
    for process in table_rows(&scenario_processes, "processes") {
        let Some(id) = process.get("id").and_then(|v| v.as_integer()) else { continue };
        if world_process_ids.contains(&id) {
            let new = next_free_id(&used_processes, &mut next_process);
            process_map.insert(id, new);
            used_processes.insert(new);
        }
    }
    let stale_tech = table_rows(&scenario_processes, "processes").iter().any(|process| {
        process
            .get("tech_source")
            .and_then(|v| v.as_integer())
            .is_some_and(|tech| tech != 0 && !tech_ids.contains(&tech))
    });

    if good_map.is_empty() && renames.is_empty() && process_map.is_empty() && !stale_tech {
        return Ok(scenario.to_path_buf());
    }

    // Copy the folder, then rewrite the copies.
    let count = ADAPT_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("bevy_client_scenario_{}_{count}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(|err| format!("create {}: {err}", dir.display()))?;
    let entries = std::fs::read_dir(scenario).map_err(|err| format!("read {}: {err}", scenario.display()))?;
    for entry in entries {
        let entry = entry.map_err(|err| format!("read {}: {err}", scenario.display()))?;
        if entry.path().is_file() {
            let target = dir.join(entry.file_name());
            std::fs::copy(entry.path(), &target).map_err(|err| format!("copy {}: {err}", entry.path().display()))?;
        }
    }

    if goods_path.exists() {
        let mut goods = scenario_goods.clone();
        if let Some(rows) = goods.get_mut("goods").and_then(|v| v.as_array_mut()) {
            for row in rows {
                let Some(row) = row.as_table_mut() else { continue };
                if let Some(id) = row.get("id").and_then(|v| v.as_integer()) {
                    if let Some(new) = good_map.get(&id) {
                        row.insert("id".to_string(), toml::Value::Integer(*new));
                    }
                }
                if let Some(name) = row.get("name").and_then(|v| v.as_str()) {
                    if let Some(new) = renames.get(name) {
                        row.insert("name".to_string(), toml::Value::String(new.clone()));
                    }
                }
            }
        }
        let text = toml::to_string(&goods).map_err(|err| format!("write adapted goods: {err}"))?;
        std::fs::write(dir.join("goods.toml"), text).map_err(|err| format!("write adapted goods: {err}"))?;
    }

    if processes_path.exists() {
        let mut processes = scenario_processes.clone();
        if let Some(rows) = processes.get_mut("processes").and_then(|v| v.as_array_mut()) {
            for row in rows {
                remap_good_refs(row, &good_map);
                let Some(row) = row.as_table_mut() else { continue };
                if let Some(id) = row.get("id").and_then(|v| v.as_integer()) {
                    if let Some(new) = process_map.get(&id) {
                        row.insert("id".to_string(), toml::Value::Integer(*new));
                    }
                }
                if let Some(tech) = row.get("tech_source").and_then(|v| v.as_integer()) {
                    if tech != 0 && !tech_ids.contains(&tech) {
                        if let Some((_, new)) = OLD_TECH_IDS.iter().find(|(old, _)| *old == tech) {
                            if tech_ids.contains(new) {
                                row.insert("tech_source".to_string(), toml::Value::Integer(*new));
                            }
                        }
                    }
                }
            }
        }
        let text = toml::to_string(&processes).map_err(|err| format!("write adapted processes: {err}"))?;
        std::fs::write(dir.join("processes.toml"), text).map_err(|err| format!("write adapted processes: {err}"))?;
    }

    // Name references in the other scenario files follow renamed goods.
    if !renames.is_empty() {
        let entries = std::fs::read_dir(&dir).map_err(|err| format!("read {}: {err}", dir.display()))?;
        for entry in entries {
            let entry = entry.map_err(|err| format!("read {}: {err}", dir.display()))?;
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if !path.is_file() || name == "goods.toml" || path.extension().is_none_or(|ext| ext != "toml") {
                continue;
            }
            let text = std::fs::read_to_string(&path).map_err(|err| format!("read {}: {err}", path.display()))?;
            let renamed = rename_goods_in_text(&text, &renames);
            if renamed != text {
                std::fs::write(&path, renamed).map_err(|err| format!("write {}: {err}", path.display()))?;
            }
        }
    }
    Ok(dir)
}

/// # Disambiguate Duplicate Names
///
/// `factuals` is the loaded world, before a scenario is laid over it.
///
/// The scenario loader indexes every good and process by name and rejects
/// a repeated name. The world on main names two goods `steel` and two
/// `machine_tools`, and repeats some process names. For each repeat after
/// the lowest id, appends ` #<id>` to the name so the index is unique.
/// Returns the goods and processes renamed, with their original names, so
/// [restore_names] can put them back.
pub fn disambiguate_duplicate_names(factuals: &mut Factuals) -> (Vec<(usize, String)>, Vec<(usize, String)>) {
    let mut goods_renamed = Vec::new();
    let mut seen = BTreeSet::new();
    let mut ids: Vec<usize> = factuals.goods.keys().copied().collect();
    ids.sort_unstable();
    for id in ids {
        let name = factuals.goods[&id].name.clone();
        if !seen.insert(name.clone()) {
            goods_renamed.push((id, name.clone()));
            factuals.goods.get_mut(&id).expect("good").name = format!("{name} #{id}");
        }
    }
    let mut processes_renamed = Vec::new();
    let mut seen = BTreeSet::new();
    let mut ids: Vec<usize> = factuals.processes.keys().copied().collect();
    ids.sort_unstable();
    for id in ids {
        let name = factuals.processes[&id].name.clone();
        if !seen.insert(name.clone()) {
            processes_renamed.push((id, name.clone()));
            factuals.processes.get_mut(&id).expect("process").name = format!("{name} #{id}");
        }
    }
    (goods_renamed, processes_renamed)
}

/// # Restore Names
///
/// `renamed` is what [disambiguate_duplicate_names] returned.
///
/// Puts each good and process name back to its original.
pub fn restore_names(factuals: &mut Factuals, renamed: (Vec<(usize, String)>, Vec<(usize, String)>)) {
    for (id, name) in renamed.0 {
        if let Some(good) = factuals.goods.get_mut(&id) {
            good.name = name;
        }
    }
    for (id, name) in renamed.1 {
        if let Some(process) = factuals.processes.get_mut(&id) {
            process.name = name;
        }
    }
}
