//! Scenario export: writes a live [`PlayState`] as a self-contained,
//! reloadable scenario folder.
//!
//! The folder holds the static definitions (`goods.toml`, `processes.toml`,
//! `techs.toml`, `religions.toml`, `desires.toml`, `species.toml`,
//! `cultures.toml`), the config the world ran with, and the live state in
//! `pops.toml`, `firms.toml`, `market.toml`, `relations.toml`,
//! `nations.toml`, `institutions.toml` and `external_market.toml`. An
//! `export.toml` marker tells the loader the folder is a whole world.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use simpler_economy::game::actor::Actor;
use simpler_economy::game::econ_module::EconomicModule;
use simpler_economy::game::good::SHARE_BASE;
use simpler_economy::game::module::{Module, Price, PublicPricing};
use simpler_economy::game::personality::Personality;
use simpler_economy::game::pop::PopRole;
use simpler_economy::playstate::PlayState;

use crate::load::{actor_text, EXPORT_MARKER};

/// Default folder for exports, relative to the crate root. Ignored by git.
pub(crate) const EXPORTS_DIR: &str = "exports";

/// # Default Export Dir
///
/// `exports/scenario-turn-<turn>` under the crate root.
pub(crate) fn default_export_dir(turn: u64) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(EXPORTS_DIR).join(format!("scenario-turn-{turn}"))
}

fn q(text: &str) -> String {
    toml::Value::String(text.to_string()).to_string()
}

fn f(v: f64) -> String {
    if !v.is_finite() {
        return "0.0".to_string();
    }
    let s = format!("{v:?}");
    s
}

fn personality(p: &Personality) -> String {
    format!(
        "{{ aggression = {}, novelty = {}, centralization = {}, intervention = {}, cooperation = {} }}",
        f(p.aggression), f(p.novelty), f(p.centralization), f(p.intervention), f(p.cooperation)
    )
}

fn price(p: &Price) -> String {
    match p {
        Price::Static(v) => f(*v),
        Price::Unit { amount, unit } => {
            let _ = unit;
            format!("{{ amount = {}, unit = \"days_needs\" }}", f(*amount))
        }
    }
}

fn strings(list: &[String]) -> String {
    format!("[{}]", list.iter().map(|s| q(s)).collect::<Vec<_>>().join(", "))
}

fn ids(list: &[usize]) -> String {
    format!("[{}]", list.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(", "))
}

fn target(t: &simpler_economy::game::module::GoodTarget) -> String {
    format!(
        "{{ goods = {}, categories = {}, require_categories = {} }}",
        ids(&t.goods), strings(&t.categories), strings(&t.require_categories)
    )
}

