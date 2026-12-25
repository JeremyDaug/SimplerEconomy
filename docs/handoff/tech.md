# Technology

Technology: tech data, categories, locks and unlocks, new goods and processes, learning by experience, research, desire changes, and tool efficiency. Share increases, buying a tech from another firm, reverse engineering, a research discount for a tech already known, and secondary industries are not built.

## Where tech lives

`Technology` (`src/game/tech.rs`) is one node. `TechTree` (`src/game/techtree.rs`) holds every tech on `Factuals::tech_tree`, loaded from `data/world/techs.toml`, see `docs/handoff/loaders.md`.

What a holder knows is a `TechState`: the techs it unlocked and its experience toward the rest. The market holds one, `Market::tech`, that everyone in it uses. Each firm holds one, `Firm::tech`, on top of the market's. Pops hold none. A `start` tech is known to everyone from day 1.

## Locks

A process is locked behind its `tech_source`. A good is locked behind the tech that lists it. `TechTree::is_process_open` and `is_good_open` answer for a list of holders: a firm passes its own state and its market's, and a pop passes its market's.

A locked process is kept out at each place it could start:

- Running: `Firm::produce` skips a line neither the firm nor its market has opened. `Pop::produce_in` skips a line the market has not opened. `PlayState::production` calls both with the market.
- Founding: `PlayState::found_once` takes only processes the market has opened, since a new firm knows nothing of its own.
- Adding lines: `line_candidates_worked` takes only processes the firm or its market has opened.
- Pops taking up a craft or labor: `Pop::labor_to_split_for` takes only processes the market has opened.

