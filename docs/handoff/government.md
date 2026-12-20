# Government plan

The government is an NPC organization the player (a firm) plays against or with. V1 stays single-market. The player does not set policy directly; they interact with an autonomous nation that taxes, spends, regulates, and can fail.

Current surface (as of Dec 2026): `Nation` holds property, a `Vec<Module>`, a ruler pop, and a ruler share. `SalesTax` and `Ban` modules exist (enforcement stubbed). `PlayState::government_day` fills tax bags from `Market::sold` and collects with a dodge hook. Institutions (church) already use the same `Module` system and `CoinHolder` trait.

## Framing

- Player is a firm in the market.
- Government is an NPC with goals, meters (legitimacy, authority), and failure modes.
- Interaction: help it (favors, charters, stability) or challenge/capture it (bribes, monopoly use against rivals, push toward crisis). Tension is nationalization vs corporate capture.
- Institutions can be independent or integrated. Integrated ones gain power but compete with other integrated institutions. Independent ones act freely but can be targeted.

## Revenue

Expand the existing tax bag. Goods already have `categories: Vec<String>` and `tags`.

- Sales tax: specific good, one or more categories (labor, vice, etc.), or all tradeable goods. Percent of value or flat per unit. Applies to pops, firms, or both.
- Wealth tax: percent of the value of holdings (or of coin + selected goods). Needs a floor or progressive schedule so thin actors are not zeroed every day. Partial collection remains the safety valve.
- Income tax: distinct from sales. Prefer "sales hits non-labor goods; income hits wages, dividends, and owner pay." Alternative is a pure cash-flow tax on the day's positive flows.
- Poll tax: per household or per adult. Sits next to the existing tithe logic.
- Future: tariffs (multi-market) and land/plot taxes (more live land).

Bureaucracy: high legitimacy/happiness buys cheap administrative capacity; low legitimacy requires expensive enforcement. Adding or raising taxes pushes legitimacy down. The stub `bureaucracy_cost` becomes the actual coin or time spent to keep a module effective.

## Spending and meters

- Infrastructure is the first real spend. Nation posts buys or runs a `Produce`/`Services` module from treasury. Public services use the same path later.
- Education (skill growth) is deferred.
- Military is a meter the government fills by hiring/drafting time and buying supplies. Higher meter improves outcomes in abstracted wars (rest of the world is a black box).

## Policy modules

Finish `Ban` (matching refuses the good; enforcement cost scales with legitimacy). Stub the rest, then fill them in.

- `Subsidy` — per-unit bonus to sellers or buyers of a good/category, paid from treasury.
- `PriceControl` / `Mandate` — force a max/min price or minimum production; non-compliance costs legitimacy or a fine.
- `Welfare` — poor gifts or festival-style payouts funded by tax revenue.
- `Conscription` — take time from pops at a legitimacy cost.
- `Charter` — lets a firm issue more shares than `SHARES_PER_FIRM`.
- `Monopoly Charter` — exclusive right to produce or sell a good or category. High legitimacy or authority cost.

Adding or removing modules costs legitimacy (or later culture points) proportional to how against-interest the change is.

## Legitimacy and authority

Meters the government uses, not player resources.

- Legitimacy: soft compliance. Raised by desire satisfaction (especially common needs), homogeneity, responsiveness, festivals, and public goods. Lowered by high taxes, bans, unmet needs, and overspending. High legitimacy improves tax compliance and lowers the cost of policy changes. Low legitimacy raises dodge and unrest.
- Authority: hard compliance. Produced by military/police/enforcement modules and manufactured consent. High authority suppresses unrest and improves collection/enforcement.

Because the government is an NPC, these meters drive its own reactions: raise taxes when treasury is low, suppress threatening institutions, grant charters to useful or well-connected firms, enter crisis when debt or legitimacy collapses.

## Debt

The government can cover shortfalls by printing (new coin into its treasury, or a credit good it issues). Available immediately or gated by tech. It effectively borrows; it sets an interest rate (or the market sets it later).

Crisis thresholds:

- Debt > GDP → budgetary crisis (higher dodge, legitimacy pressure, possible forced cuts).
- Interest payments > tax revenue → budgetary crisis.
- Both → default (debt wipe or restructuring, legitimacy crash, institution fallout).

Central bank comes later. The printer and the two thresholds are enough for the first pass.

## Player interaction hooks

- Help: pay extra taxes, supply infrastructure, support a loyal institution → favors, charters, protection, higher legitimacy that keeps the market stable.
- Challenge or capture: bribes, monopoly charters used against rivals, funding an independent institution, pushing toward default → personal advantage at the risk of nationalization, higher taxes on the player, or a crisis that hurts everyone.

## Suggested order of work

1. Category-based sales tax and finish `Ban` (enforcement scales with legitimacy).
2. Simple legitimacy float on `Nation` that drifts toward a target based on average common-desire satisfaction and tax burden; use it to scale collection fraction.
3. Infrastructure spend (nation posts buys or runs a Produce module from treasury).
4. Wealth or income tax with a floor, plus poll tax.
5. Charter and Monopoly Charter modules.
6. Debt printer, interest, and the two crisis thresholds.
7. Independent vs integrated institution flag and basic targeting.
8. Military meter (hire time + buy supplies).

Bureaucracy cost, full authority production, central bank, tariffs, and land taxes stay later.

## Later hooks

- **Forced sales.** The government can compel a sale. Examples: forcibly buying a firm off its current owners, or forcing a speculator to sell hoarded goods into the market. Not for the first cut; record so it is not lost.