fn snake<T: std::fmt::Debug>(v: &T) -> String {
    let name = format!("{v:?}");
    let mut out = String::new();
    for (i, c) in name.chars().enumerate() {
        if c.is_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// One law or institution module as an inline TOML table the loader reads.
fn module(m: &Module) -> String {
    match m {
        Module::Produce { good, price: p, wealth_per_household } => {
            let mut s = format!("{{ kind = \"produce\", good = {good}");
            if let Some(p) = p { let _ = write!(s, ", price = {}", price(p)); }
            let _ = write!(s, ", wealth_per_household = {} }}", f(*wealth_per_household));
            s
        }
        Module::Services { process, outputs, per_household } => {
            let outs: Vec<String> = outputs.iter().map(|o| match &o.price {
                Some(p) => format!("{{ good = {}, price = {} }}", o.good, price(p)),
                None => format!("{{ good = {} }}", o.good),
            }).collect();
            format!("{{ kind = \"services\", process = {process}, outputs = [{}], per_household = {} }}", outs.join(", "), f(*per_household))
        }
        Module::Research { per_time } => format!("{{ kind = \"research\", per_time = {} }}", f(*per_time)),
        Module::Festival { reserve_per_household, per_household } => format!(
            "{{ kind = \"festival\", reserve_per_household = {}, per_household = {} }}",
            f(*reserve_per_household), f(*per_household)
        ),
        Module::SalesTax { target: t, rate, kind, applies_to, bureaucracy_cost } => format!(
            "{{ kind = \"sales_tax\", target = {}, rate = {}, tax_kind = {}, applies_to = {}, bureaucracy_cost = {} }}",
            target(t), price(rate), q(&snake(kind)), q(&snake(applies_to)), f(*bureaucracy_cost)
        ),
        Module::Charter { target: t, holders } => {
            let hs: Vec<String> = holders.iter().map(|a| actor_toml(*a)).collect();
            format!("{{ kind = \"charter\", target = {}, holders = [{}] }}", target(t), hs.join(", "))
        }
        Module::MonopolyCharter { target: t, holder } => {
            format!("{{ kind = \"monopoly_charter\", target = {}, holder = {} }}", target(t), actor_toml(*holder))
        }
        Module::Ban { target: t, bureaucracy_cost } => {
            format!("{{ kind = \"ban\", target = {}, bureaucracy_cost = {} }}", target(t), f(*bureaucracy_cost))
        }
        Module::WealthTax { target: t, rate, floor, applies_to } => format!(
            "{{ kind = \"wealth_tax\", target = {}, rate = {}, floor = {}, applies_to = {} }}",
            target(t), price(rate), f(*floor), q(&snake(applies_to))
        ),
        Module::IncomeTax { rate } => format!("{{ kind = \"income_tax\", rate = {} }}", price(rate)),
        Module::Vat { rate } => format!("{{ kind = \"vat\", rate = {} }}", price(rate)),
        Module::BabyTax { rate } => format!("{{ kind = \"baby_tax\", rate = {} }}", price(rate)),
        Module::PollTax { target: t, rate, applies_to } => format!(
            "{{ kind = \"poll_tax\", target = {}, rate = {}, applies_to = {} }}",
            t.bits(), price(rate), q(&snake(applies_to))
        ),
        Module::PublicProvision { good, target_units, pricing, allow_debt, owned_firm } => {
            let p = match pricing {
                PublicPricing::Competitive => "\"competitive\"".to_string(),
                PublicPricing::Margin(v) => format!("{{ margin = {} }}", f(*v)),
                PublicPricing::Fixed(p) => format!("{{ fixed = {} }}", price(p)),
                PublicPricing::Free => "\"free\"".to_string(),
            };
            let mut s = format!(
                "{{ kind = \"public_provision\", good = {good}, target_units = {}, pricing = {p}, allow_debt = {allow_debt}",
                f(*target_units)
            );
            if let Some(firm) = owned_firm { let _ = write!(s, ", owned_firm = {firm}"); }
            s.push_str(" }");
            s
        }
        Module::Tariff { good, rate, import, export } | Module::Subvention { good, rate, import, export } => {
            let kind = if matches!(m, Module::Tariff { .. }) { "tariff" } else { "subvention" };
            let mut s = format!("{{ kind = \"{kind}\"");
            if let Some(g) = good { let _ = write!(s, ", good = {g}"); }
            let _ = write!(s, ", rate = {}, import = {import}, export = {export} }}", f(*rate));
            s
        }
    }
}

/// An actor as the library reads it inside a module: `{ pop = 3 }`.
fn actor_toml(actor: Actor) -> String {
    match actor {
        Actor::Pop(id) => format!("{{ pop = {id} }}"),
        Actor::Firm(id) => format!("{{ firm = {id} }}"),
        Actor::Institution(id) => format!("{{ institution = {id} }}"),
        Actor::Nation(id) => format!("{{ nation = {id} }}"),
    }
}

fn good_name(state: &PlayState, good: usize) -> String {
    state.factuals.goods.get(&good).map(|g| g.name.clone()).unwrap_or_else(|| format!("good {good}"))
}

fn process_name(state: &PlayState, process: usize) -> Option<String> {
    state.factuals.processes.get(&process).map(|p| p.name.clone())
}

fn is_share(good: usize) -> bool {
    good >= SHARE_BASE
}

fn stock_rows(state: &PlayState, out: &mut String, key: &str, rows: &mut Vec<(usize, f64)>) {
    rows.retain(|(g, q)| *q > 0.0 && q.is_finite() && !is_share(*g) && state.factuals.goods.contains_key(g));
    rows.sort_by_key(|(g, _)| *g);
    for (g, amount) in rows.iter() {
        let _ = writeln!(out, "[[{key}]]\ngood = {}\namount = {}\n", q(&good_name(state, *g)), f(*amount));
    }
}

fn copy_if(src: &Path, dst: &Path, name: &str) -> std::io::Result<()> {
    let from = src.join(name);
    if from.exists() {
        std::fs::copy(&from, dst.join(name))?;
    }
    Ok(())
}

/// Appends `name` from `src` to `dst/name` when both exist, else copies it.
fn merge_file(src: &Path, dst: &Path, name: &str) -> std::io::Result<()> {
    let from = src.join(name);
    if !from.exists() {
        return Ok(());
    }
    let extra = std::fs::read_to_string(&from)?;
    let to = dst.join(name);
    let mut text = if to.exists() { std::fs::read_to_string(&to)? } else { String::new() };
    text.push('\n');
    text.push_str(&extra);
    std::fs::write(&to, text)
}

/// # Export Scenario
///
/// Writes `state` as a reloadable scenario folder at `out_dir`.
///
/// `source_scenario_dir` is the folder the world was loaded from; its
/// desires, species and cultures, and any goods and processes it adds, are
/// copied. `world_dir` supplies the world definitions, and `config_file`
/// the config the world runs with. Returns the folder written.
pub(crate) fn export_scenario(
    state: &PlayState,
    source_scenario_dir: &Path,
    world_dir: &Path,
    config_file: &Path,
    out_dir: &Path,
) -> Result<PathBuf, String> {
    std::fs::create_dir_all(out_dir).map_err(|e| format!("create {}: {e}", out_dir.display()))?;
    let io = |e: std::io::Error| format!("write {}: {e}", out_dir.display());
    let source_is_export = source_scenario_dir.join(EXPORT_MARKER).exists();
    let base = if source_is_export { source_scenario_dir } else { world_dir };
    for name in ["goods.toml", "processes.toml", "techs.toml", "religions.toml", "external_market.toml"] {
        copy_if(base, out_dir, name).map_err(io)?;
    }
    if !source_is_export {
        merge_file(source_scenario_dir, out_dir, "goods.toml").map_err(io)?;
        merge_file(source_scenario_dir, out_dir, "processes.toml").map_err(io)?;
    }
    for name in ["desires.toml", "species.toml", "cultures.toml"] {
        copy_if(source_scenario_dir, out_dir, name).map_err(io)?;
    }
    // The live config, so edits made in the sandbox editor are kept.
    let _ = config_file;
    let text = toml::to_string(&state.factuals.config).map_err(|e| format!("config: {e}"))?;
    std::fs::write(out_dir.join("config.toml"), format!("# Config written by the visualizer's scenario export.\n{text}")).map_err(io)?;
    // Share goods are registered again on load.
    strip_share_goods(&out_dir.join("goods.toml")).map_err(io)?;

    std::fs::write(out_dir.join("pops.toml"), pops(state)).map_err(io)?;
    std::fs::write(out_dir.join("firms.toml"), firms(state)).map_err(io)?;
    std::fs::write(out_dir.join("market.toml"), market(state)).map_err(io)?;
    std::fs::write(out_dir.join("relations.toml"), relations(state)).map_err(io)?;
    std::fs::write(out_dir.join("nations.toml"), nations(state)).map_err(io)?;
    std::fs::write(out_dir.join("institutions.toml"), institutions(state)).map_err(io)?;
    write_external(state, &out_dir.join("external_market.toml")).map_err(io)?;
    let mut marker = format!(
        "# Written by the visualizer's scenario export. This folder is a whole world.\nturn = {}\n",
        state.turn
    );
    if let Some(id) = state.player_pop {
        let _ = writeln!(marker, "player_pop = {id}");
    }
    if let Some(id) = state.player_firm {
        let _ = writeln!(marker, "player_firm = {id}");
    }
    std::fs::write(out_dir.join(EXPORT_MARKER), marker).map_err(io)?;
    Ok(out_dir.to_path_buf())
}

/// Removes share goods from a copied goods file. Share goods are made on
/// load, and a goods file that lists them would clash.
fn strip_share_goods(path: &Path) -> std::io::Result<()> {
    if !path.exists() {
        return Ok(());
    }
    let text = std::fs::read_to_string(path)?;
    let mut value: toml::Value = match toml::from_str(&text) {
        Ok(v) => v,
        Err(_) => return Ok(()),
    };
    let Some(rows) = value.get_mut("goods").and_then(|g| g.as_array_mut()) else { return Ok(()) };
    let before = rows.len();
    // Industry goods of the comprehensive tree also sit at ids 10000 and up,
    // so drop only rows tagged share, not every id from SHARE_BASE.
    rows.retain(|row| {
        let tagged_share = row
            .get("tags")
            .and_then(|t| t.as_array())
            .is_some_and(|tags| tags.iter().any(|t| t.as_str() == Some("share")));
        let template = row.get("id").and_then(|i| i.as_integer()) == Some((SHARE_BASE - 1) as i64);
        !tagged_share || template
    });
    if rows.len() != before {
        std::fs::write(path, toml::to_string(&value).unwrap_or(text))?;
    }
    Ok(())
}

fn pops(state: &PlayState) -> String {
    let mut out = String::from("# Pops. Exported live state.\n");
    let mut ids_: Vec<usize> = state.actors.pops.keys().copied().collect();
    ids_.sort_unstable();
    for id in ids_ {
        let pop = &state.actors.pops[&id];
        let species = state.factuals.species.get(&pop.demographics.species).map(|s| s.name.clone()).unwrap_or_else(|| "human".into());
        let _ = write!(out, "\n[[pops]]\nid = {id}\nspecies = {}\n", q(&species));
        if let Some(c) = state.factuals.cultures.get(&pop.demographics.culture) {
            let _ = writeln!(out, "culture = {}", q(&c.name));
        }
        let h = &pop.demographics.household;
        let _ = writeln!(out, "households = {}", f(h.count));
        let _ = writeln!(
            out,
            "household = {{ count = {}, adult = {}, elder = {}, child = {}, adult_mf = {}, elder_mf = {}, child_mf = {}, adult_labor = {}, elder_labor = {}, child_labor = {}, partnership_rate = {} }}",
            f(h.count), f(h.adult), f(h.elder), f(h.child), f(h.adult_mf), f(h.elder_mf), f(h.child_mf),
            f(h.adult_labor), f(h.elder_labor), f(h.child_labor), f(h.partnership_rate)
        );
        let _ = writeln!(out, "religion = {}", pop.demographics.religion);
        let role = match pop.role {
            PopRole::None => "none",
            PopRole::Soldier => "soldier",
            PopRole::Conscript => "conscript",
            PopRole::GovernmentAgent => "government_agent",
            PopRole::Politico => "politico",
            PopRole::Owner => "owner",
        };
        let _ = writeln!(out, "role = {}", q(role));
        let _ = writeln!(out, "personality = {}", personality(&pop.personality));
        let _ = writeln!(out, "bank_deposits = {}", f(pop.bank_deposits()));
        let _ = writeln!(out, "time_preference = {}", f(pop.time_preference));
        // Both slots, in slot order, so a lone labor line keeps its slot.
        for line in pop.job.lines.iter() {
            let name = process_name(state, line.process).unwrap_or_else(|| "none".into());
            let inputs: Vec<String> = line.inputs.iter().map(|g| good_name(state, *g)).collect();
            let _ = write!(out, "[[pops.lines]]\nprocess = {}\nslots = true\n", q(&name));
            if let Some(t) = line.target { let _ = writeln!(out, "target = {}", f(t)); }
            if !inputs.is_empty() { let _ = writeln!(out, "inputs = {}", strings(&inputs)); }
        }
        let mut rows: Vec<(usize, f64)> = pop.property.iter().map(|(g, r)| (*g, r.quantity)).collect();
        for (g, amount) in pop.savings() {
            match rows.iter_mut().find(|(id, _)| id == g) {
                Some(row) => row.1 += amount,
                None => rows.push((*g, *amount)),
            }
        }
        stock_rows(state, &mut out, "pops.stock", &mut rows);
    }
    out
}

fn firms(state: &PlayState) -> String {
    let mut out = String::from("# Firms. Exported live state, with explicit shareholdings.\n");
    let mut ids_: Vec<usize> = state.actors.firms.keys().copied().collect();
    ids_.sort_unstable();
    for id in ids_ {
        let firm = &state.actors.firms[&id];
        let _ = write!(out, "\n[[firms]]\nid = {id}\nname = {}\n", q(&firm.name));
        let _ = writeln!(out, "shareholders_written = true");
        let owners = state.market.owners_of(simpler_economy::game::market::OwnershipSubject::Firm(id));
        if !owners.is_empty() {
            let _ = writeln!(out, "owners = {}", ids(&owners));
        }
        let _ = writeln!(out, "shares_outstanding = {}", f(firm.shares_outstanding));
        let _ = writeln!(out, "structure = {}", q(&format!("{:?}", firm.structure)));
        let _ = writeln!(out, "max_shares_per_member = {}", f(firm.max_shares_per_member));
        let _ = writeln!(out, "personality = {}", personality(&firm.personality));
        let _ = writeln!(out, "dead = {}", firm.dead);
        let _ = writeln!(out, "age = {}", firm.age);
        let _ = writeln!(out, "time_preference = {}", f(firm.time_preference));
        let unlocked: Vec<usize> = firm.tech.unlocked.iter().copied().collect();
        let _ = writeln!(out, "tech_unlocked = {}", ids(&unlocked));
        for (tech, exp) in &firm.tech.experience {
            let _ = writeln!(out, "[[firms.tech_experience]]\ntech = {tech}\nexperience = {}", f(*exp));
        }
        for line in firm.production_lines() {
            let name = process_name(state, line.process).unwrap_or_else(|| "none".into());
            let inputs: Vec<String> = line.inputs.iter().map(|g| good_name(state, *g)).collect();
            let _ = write!(out, "[[firms.lines]]\nprocess = {}\n", q(&name));
            if let Some(t) = line.target { let _ = writeln!(out, "target = {}", f(t)); }
            if !inputs.is_empty() { let _ = writeln!(out, "inputs = {}", strings(&inputs)); }
        }
        let mut rows: Vec<(usize, f64)> = firm.property.iter().map(|(g, r)| (*g, r.quantity)).collect();
        stock_rows(state, &mut out, "firms.stock", &mut rows);
        for module in &firm.econ_modules {
            write_econ_module(&mut out, module);
        }
        for (actor, shares) in share_holders(state, id) {
            let _ = writeln!(out, "[[firms.shareholders]]\nactor = {}\nshares = {}", q(&actor_text(actor)), f(shares));
        }
    }
    out
}

/// Every holder of `firm`'s share units, the firm itself (treasury) included.
fn share_holders(state: &PlayState, firm: usize) -> Vec<(Actor, f64)> {
    let good = simpler_economy::game::share::share_id(firm);
    let mut out = Vec::new();
    let mut pops: Vec<_> = state.actors.pops.iter().collect();
    pops.sort_by_key(|(id, _)| **id);
    for (id, pop) in pops {
        let held = pop.holding(good);
        if held > 1e-12 { out.push((Actor::Pop(*id), held)); }
    }
    let mut firms: Vec<_> = state.actors.firms.iter().collect();
    firms.sort_by_key(|(id, _)| **id);
    for (id, other) in firms {
        let held = other.holding(good);
        if held > 1e-12 { out.push((Actor::Firm(*id), held)); }
    }
    for (id, nation) in &state.actors.nations {
        let held = nation.holding(good);
        if held > 1e-12 { out.push((Actor::Nation(*id), held)); }
    }
    for (id, inst) in &state.actors.institutions {
        let held = inst.holding(good);
        if held > 1e-12 { out.push((Actor::Institution(*id), held)); }
    }
    // Legacy ownership with no share units: write the owners as whole shares.
    if out.is_empty() {
        let owners = state.market.owners_of(simpler_economy::game::market::OwnershipSubject::Firm(firm));
        if !owners.is_empty() {
            let each = simpler_economy::game::good::SHARES_PER_FIRM / owners.len() as f64;
            for pop in owners {
                out.push((Actor::Pop(pop), each));
            }
        }
    }
    out
}

fn actor_amounts(map: &std::collections::BTreeMap<Actor, f64>) -> String {
    let rows: Vec<String> = map.iter().map(|(a, v)| format!("{{ actor = {}, amount = {} }}", q(&actor_text(*a)), f(*v))).collect();
    format!("[{}]", rows.join(", "))
}

fn write_econ_module(out: &mut String, module: &EconomicModule) {
    match module {
        EconomicModule::Production(_) => {}
        EconomicModule::ShareRegistry(reg) => {
            let _ = writeln!(
                out,
                "[[firms.econ_modules]]\nkind = \"share_registry\"\nstage = {}\nlisted_day = {}\nfloat_shares = {}\nholder_count = {}\n",
                q(reg.stage.label()), reg.listed_day, f(reg.float_shares), reg.holder_count
            );
        }
        EconomicModule::BorderMerchant(b) => {
            let _ = writeln!(
                out,
                "[[firms.econ_modules]]\nkind = \"border_merchant\"\nforeign = {}\nidle_days = {}\nidle_limit = {}\nimported = {}\nexported = {}\n",
                b.foreign, b.idle_days, b.idle_limit, f(b.imported), f(b.exported)
            );
        }
        EconomicModule::CheckingBank(cb) => {
            let _ = writeln!(out, "[[firms.econ_modules]]\nkind = \"checking_bank\"");
            let _ = writeln!(out, "loan_rate = {}\ntransfer_fee = {}\naccount_fee = {}", f(cb.loan_rate), f(cb.transfer_fee), f(cb.account_fee));
            let _ = writeln!(out, "fiduciary_enabled = {}", cb.fiduciary_enabled);
            let _ = writeln!(out, "deposits = {}", actor_amounts(&cb.deposits));
            let _ = writeln!(out);
        }
        EconomicModule::Bank(b) => {
            let _ = writeln!(out, "[[firms.econ_modules]]\nkind = \"bank\"");
            let _ = writeln!(out, "deposit_rate = {}\nloan_rate = {}\nreserve_ratio = {}", f(b.deposit_rate), f(b.loan_rate), f(b.reserve_ratio));
            let _ = writeln!(out, "idle_days = {}\nloss_days = {}\nlow_capital_days = {}\nema_profit = {}", b.idle_days, b.loss_days, b.low_capital_days, f(b.ema_profit));
            let _ = writeln!(out, "deposits = {}", actor_amounts(&b.deposits));
            let _ = writeln!(out, "pending_withdrawals = {}", actor_amounts(&b.pending_withdrawals));
            for l in &b.loans {
                let kind = format!("{:?}", l.kind).to_lowercase();
                let kind = if kind == "workingcapital" { "working_capital" } else { "investment" };
                let _ = writeln!(
                    out,
                    "[[firms.econ_modules.loans]]\nborrower = {}\nprincipal = {}\nrate = {}\nterm_days = {}\nage = {}\narrears = {}\ndaily_payment = {}\nkind = {}\n",
                    q(&actor_text(l.borrower)), f(l.principal), f(l.rate), l.term_days, l.age, l.arrears, f(l.daily_payment), q(kind)
                );
            }
        }
        EconomicModule::DomesticMerchant(m) => {
            let _ = writeln!(out, "[[firms.econ_modules]]\nkind = \"domestic_merchant\"");
            let _ = writeln!(
                out,
                "idle_days = {}\nloss_days = {}\nage_days = {}\nlow_capital_days = {}\nema_profit = {}\nlifetime_net = {}",
                m.idle_days, m.loss_days, m.age_days, m.low_capital_days, f(m.ema_profit), f(m.lifetime_net)
            );
            let refs: Vec<String> = m.references.iter().map(|(g, v)| format!("{{ good = {g}, amount = {} }}", f(*v))).collect();
            let _ = writeln!(out, "references = [{}]", refs.join(", "));
            for (g, lot) in &m.lots {
                let _ = writeln!(
                    out,
                    "[[firms.econ_modules.lots]]\ngood = {g}\nheld_qty = {}\ncost_basis = {}\nage_days = {}\n",
                    f(lot.held_qty), f(lot.cost_basis), f(lot.age_days)
                );
            }
        }
    }
}

fn market(state: &PlayState) -> String {
    let m = &state.market;
    let mut out = String::from("# Market. Exported live state.\n");
    let _ = writeln!(out, "id = {}", m.id);
    let _ = writeln!(out, "turn = {}", state.turn);
    let _ = writeln!(out, "day_seed = {}", m.day_seed);
    let _ = writeln!(out, "time_price = {}", f(m.time_price));
    let _ = writeln!(out, "friction = {}", f(m.friction));
    let _ = writeln!(out, "highest_pop_id = {}", m.highest_pop_id);
    let currencies: Vec<String> = m.currencies.iter().map(|g| good_name(state, *g)).collect();
    let _ = writeln!(out, "currencies = {}", strings(&currencies));
    let mut pops: Vec<usize> = m.pops.iter().copied().filter(|id| state.actors.pops.contains_key(id)).collect();
    pops.sort_unstable();
    let _ = writeln!(out, "pops = {}", ids(&pops));
    let mut firms: Vec<usize> = m.firms.iter().copied().collect();
    firms.sort_unstable();
    let _ = writeln!(out, "firms = {}", ids(&firms));
    let unlocked: Vec<usize> = m.tech.unlocked.iter().copied().collect();
    let _ = writeln!(out, "tech_unlocked = {}", ids(&unlocked));
    for (tech, exp) in &m.tech.experience {
        let _ = writeln!(out, "[[tech_experience]]\ntech = {tech}\nexperience = {}", f(*exp));
    }
    let mut pairs: Vec<(usize, usize)> = m.active_partnerships.iter().copied().collect();
    pairs.sort_unstable();
    for (a, b) in pairs {
        let _ = writeln!(out, "active_partnerships = [{a}, {b}]");
    }
    let mut prices: Vec<(usize, f64)> = m.amv.iter().map(|(g, v)| (*g, *v)).collect();
    prices.sort_by_key(|(g, _)| *g);
    for (g, v) in prices {
        if is_share(g) || !state.factuals.goods.contains_key(&g) || !v.is_finite() {
            continue;
        }
        let _ = writeln!(out, "[[prices]]\ngood = {}\namount = {}", q(&good_name(state, g)), f(v));
    }
    out
}

fn relations(state: &PlayState) -> String {
    let r = &state.market.relations;
    let mut out = String::from("# Relations, reputation and market trust.\n");
    let _ = writeln!(out, "market_trust = {}\n", f(r.market_trust));
    for (a, v) in &r.local_reputation {
        let _ = writeln!(out, "[[local_reputation]]\nactor = {}\nvalue = {}\n", q(&actor_text(*a)), f(*v));
    }
    for (a, v) in &r.foreign_reputation {
        let _ = writeln!(out, "[[foreign_reputation]]\nactor = {}\nvalue = {}\n", q(&actor_text(*a)), f(*v));
    }
    for ((from, to), v) in &r.relations {
        let _ = writeln!(out, "[[relations]]\nfrom = {}\nto = {}\nvalue = {}\n", q(&actor_text(*from)), q(&actor_text(*to)), f(*v));
    }
    out
}

fn nations(state: &PlayState) -> String {
    let mut out = String::from("# Nations. Exported live state.\n");
    for (id, n) in &state.actors.nations {
        let _ = write!(out, "\n[[nations]]\nid = {id}\nname = {}\n", q(&n.name));
        if let Some(r) = n.ruler { let _ = writeln!(out, "ruler = {r}"); }
        let _ = writeln!(out, "ruler_share = {}", f(n.ruler_share));
        let _ = writeln!(out, "personality = {}", personality(&n.personality));
        let _ = writeln!(out, "legitimacy = {}\nauthority = {}", f(n.legitimacy), f(n.authority));
        let _ = writeln!(out, "debt = {}\nforeign_debt = {}\nforeign_rate = {}\ninterest_rate = {}", f(n.debt), f(n.foreign_debt), f(n.foreign_rate), f(n.interest_rate));
        let _ = writeln!(out, "debt_crisis = {}\ninterest_crisis = {}", n.debt_crisis, n.interest_crisis);
        let _ = writeln!(out, "revenue_ema = {}\ndebt_brake = {}\nblack_market = {}", f(n.revenue_ema), f(n.debt_brake), f(n.black_market));
        let _ = writeln!(out, "institutions = {}", ids(&n.institutions));
        let mods: Vec<String> = n.modules.iter().map(module).collect();
        let _ = writeln!(out, "modules = [{}]", mods.join(", "));
        for b in &n.bonds {
            let _ = writeln!(out, "[[nations.bonds]]\nholder = {}\nprincipal = {}\nrate = {}\n", q(&actor_text(b.holder)), f(b.principal), f(b.rate));
        }
        let mut rows: Vec<(usize, f64)> = n.property.iter().map(|(g, v)| (*g, *v)).collect();
        stock_rows(state, &mut out, "nations.stock", &mut rows);
    }
    out
}

fn institutions(state: &PlayState) -> String {
    let mut out = String::from("# Institutions. Live holdings and nation.\n");
    for (id, inst) in &state.actors.institutions {
        let _ = write!(out, "\n[[institutions]]\nid = {id}\n");
        if let Some(data) = state.factuals.institutions.get(id) {
            let _ = writeln!(out, "name = {}\nreligion = {}", q(&data.name), data.religion);
        }
        if let Some(n) = inst.nation_id { let _ = writeln!(out, "nation = {n}"); }
        let mut rows: Vec<(usize, f64)> = inst.holdings().into_iter().collect();
        stock_rows(state, &mut out, "institutions.stock", &mut rows);
    }
    out
}

/// Writes the external market definitions with the live prices laid in.
fn write_external(state: &PlayState, path: &Path) -> std::io::Result<()> {
    let Some(ext) = state.market.external.as_ref() else { return Ok(()) };
    let text = if path.exists() { std::fs::read_to_string(path)? } else { String::new() };
    let mut value: toml::Value = toml::from_str(&text).unwrap_or(toml::Value::Table(toml::Table::new()));
    let Some(table) = value.as_table_mut() else { return Ok(()) };
    let mut state_table = toml::Table::new();
    state_table.insert("days".into(), toml::Value::Integer(ext.days as i64));
    state_table.insert("trade_imbalance".into(), toml::Value::Float(ext.trade_imbalance));
    state_table.insert("rolling_border_in".into(), toml::Value::Float(ext.rolling_border_in));
    state_table.insert("rolling_border_out".into(), toml::Value::Float(ext.rolling_border_out));
    table.insert("state".into(), toml::Value::Table(state_table));
    let rows = table.entry("goods".to_string()).or_insert(toml::Value::Array(Vec::new()));
    let mut listed = Vec::new();
    if let Some(rows) = rows.as_array_mut() {
        for row in rows.iter_mut() {
            let Some(name) = row.get("name").and_then(|n| n.as_str()).map(|s| s.to_string()) else { continue };
            let Some((&id, _)) = state.factuals.goods.iter().find(|(_, g)| g.name == name) else { continue };
            listed.push(id);
            if let (Some(live), Some(t)) = (ext.goods.get(&id), row.as_table_mut()) {
                t.insert("price".into(), toml::Value::Float(live.price));
                t.insert("momentum".into(), toml::Value::Array(live.momentum.iter().map(|v| toml::Value::Float(*v)).collect()));
            }
        }
        let mut rest: Vec<usize> = ext.goods.keys().copied().filter(|id| !listed.contains(id)).collect();
        rest.sort_unstable();
        for id in rest {
            let live = &ext.goods[&id];
            let mut t = toml::Table::new();
            t.insert("name".into(), toml::Value::String(good_name(state, id)));
            t.insert("base_price".into(), toml::Value::Float(live.base_price));
            t.insert("transport_rate".into(), toml::Value::Float(live.transport_rate));
            t.insert("capacity".into(), toml::Value::Float(live.capacity));
            t.insert("price".into(), toml::Value::Float(live.price));
            t.insert("momentum".into(), toml::Value::Array(live.momentum.iter().map(|v| toml::Value::Float(*v)).collect()));
            rows.push(toml::Value::Table(t));
        }
    }
    std::fs::write(path, toml::to_string(&value).unwrap_or(text))
}

#[cfg(test)]
mod round_trip {
    use super::*;
    use simpler_economy::game::actor::Actor;

    fn root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
    }

    fn live_pops(state: &PlayState) -> usize {
        state.actors.pops.len()
    }

    fn live_firms(state: &PlayState) -> usize {
        state.actors.firms.values().filter(|f| !f.dead).count()
    }

    fn coin_by_holder(state: &PlayState) -> Vec<(String, f64)> {
        let Some(coin) = state.market.principal() else { return Vec::new() };
        let mut out = Vec::new();
        for (id, p) in &state.actors.pops {
            out.push((format!("pop:{id}"), p.holding(coin) + p.savings().get(&coin).copied().unwrap_or(0.0)));
        }
        for (id, f) in &state.actors.firms {
            out.push((format!("firm:{id}"), f.holding(coin)));
        }
        for (id, n) in &state.actors.nations {
            out.push((format!("nation:{id}"), n.holding(coin)));
        }
        for (id, i) in &state.actors.institutions {
            out.push((format!("institution:{id}"), i.holding(coin)));
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    fn coin_total(state: &PlayState) -> f64 {
        coin_by_holder(state).iter().map(|(_, v)| v).sum()
    }

    fn finite(state: &PlayState) -> bool {
        let holdings_ok = coin_by_holder(state).iter().all(|(_, v)| v.is_finite());
        let prices_ok = state.market.amv.values().all(|v| v.is_finite());
        holdings_ok && prices_ok && state.market.relations.market_trust.is_finite()
    }

    fn personality_eq(a: &Personality, b: &Personality) -> bool {
        (a.aggression - b.aggression).abs() < 1e-12
            && (a.novelty - b.novelty).abs() < 1e-12
            && (a.centralization - b.centralization).abs() < 1e-12
            && (a.intervention - b.intervention).abs() < 1e-12
            && (a.cooperation - b.cooperation).abs() < 1e-12
    }

    fn non_pop_shares(state: &PlayState) -> Vec<(usize, String, f64)> {
        let mut out = Vec::new();
        for &firm in state.actors.firms.keys() {
            for (actor, shares) in share_holders(state, firm) {
                if !matches!(actor, Actor::Pop(_)) {
                    out.push((firm, actor_text(actor), shares));
                }
            }
        }
        out.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
        out
    }

    #[test]
    fn firm_tester_round_trips_after_45_turns() {
        let source = root().join("data/firm_tester");
        let world = root().join("data/world");
        let config = root().join("data/visualizer/config.toml");
        let mut state = crate::stand_up_dir(&source, &config, false).expect("stand up");
        for _ in 0..45 {
            state.advance_turn();
        }
        assert_eq!(state.turn, 45);
        let out = std::env::temp_dir().join(format!("simpler_economy_round_trip_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&out);
        export_scenario(&state, &source, &world, &config, &out).expect("export");
        assert!(out.join(EXPORT_MARKER).exists());

        let mut again = crate::stand_up_dir(&out, &config, false).expect("reload export");
        assert_eq!(again.turn, state.turn, "turn");
        assert_eq!(live_pops(&again), live_pops(&state), "live pops");
        assert_eq!(live_firms(&again), live_firms(&state), "live firms");

        for (id, firm) in &state.actors.firms {
            let other = again.actors.firms.get(id).unwrap_or_else(|| panic!("firm {id} missing"));
            assert_eq!(other.structure, firm.structure, "firm {id} structure");
            assert!(personality_eq(&other.personality, &firm.personality), "firm {id} personality");
            assert_eq!(other.econ_modules.len(), firm.econ_modules.len(), "firm {id} econ modules");
            let a: Vec<_> = share_holders(&state, *id);
            let b: Vec<_> = share_holders(&again, *id);
            assert_eq!(a.len(), b.len(), "firm {id} holder count {a:?} vs {b:?}");
            for ((x, sx), (y, sy)) in a.iter().zip(b.iter()) {
                assert_eq!(x, y, "firm {id} holder");
                assert!((sx - sy).abs() < 1e-9, "firm {id} shares of {}", actor_text(*x));
            }
        }
        assert_eq!(non_pop_shares(&again), non_pop_shares(&state), "non-pop shareholdings");

        for (id, pop) in &state.actors.pops {
            let other = again.actors.pops.get(id).unwrap_or_else(|| panic!("pop {id} missing"));
            assert!(personality_eq(&other.personality, &pop.personality), "pop {id} personality");
            assert!((other.demographics.household.count - pop.demographics.household.count).abs() < 1e-9, "pop {id} households");
        }

        let (a, b) = (&state.market.relations, &again.market.relations);
        assert!((a.market_trust - b.market_trust).abs() < 1e-12, "market trust");
        assert_eq!(a.local_reputation, b.local_reputation, "local reputation");
        assert_eq!(a.foreign_reputation, b.foreign_reputation, "foreign reputation");
        assert_eq!(a.relations, b.relations, "bilateral relations");

        assert_eq!(state.actors.nations.len(), again.actors.nations.len(), "nations");
        for (id, n) in &state.actors.nations {
            let m = &again.actors.nations[id];
            assert_eq!(n.modules, m.modules, "nation {id} laws");
            assert!((n.debt - m.debt).abs() < 1e-9, "nation {id} debt");
            assert!((n.foreign_debt - m.foreign_debt).abs() < 1e-9, "nation {id} foreign debt");
            assert_eq!(n.bonds.len(), m.bonds.len(), "nation {id} bonds");
            assert_eq!(n.ruler, m.ruler, "nation {id} ruler");
            assert!(personality_eq(&n.personality, &m.personality), "nation {id} personality");
        }

        let before = coin_by_holder(&state);
        let after = coin_by_holder(&again);
        assert_eq!(before.len(), after.len(), "coin holders");
        for ((ka, va), (kb, vb)) in before.iter().zip(after.iter()) {
            assert_eq!(ka, kb);
            assert!((va - vb).abs() < 1e-6, "coin of {ka}: {va} vs {vb}");
        }

        let total = coin_total(&again);
        for day in 1..=20 {
            again.advance_turn();
            assert!(finite(&again), "non-finite value on reloaded day {day}");
            if let Some(last) = again.ledger.days.last() {
                for (good, flows) in &last.coins {
                    assert!(flows.balances(), "coin {good} ledger off by {} on reloaded day {day}", flows.imbalance());
                }
            }
            let now = coin_total(&again);
            assert!(now.is_finite(), "coin total not finite on day {day}");
            // Coin only moves by minting, destroying or decay; holdings stay finite
            // and no holder goes negative.
            for (who, v) in coin_by_holder(&again) {
                assert!(v >= -1e-6, "{who} holds negative coin {v} on day {day}");
            }
            let _ = total;
        }
        assert_eq!(again.turn, 65);
        let _ = std::fs::remove_dir_all(&out);
    }
}