A locked good is made only by locked processes, which the loader checks. A tool bucket may list a locked good. `Factuals::pick_bucket_goods` never picks a member the market has not opened and never gives it a share of the slot's demand. Base desires never ask for a locked good. A tech's desire changes can add one, see [Desire changes](#desire-changes), and they are made as soon as the market or any of its firms holds the tech, so pops can ask for a good before the market has opened it.

## Learning by experience

`PlayState::learn_by_experience` runs after production each day.

- Each completed run is 1 experience.
- A run teaches a target: a tech the holder does not know, that shares a category with the process (exact string match), and that has no parents or at least one known parent. A firm counts its own tech and its market's.
- The holder cannot pick. The targets draw a weight each, in tech id order, and the runs split by those weights. Each target keeps its share times `known parents / all parents` (1 with no parents).
- At `cost` the holder unlocks the tech and its experience is cleared.
- Pops' craft runs (`Process::is_craft`) are pooled per process and teach the market, each run worth `tech.pop_experience_rate` (config, default 0.001) experience against a firm run's 1. Pops pool over the whole market, so the rate keeps them a slow background and firms unlock first. Labor runs teach nothing; the firm that runs the labor's line learns.
- Each firm learns from its own lines' completed runs, and drops experience toward techs the market already knows.

Order: the pops' pool first in process id order, then firms in ascending id order, each firm's processes in id order. All splits draw from one `StdRng` seeded from `Market::day_seed ^ TECH_SALT`, so a seed gives the same splits. The day's shared `Market::day_rng` is not used, because planning draws from it during the parallel production step.

## Research

Research is a purchased labor. Pops make it, firms buy it, and a firm turns what it bought into focused experience toward the tech it chose. Experience from runs stays as it is, so research is on top of it.

### The research good

A research good is any good tagged `research` (`GoodTag::Research`). `Factuals::research_goods` lists them all in id order, and `Factuals::research_good` gives the lowest id. In the world the only one is good 107.

A research good's `categories` (`Good::categories`, loaded from goods TOML, the same string tags techs use) say which techs it teaches. A research good with no categories is general research and works toward any tech. Good 107 has none, so it is general. A research good with categories is specialized and counts toward a tech only when the two share a category, see `Good::research_suits` and `Factuals::research_suits`. Like labor, research goods have no mass and decay at 1.0, so research nobody buys is gone by night.

Pops make it by the labor process "do research" (process 107, tagged `labor`): 4 time makes 1 research. It takes no skill and has no category, so its runs teach no tech. Pops do no research themselves. They take the labor up the way they take up any labor, see `Pop::labor_to_split_for` and `PlayState::split_for_labor`: when its pay a time beats what the households earn where they are, and research has traded, or stayed short, long enough. Firm demand is what makes it short. A firm's bid for research counts as sought on the market, and sought over offered builds its shortage pressure, so households split off to work it once firms ask for it. With no firm demand nobody makes it. The price opens at the labor's cost plus the market margin, like any good with a method.

### Buying research

`Firm::research_budget` is the coin a day a firm spends on research. It is a standing amount, held from day to day.

- A firm starts with none.
- Only a research goal grows it, see [Research goal](#research-goal). Each pick adds `RESEARCH_GOAL_SHARE` (0.2) of `Firm::profit_surplus`, which is `Firm::profit_avg` held at 0 or more. The budget stays when the goal ends.
- On market day, after the inputs its runs spend and before its buffer, a firm buys research up to its budget, see `buy_research` in `src/game/pop.rs`. It may buy general research, and specialized research that shares a category with at least one of its current targets. It does not buy specialized research that matches none of them.
- The budget is one budget, in coin. The research the firm already holds, each research good at its market price, comes off it first. The goods it may buy go in ascending id order, and each takes as much of the coin left as it can: the coin left over its market price, rounded down to whole units. What it buys comes off the coin left, so the firm never spends past the budget in total, whichever goods are for sale. With one research good this is the budget over the price, less what it holds. It buys at the market price from any seller and never through its deal bid, so it pays no more than the normal price. A day its purse cannot pay it all, it buys less and the budget stays.
- A firm with nothing left to research buys none.
- Research is a running cost. What a firm turns into experience goes on `FirmBudget::research` at the market price. That figure comes off the day's profit in `Firm::note_base_profit`, so it lowers `profit_avg`, and it is part of the day's cost in `Firm::record_cost`. It is not in the margin that sets the owner wage.
- `Firm::hold_research_budget` runs each planning day. It shrinks the budget only when the firm cannot carry it. A starving firm halves it each day it starves. A firm whose `profit_avg` is under 0 cuts it by that loss, to at least 0. Any other firm keeps it as it is.

### Targets

The firm's industry is every category on the processes of its lines. `Firm::research_targets` takes the first `Firm::research_focus` techs of `TechTree::research_targets`: techs neither the firm nor its market knows, that share a category with the industry, and whose learn speed is above 0, lowest `Technology::tier` first and the lowest id on a tie. Tech the market knows counts as known to the firm. A tech with no known parent is passed over, since research toward it would be lost. `research_focus` is 1, so a firm aims at one tech. With more, the research is split equally.

### Turning research into experience

`PlayState::convert_research` runs after production and before learning by experience, so the experience counts the same day, before the research rots at night. For each live listed firm in ascending id order, each research good it holds, in id order, leaves its stock when it suits at least one of its targets:

- A day's research is worth `log2(1 + units)` experience, see `research_experience`. It grows without end, but each doubling adds only one more unit. The units are every research good converted that day together, and each good takes its share of the experience by its units. One good alone is worth `log2(1 + units)`, and splitting one amount over several goods is worth the same as buying it as one good, never more.
- General research is split equally over the targets. Specialized research is split equally over the targets that share a category with it. Each good's units go on `FirmBudget::research` at that good's market price.
- Specialized research that shares a category with none of the targets stays held, and it rots.
- Each target keeps its share times its learn speed, `known parents / all parents` (1 with no parents), counting the firm's tech and its market's.
- At `cost` the firm unlocks the tech, its experience is cleared, and the unlock is pushed onto `Market::tech_unlocks`.

A firm with no target keeps its research, and it rots.

### Research goal

`FirmGoal::Research` (step kind 10) grows the research budget once when it is picked, see `Firm::start_goal`, and is met at once. In `firm_step_weights` it has no floor of 1, unlike every other goal. Its weight is

`0.25 * max(aggression, 0) + 1.0 * max(novelty, 0)`

(`RESEARCH_LEAN_AGGRESSION` and `RESEARCH_LEAN_NOVELTY`). A passive, hidebound firm never picks it, and for a keen firm it stays rare beside the floored goals. The repeat penalty divides it like any other goal. `Firm::review_plan` sets it to 0 with no market, no target, or no profit surplus. Settling firms and the draw after a finished save leave it out, as they leave out every goal but their own lists.

## Spread

`PlayState::spread_tech` runs after learning. For each tech the market does not know, every live listed firm that knows it adds `1 / tech.spread_days` (config, default 1000) of progress a day. At 1 the market knows it. One holder takes 1000 days, two take 500. A tech whose holders all die keeps its progress. Purposeful release and government effects are not built.

Every unlock, by a firm, by the market from pops, or by spread, is pushed onto `Market::tech_unlocks`.

## Desire changes

A tech's `desire_changes` (`DesireChange` in `src/game/tech.rs`) change what pops want. `PlayState::apply_tech_desires` runs after spread each day. A tech the market or any of its firms holds, start techs included, makes its changes once, and is recorded in `Market::desire_techs`. Techs that reach this the same day go in id order.

`Factuals::apply_desire_changes` (`src/game/tech_desire.rs`) makes the changes to the demographic desires of every species, then every culture, each in id order. A good names a desire by being in its bucket.

- `add_desire`: a new desire, luxury by default, for every culture, or every species when no culture is loaded. It goes last in its tier. A demographic that already holds a desire with any of its goods merges into that desire instead.
- `add_good`: puts a good in every desire that holds `to`.
- `remove_good`: takes a good out of every desire. A desire left with no good is removed.
- `remove_desire`: removes every desire that holds `with`.
- `lower_desire`: moves every luxury desire that holds `with` to common.

Changes never stack. A good added to a desire that holds it keeps the larger efficiency, so 2 then 1 stays 2. A merged desire keeps the larger amount. A second removal finds nothing to remove.

`Factuals::apply_desire_changes` returns `DesireEdits`: the demographic desires added, changed, and removed. `Pop::apply_desire_edits` brings each pop in line. Removed desires go. A changed desire takes its new goods and tier and keeps its satisfaction, moving to the end of a new tier. An added desire from the pop's species or culture is created at the end of its tier. Amounts are then rescaled by `Pop::apply_demographic_changes`, which the daily sync also runs. Changes are made to world-wide demographic desires, so with more than one market the first market to hold a tech changes desires everywhere.

## Tool efficiency

A bucket input may list `efficiency`, one value per member (`ProcessInput::efficiency`). An omitted list is 1 for every member. Efficiency scales the slot's own effects (`InputEffect::scaled`), never the run's output directly. A 0.2 throughput bonus at efficiency 1.5 is 0.3, and an output bonus of 0.5 at 1.5 is 0.75, so the slot makes the run's output 1.75 times the base rather than 1.5. Extra output, birth rate and mortality effects scale the same way. A slot with no effects ignores efficiency. Every effect slot is optional, so required tool slots, such as most firm industrial tools, run the same on every member.

`Process::do_process_leg` runs an optional bucket slot with effects on one member a leg, its lead member (`ProcessInput::lead_member`): the first member in draw order with units. The leg stops when that member runs out, and `Process::do_process` runs the next member in the next leg. So the slot's throughput and input bonuses, which set the iteration count, use one known efficiency, and mixed members give the same result whatever the iteration count. A bucket factor scales its effects by its lead member's efficiency.

`Factuals::pick_bucket_goods` ranks members by cost per unit of benefit: `unit_cost` (price, times wear for capital) over `ProcessInput::effect_scale`. A member's benefit is the slot's effects times its efficiency, so on a slot with effects the cost is divided by efficiency. A slot with no effects ranks by `unit_cost` alone.

The estimates that price an optional slot's effects scale them by the same efficiency. A run's own member is its lead member. An estimate that knows what is held uses `ProcessInput::lead_by`, the first member in draw order with units, or the slot's current good when none is held: `planned_per_run` and the reserve of a listed optional (`Firm::reserve_inputs`, `Pop::reserve_production`) read the firm's or pop's own stock, the subsistence plan and `best_option_next_hour` read the pop's, and land use reads the firm's. An estimate about one member uses that member: `optional_gain` in the input bid ceiling takes the member being bought, and `optional_keeps_value_by` takes the member named. An estimate with no holdings, such as the buy checks and `baseline_of` in `auction_note`, uses the current good. A one-good slot, efficiency 1, and a slot with no effects are unchanged.

## Content

| Tech | id | Categories | Cost | Parents | Unlocks |
|---|---|---|---|---|---|
| ironworking | 1 | metallurgy, smithing | start | none | iron (11), iron tools (12), blades (17) and their crafts |
| steelmaking | 2 | metallurgy | 5000 | 1 | steel (101); make steel (101), make steel with charcoal (106), steelworks (111), charcoal steelworks (112) |
| steel toolmaking | 3 | smithing, tools | 250 | 2 | steel tools (102); make steel_tools (102), steel tool forge (113) |
| fine steelwork | 4 | smithing | 250 | 2 | cutlery (104), steel cookware (105); make cutlery (104), make steel_cookware (105), cutler (114) |
| machining | 5 | tools, machinery | 500 | 3, 4 | machine tools (103); make machine_tools (103), machine shop (115) |

Processes 101 to 106 are world crafts. Processes 111 to 115 are firm tester industrial processes that name their tech with `tech_source`. Steel tools (102) and machine tools (103) join every wood, iron, and bronze tool bucket. Steel tools have efficiency 1.25 and machine tools 1.5, against 1 for wood, iron, and bronze. Steel tools also wear 3% a day of use and machine tools 2%, against iron's 4%. The machine shop's tool slot takes only steel or machine tools.

Steelmaking costs far more than the later techs because the metallurgy firms that teach it run many times a day, and the smithing and tool firms that teach the later techs run few. The costs are set so firms unlock first.

| Tech | Desire changes |
|---|---|
| steelmaking | adds steel to every desire that holds iron (11), the trinkets |
| steel toolmaking | adds steel tools to every desire that holds iron tools (12), at efficiency 1.25 |
| fine steelwork | adds a luxury desire for cutlery (104) and one for steel cookware (105) |
| machining | lowers the cutlery desire to common |

Every process in the world and firm tester data carries `categories`, except subsistence, time, land use, rent land, and labor.

## Feature unlocks

A tech may list `features`: stable snake_case keys that the tech unlocks. A feature listed on no tech is open to all. A feature listed on a start tech is open to all. Otherwise it is open only when a holder knows a tech that lists it, see `TechTree::is_feature_open`.

The root tech (id 100, start) holds the features that are available from day one. Later techs lock the rest.

Share-count boosts use `share_cap:+N` (additive) or `share_cap:*N` / `share_cap:xN` (multiplicative). Typical locked techs use `*10` or `*100`. `TechTree::share_cap` applies additions first then multiplies: `(SHARES_PER_FIRM + sum of +N) * product of *N`. `share_cap_boost` still returns only the additive sum.

New laws, modules, and other gateable rules must declare a feature key and put it on a tech (root for universal, a specific tech otherwise). Code that uses the feature checks `is_feature_open`.


`Module::feature_key` and `DecreeKind::feature_key` name the key each module or decree requires. The root tech currently lists every live one so nothing is locked yet.

## Access rules

`Market::feature_holders` builds the list that `is_feature_open` should see:

- A firm that discovers a tech gets immediate access (its own state is included). The market does not.
- Once the market knows the tech, everyone gets access (the market state is always included).
- A government includes the tech of firms it owns. An institution includes the tech of firms it owns.
- Institutions do not hold their own tech state today (their research goes to the market), so a government counting as having its institutions' tech is covered by the market inclusion until institutions get their own state.
- Knowledge does not flow down. A firm does not inherit from its government or institution unless that body chooses to grant it.

When adding a new gated feature: declare the key, put it on a tech (root if universal, otherwise the unlocking tech), and at every use site call `is_feature_open` with `market.feature_holders(actor, firms)`. Do not leave the feature open by omission.

## Government and future feature keys

Live government features that already exist in code are on the root tech so they stay open:

- `gov:foreign_borrow` — foreign debt draw and repayment
- `gov:print` — `Nation::print_debt` and the capped variant
- `gov:bonds` — domestic bond issuance

Placeholders that are not built yet sit on tech 101 (`future_hooks`), which is not a start tech, so they stay locked until unlocked:

- `gov:fiduciary_media`
- `gov:central_bank`
- `politics:factions`
- `politics:parties`
- `money:legal_tender`
- `gov:conscription`

Move a key onto root (or a real tech) when the feature lands and should be available from the start or at that tech.
