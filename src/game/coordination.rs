//! Group price targets and daily drift pressure for Associations, Guilds, and Trusts,
//! plus daily telemetry counters (`MutualDayStats`).
//!
//! Each group firm (`Association`, `Trust`, `Guild`) maintains its own target
//! bid/ask prices in its `DealBook` (`deal.bid_abs` / `deal.ask_abs`), seeded
//! from member prices (or market price) when absent. Before `Market::post_asks`,
//! member firms feel a daily drift pressure toward their group's own price:
//! weaker for Associations and Guilds, stronger for Trusts. No artificial
//! market-price clamp or band is applied; normal deal stepping and natural
//! floors keep prices grounded.

use std::collections::{BTreeMap, BTreeSet};

use crate::game::factuals::Factuals;
use crate::game::firm::Firm;
use crate::game::firm_structure::FirmStructure;
use crate::game::good::TIME;
use crate::game::market::Market;
use crate::game::mutual::group_member_firms_slice;

/// Daily telemetry counters for inverted and mutual firm structures.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MutualDayStats {
    pub active_partnerships: usize,
    pub active_associations: usize,
    pub active_trusts: usize,
    pub active_guilds: usize,
    pub active_cooperatives: usize,
    pub partnership_mergers: usize,
    pub dues_payments: usize,
    pub dues_coin: f64,
    pub support_payments: usize,
    pub support_coin: f64,
    pub price_nudges: usize,
    /// Associations co-founded by 3+ mutually invested firms (cumulative).
    pub associations_cofounded: usize,
}

/// Refreshes the active structure counts in `MutualDayStats` from live firms.
pub fn refresh_structure_counts(
    stats: &mut MutualDayStats,
    active_partnerships: usize,
    firms: &crate::game::util::HashMap<usize, Firm>,
) {
    stats.active_partnerships = active_partnerships;
    stats.active_associations = 0;
    stats.active_trusts = 0;
    stats.active_guilds = 0;
    stats.active_cooperatives = 0;
    for f in firms.values() {
        if f.is_dead() {
            continue;
        }
        match f.structure {
            FirmStructure::Association => stats.active_associations += 1,
            FirmStructure::Trust => stats.active_trusts += 1,
            FirmStructure::Guild => stats.active_guilds += 1,
            FirmStructure::Cooperative => stats.active_cooperatives += 1,
            _ => {}
        }
    }
}

/// Applies daily drift pressure on member firms' `deal.bid_abs` and `deal.ask_abs`
/// toward each live group firm's (`Association`, `Guild`, `Trust`) own target
/// price on shared industry goods.
///
/// Runs in `Market::market_day` after firm offers are posted and before
/// `Market::post_asks`, only when `factuals.config.deal.enabled` is true.
/// Skips `TIME`, currencies, and auctioned/share goods.
///
/// Returns the number of bid/ask nudges applied.
pub fn run_group_price_coordination(
    market: &Market,
    factuals: &Factuals,
    firms: &mut [Firm],
) -> usize {
    if !factuals.config.deal.enabled {
        return 0;
    }
    let cfg = &factuals.config.firm.mutual;
    let tick = factuals.config.market.price_tick.max(1e-9);

    let idx_of: BTreeMap<usize, usize> = firms
        .iter()
        .enumerate()
        .filter(|(_, f)| !f.is_dead() && !f.is_foreign_trader())
        .map(|(at, f)| (f.id, at))
        .collect();

    let mut group_ids: Vec<usize> = firms
        .iter()
        .filter(|f| !f.is_dead() && f.is_group_firm())
        .map(|f| f.id)
        .collect();
    group_ids.sort_unstable();

    let mut nudges = 0usize;

    for gid in group_ids {
        let Some(&g_at) = idx_of.get(&gid) else {
            continue;
        };
        let alpha = firms[g_at].structure.price_drift_rate(cfg);
        if alpha <= 0.0 {
            continue;
        }
        let members = group_member_firms_slice(gid, factuals, market, firms);
        if members.is_empty() {
            continue;
        }

        // Collect all shared goods traded/produced by member firms or tracked by the group.
        let mut goods: BTreeSet<usize> = BTreeSet::new();
        for &g in firms[g_at].deal.ask_abs.keys().chain(firms[g_at].deal.bid_abs.keys()) {
            goods.insert(g);
        }
        for &mid in &members {
            if let Some(&m_at) = idx_of.get(&mid) {
                for line in firms[m_at].production_lines() {
                    if let Some(proc) = factuals.get_process(line.process) {
                        for inp in &proc.inputs {
                            goods.insert(inp.good);
                        }
                        for out in &proc.outputs {
                            goods.insert(out.good);
                        }
                    }
                }
                for &g in firms[m_at].deal.ask_abs.keys().chain(firms[m_at].deal.bid_abs.keys()) {
                    goods.insert(g);
                }
            }
        }

        for good in goods {
            if good == TIME
                || market.is_currency(factuals, good)
                || factuals.is_auctioned(good)
            {
                continue;
            }

            // Ensure the group firm has its own target ask & bid for this good
            // (seeded from member average or market price when absent).
            let group_ask = if let Some(&p) = firms[g_at].deal.ask_abs.get(&good) {
                p
            } else {
                let mut sum = 0.0;
                let mut cnt = 0usize;
                for &mid in &members {
                    if let Some(&m_at) = idx_of.get(&mid) {
                        if let Some(&p) = firms[m_at].deal.ask_abs.get(&good) {
                            sum += p;
                            cnt += 1;
                        }
                    }
                }
                let seed = if cnt > 0 {
                    sum / cnt as f64
                } else {
                    market.price(good).max(tick)
                };
                if seed.is_finite() && seed > 0.0 {
                    firms[g_at].deal.ask_abs.insert(good, seed);
                    seed
                } else {
                    continue;
                }
            };

            let group_bid = if let Some(&p) = firms[g_at].deal.bid_abs.get(&good) {
                p
            } else {
                let mut sum = 0.0;
                let mut cnt = 0usize;
                for &mid in &members {
                    if let Some(&m_at) = idx_of.get(&mid) {
                        if let Some(&p) = firms[m_at].deal.bid_abs.get(&good) {
                            sum += p;
                            cnt += 1;
                        }
                    }
                }
                let seed = if cnt > 0 {
                    sum / cnt as f64
                } else {
                    market.price(good).max(tick)
                };
                if seed.is_finite() && seed > 0.0 {
                    firms[g_at].deal.bid_abs.insert(good, seed);
                    seed
                } else {
                    continue;
                }
            };

            // Apply daily drift pressure on each member's ask_abs and bid_abs toward the group's price.
            for &mid in &members {
                let Some(&m_at) = idx_of.get(&mid) else {
                    continue;
                };
                if let Some(ask) = firms[m_at].deal.ask_abs.get_mut(&good) {
                    let floor = firms[m_at].deal.ask_floor.get(&good).copied().unwrap_or(0.0);
                    let next = (*ask + alpha * (group_ask - *ask)).max(floor).max(tick);
                    if (next - *ask).abs() > 1e-12 {
                        *ask = next;
                        nudges += 1;
                    }
                }
                if let Some(bid) = firms[m_at].deal.bid_abs.get_mut(&good) {
                    let next = (*bid + alpha * (group_bid - *bid)).max(tick);
                    if (next - *bid).abs() > 1e-12 {
                        *bid = next;
                        nudges += 1;
                    }
                }
            }
        }
    }

    nudges
}
