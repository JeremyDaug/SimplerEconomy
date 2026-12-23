//! Banking & Merchants window: bank books, loans, and domestic merchants.

use super::*;
use simpler_economy::game::econ_module::EconomicModule;

impl Visualizer {
    pub(super) fn show_banking_window(&mut self, ctx: &egui::Context) {
        let mut open = self.show_banking;
        egui::Window::new("Banking & Merchants")
            .open(&mut open)
            .default_width(980.0)
            .default_height(680.0)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("banking_body")
                    .auto_shrink([false, false])
                    .show(ui, |ui| self.banking_body(ui));
            });
        self.show_banking = open;
    }

    fn banking_body(&mut self, ui: &mut egui::Ui) {
        let state = &self.state;
        let live = common::live_firms(state);
        let banks: Vec<usize> = live.iter().copied().filter(|id| state.actors.firms[id].is_bank()).collect();
        let merchants: Vec<usize> = live.iter().copied().filter(|id| state.actors.firms[id].is_domestic_merchant()).collect();
        let mut open_firm: Option<usize> = None;

        ui.strong(format!("Banks ({})", banks.len()));
        if banks.is_empty() {
            ui.label("  (no live banks)");
        }
        let mut totals = (0.0, 0.0, 0usize, 0.0, 0.0);
        for &id in &banks {
            let f = &state.actors.firms[&id];
            let Some(b) = f.bank() else { continue };
            totals.0 += b.total_deposits();
            totals.1 += b.total_loans();
            totals.2 += b.loans.len();
            totals.3 += b.stats.loan_defaults;
            totals.4 += b.stats.bond_defaults;
            ui.separator();
            ui.horizontal(|ui| {
                if ui.link(egui::RichText::new(common::firm_name(state, id)).strong()).clicked() {
                    open_firm = Some(id);
                }
                ui.label(format!("coin {:.1}", firm_coin(state, f)));
            });
            ui.label(format!(
                "Deposits {:.1} ({} depositors, {} queued withdrawals {:.1}) | Loans {:.1} ({} loans)",
                b.total_deposits(), b.deposits.len(), b.pending_withdrawals.len(), b.total_pending_withdrawals(), b.total_loans(), b.loans.len()
            ));
            ui.label(format!(
                "Reserve ratio {:.1}% | Rates: deposit {:.3}%/d, loan {:.3}%/d, bond {:.3}%/d",
                b.reserve_ratio * 100.0, b.deposit_rate * 100.0, b.loan_rate * 100.0, b.bond_rate() * 100.0
            ));
            let s = &b.stats;
            ui.label(format!(
                "Net {:+.3}/day (avg {:+.3}) | Interest earned {:.2}, paid {:.2}, bond interest {:.2} | Defaults: loans {:.2}, bonds {:.2}",
                b.day_net, b.ema_profit, s.interest_earned, s.interest_paid, s.bond_interest_earned, s.loan_defaults, s.bond_defaults
            ));
            ui.label(format!(
                "Originated {:.1} (investment {:.1}, {} loans) | Repaid {:.1} | Early repayments {:.1} | Idle {}d, losing {}d, low capital {}d",
                s.loans_originated, s.investment_loans_originated, s.investment_loan_count, s.loans_repaid, s.early_repayments, b.idle_days, b.loss_days, b.low_capital_days
            ));
            if !b.deposits.is_empty() {
                egui::CollapsingHeader::new(format!("Depositors ({})", b.deposits.len()))
                    .id_salt(("bank_deposits", id))
                    .show(ui, |ui| {
                        let mut deps: Vec<_> = b.deposits.iter().collect();
                        deps.sort_by(|a, c| c.1.total_cmp(a.1));
                        for (actor, amount) in deps {
                            let queued = b.pending_withdrawals.get(actor).copied().unwrap_or(0.0);
                            ui.label(format!(
                                "  {}: {:.2}{}",
                                common::holder_label(state, *actor, false),
                                amount,
                                if queued > 0.0 { format!(" (queued withdrawal {queued:.2})") } else { String::new() }
                            ));
                        }
                    });
            }
            if !b.loans.is_empty() {
                egui::Grid::new(("bank_loans", id)).striped(true).show(ui, |ui| {
                    for h in ["Borrower", "Kind", "Principal", "Rate/day", "Term", "Age", "Arrears", "Daily payment"] {
                        ui.strong(h);
                    }
                    ui.end_row();
                    for loan in &b.loans {
                        ui.label(common::holder_label(state, loan.borrower, false));
                        ui.label(format!("{:?}", loan.kind));
                        ui.label(format!("{:.2}", loan.principal));
                        ui.label(format!("{:.3}%", loan.rate * 100.0));
                        ui.label(format!("{}d", loan.term_days));
                        ui.label(format!("{}d", loan.age));
                        if loan.arrears > 0 {
                            ui.colored_label(egui::Color32::from_rgb(230, 120, 90), format!("{}d", loan.arrears));
                        } else {
                            ui.label("0");
                        }
                        ui.label(format!("{:.2}", loan.daily_payment));
                        ui.end_row();
                    }
                });
            }
        }
        if !banks.is_empty() {
            ui.separator();
            ui.label(format!(
                "All banks: deposits {:.1} | loans {:.1} ({} loans) | lifetime loan defaults {:.2}, bond defaults {:.2}",
                totals.0, totals.1, totals.2, totals.3, totals.4
            ));
        }

        ui.separator();
        ui.strong(format!("Domestic merchants ({})", merchants.len()));
        if merchants.is_empty() {
            ui.label("  (no live domestic merchants)");
        } else {
            egui::Grid::new("merchants_grid").striped(true).show(ui, |ui| {
                for h in ["Firm", "Stock units", "Stock cost", "Lots", "Bought", "Sold", "Net/day", "Avg profit", "Lifetime net", "Idle", "Losing"] {
                    ui.strong(h);
                }
                ui.end_row();
                for &id in &merchants {
                    let f = &state.actors.firms[&id];
                    let Some(m) = f.econ_modules.iter().find_map(|m| match m {
                        EconomicModule::DomesticMerchant(m) => Some(m),
                        _ => None,
                    }) else { continue };
                    if ui.link(common::firm_name(state, id)).clicked() {
                        open_firm = Some(id);
                    }
                    ui.label(format!("{:.1}", m.stock_units()));
                    ui.label(format!("{:.2}", m.stock_cost()));
                    ui.label(format!("{}", m.lots.values().filter(|l| l.held_qty > 0.0).count()));
                    ui.label(format!("{:.1}", m.bought_units));
                    ui.label(format!("{:.1}", m.sold_units));
                    ui.label(format!("{:+.3}", m.day_net));
                    ui.label(format!("{:+.3}", m.ema_profit));
                    ui.label(format!("{:+.2}", m.lifetime_net));
                    ui.label(format!("{}d", m.idle_days));
                    ui.label(format!("{}d", m.loss_days));
                    ui.end_row();
                }
            });
            for &id in &merchants {
                let f = &state.actors.firms[&id];
                let Some(m) = f.econ_modules.iter().find_map(|m| match m {
                    EconomicModule::DomesticMerchant(m) => Some(m),
                    _ => None,
                }) else { continue };
                let lots: Vec<String> = m.lots.iter()
                    .filter(|(_, l)| l.held_qty > 0.0)
                    .map(|(&g, l)| format!("{} {:.1} (cost {:.2})", good_name(state, g), l.held_qty, l.cost_basis))
                    .collect();
                if !lots.is_empty() {
                    ui.label(format!("{} stocks: {}", common::firm_name(state, id), lots.join(", ")));
                }
            }
        }

        if let Some(id) = open_firm {
            self.open_firm_popup(id);
        }
    }
}
