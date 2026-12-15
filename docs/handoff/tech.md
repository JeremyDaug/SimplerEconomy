# Technology

The first technology version: tech data, categories, locks and unlocks, new goods and processes, and learning by experience. Desire changes, share increases, direct research, and secondary industries are not built.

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

A locked good is made only by locked processes, which the loader checks. A tool bucket may list a locked good. `Factuals::pick_bucket_goods` never picks a member the market has not opened and never gives it a share of the slot's demand. No desire asks for a locked good.

## Learning by experience

`PlayState::learn_by_experience` runs after production each day.

- Each completed run is 1 experience.
- A run teaches a target: a tech the holder does not know, that shares a category with the process (exact string match), and that has no parents or at least one known parent. A firm counts its own tech and its market's.
- The holder cannot pick. The targets draw a weight each, in tech id order, and the runs split by those weights. Each target keeps its share times `known parents / all parents` (1 with no parents).
- At `cost` the holder unlocks the tech and its experience is cleared.
- Pops' craft runs (`Process::is_craft`) are pooled per process and teach the market. Labor runs teach nothing; the firm that runs the labor's line learns.
- Each firm learns from its own lines' completed runs, and drops experience toward techs the market already knows.

Order: the pops' pool first in process id order, then firms in ascending id order, each firm's processes in id order. All splits draw from one `StdRng` seeded from `Market::day_seed ^ TECH_SALT`, so a seed gives the same splits. The day's shared `Market::day_rng` is not used, because planning draws from it during the parallel production step.

## Spread

`PlayState::spread_tech` runs after learning. For each tech the market does not know, every live listed firm that knows it adds `1 / tech.spread_days` (config, default 1000) of progress a day. At 1 the market knows it. One holder takes 1000 days, two take 500. A tech whose holders all die keeps its progress. Purposeful release and government effects are not built.

Every unlock, by a firm, by the market from pops, or by spread, is pushed onto `Market::tech_unlocks`.

## Content

| Tech | id | Categories | Cost | Parents | Unlocks |
|---|---|---|---|---|---|
| ironworking | 1 | metallurgy, smithing | start | none | iron (11), iron tools (12), blades (17) and their crafts |
| steelmaking | 2 | metallurgy | 100000 | 1 | steel (101); make steel (101), make steel with charcoal (106), steelworks (111), charcoal steelworks (112) |
| steel toolmaking | 3 | smithing, tools | 80000 | 2 | steel tools (102); make steel_tools (102), steel tool forge (113) |
| fine steelwork | 4 | smithing | 60000 | 2 | cutlery (104), steel cookware (105); make cutlery (104), make steel_cookware (105), cutler (114) |
| machining | 5 | tools, machinery | 150000 | 3, 4 | machine tools (103); make machine_tools (103), machine shop (115) |

Processes 101 to 106 are world crafts. Processes 111 to 115 are firm tester industrial processes that name their tech with `tech_source`. Steel tools (102) and machine tools (103) join every wood, iron, and bronze tool bucket. A bucket slot gives every member the same effect, so the better tier is in wear: steel tools wear 3% a day of use and machine tools 2%, against iron's 4%. The machine shop's tool slot takes only steel or machine tools.

Every process in the world and firm tester data carries `categories`, except subsistence, time, land use, rent land, and labor.
