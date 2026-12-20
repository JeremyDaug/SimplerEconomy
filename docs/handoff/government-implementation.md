# Government and institutions — implementation handoff

What landed on `docs/government-plan` for the government and institution work. The design plan is `docs/handoff/government.md`. This is the built surface.

## Where it lives

- `Nation`, `Military`, `NationDay` — `src/game/nation.rs`
- `Module` — `src/game/module.rs`
- `Institution`, `InstitutionData`, `InstitutionDay` — `src/game/institution.rs`
- `PopRole` — `src/game/pop/mod.rs`
- Day wiring — `PlayState::government_day` in `src/playstate/mod.rs`
- Early buys — `Market::market_day` calls `Nation::early_market_day`, `buy_admin_goods`, `buy_military_goods`
- Visualizer — Institutions and Government windows in `examples/visualizer/main.rs`

## Revenue

Tax bag pattern: fill on the seller, collect into the nation, partial is the dodge.

- Sales tax — `GoodTarget` (OR of goods/categories, optional AND). Percent or flat.
- Poll tax — `HouseholdTarget` (household, cohort, sex, combinations).
- Baby tax — live births that survived.
- Wealth tax — percent of property value above a floor. `GoodTarget` restricts which goods count.
- Income tax — rate × `pop.records.owner_pay` (wages + dividends).
- VAT — rate × (output_value − input_cost) on firms, scaled by runs.

`Nation::bureaucracy_needs` is 1 per 100 households base. Tax complexity multiplies bureaucracy (Poll/Baby 0.5, Sales 1.0, Income 1.2, Wealth 1.5, VAT 2.0). Enforcement scales up as legitimacy falls (1× at full, 3× at zero).

## Spending

- Public provision — early buy and resell, or an owned firm. Target units, pricing mode (competitive, margin, fixed, free). Owned firm gets a production line. Losses transfer to the nation.
- Admin goods — nation buys bureaucracy (111) and enforcement (112) up to the need. Pays from treasury or prints debt.
- Military goods — buys blades (force), armor, and supplies up to one per soldier.

## Meters

- Legitimacy — defaults 0.5, drifts 10% toward a mood target (content ≈ 0.75, happy → 1.0, angry → 0.25). `legitimacy_push` adds for one day.
- Authority — defaults 0.5, drifts toward surplus enforcement (capacity 1 per 100 households vs need + temporary pressure). At exactly 1 per 100 with no extra cost, target is 1.0. `authority_push` and `enforcement_pressure` for temporary hits.

## Debt and crises

- Interest is 5% per 50 days, daily. `print_debt` covers shortfalls.
- `debt > GDP` → `debt_crisis`. Interest due > tax revenue → `interest_crisis`.
- One flag: rate steps up 10% (cap 4× base), small legitimacy/authority push down.
- Both: default. Debt halved, rate resets, larger pushes.

## Institutions

- Mutual links: `Institution.nation_id`, `Nation.institutions`, `join_institution` / `leave_institution`.
- Joined church sets `government_pull`; conversion draw triples that religion's attraction (charity already doubles).
- Power and information flow between them is not built.

## Roles

`PopRole`: None, Soldier, Conscript, GovernmentAgent, Politico, Owner.

- Soldier / Conscript — only produce enforcement (112). Soldier is paid; conscript gets basics from supplies.
- GovernmentAgent — paid a clerk wage, restricted to clerical work (110).
- Politico — 2% cut of the day's tax collection, small legitimacy push.
- Owner — marker. Firm personality drifts 10% per day toward the share-weighted owner average. Weight is non-linear: 20% share → 2×, above 50% → 10×.

## Military

`Military` is an absolute size meter (hired + drafted), not a percent. Manpower defaults to adult males. Force and armor are rolling averages (10%/day) toward a stabilized target: manpower is the baseline (1 force and 1 armor per man), and each man with one blade (17) or one armor (116) counts 2.0x for that stat (`1.0 + rating`, rating 1.0); spares beyond one per man add nothing. Buying gear never adds rating directly, and with no men force, armor, and both powers are exactly 0. Offensive and defensive power are size × rating-per-man × efficiency. Training and morale fields exist and are not applied. Drafting flag is set by `draft`.

## Charters

`Charter` and `MonopolyCharter` gate sell offers, founding, and pop crafting through `Nation::may_sell`.

## Goods added

- 110 clerical_work, 111 bureaucracy, 112 enforcement, 113 paper, 114 craftsmanship, 116 armor, 117 military_supplies.
- Processes: make clerical_work, make bureaucracy (clerical + paper, tools as capital), make enforcement, make paper (craftsmanship + wood), make paper industrial, make craftsmanship.

## Visualizer

Institutions button opens a list. Clicking an institution opens a details window: kind, religion, tithe, charity/services, processes, modules, property, last-day activity (income, expenses, services, research, priests), and a 50-day budget chart.

Government button opens a window per nation: legitimacy and authority with drift targets, bureaucracy/enforcement held vs need, black market share, debt and crisis flags, ruler and share, interest rate, military size/force/armor/power/drafting/training/morale, budget breakdown with a 50-day chart, modules, property, joined institutions.

## Not built

- Black-market sales path (flag only).
- Institution power/information flow.
- Training and morale affecting military power.
- Soldier pop creation and the pay-vs-basics split beyond the role marker.
- Crisis behavior beyond the rate step and debt haircut.
- UI controls (these windows are readouts).
