use crate::game::econ_module::EconomicModule;
use crate::game::firm::Firm;

/// Whether [firm] may add [module] without holding two of the same kind.
/// Production may repeat only when the process differs.
pub fn can_add_module(firm: &Firm, module: &EconomicModule) -> bool {
    match module {
        EconomicModule::Production(line) => !firm.production_lines().any(|l| l.process == line.process),
        EconomicModule::Bank(_) => firm.bank().is_none(),
        EconomicModule::CheckingBank(_) => firm.checking_bank().is_none(),
        EconomicModule::DomesticMerchant(_) => !firm.is_domestic_merchant(),
        EconomicModule::BorderMerchant(_) => firm.border_merchant().is_none(),
        EconomicModule::ShareRegistry(_) => !firm.econ_modules.iter().any(|m| matches!(m, EconomicModule::ShareRegistry(_))),
    }
}

/// Adds [module] if the one-per-kind rule allows it. Returns whether it was added.
pub fn try_add_module(firm: &mut Firm, module: EconomicModule) -> bool {
    if !can_add_module(firm, &module) {
        return false;
    }
    firm.econ_modules.push(module);
    true
}
