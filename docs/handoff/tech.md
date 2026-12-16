# Technology

Technology: tech data, categories, locks and unlocks, new goods and processes, learning by experience, desire changes, and tool efficiency. Share increases, direct research, and secondary industries are not built.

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
