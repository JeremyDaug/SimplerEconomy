# Loaders

How world data enters the library. The files are `data/world/goods.toml`, `data/world/processes.toml`, `data/world/techs.toml`, and `data/world/config.toml`. A world folder may also hold `religions.toml`.

## Goods

`Good::load_from_path` and `Good::load_from_toml` live in `src/game/good.rs`.

The document's `goods` array is read. Other tables are ignored. Each row deserializes as a `Good`. A missing `decay_rate` is 1.0. Tags use the `GoodTag` names (`restricted`, `immobile`, `exposure`, `untradeable`, `skill`, `industrial`, `money`, `transport`). A token names the good it stands for (`{ token = 1 }`). A credit names the actor who issues it (`{ credit = { institution = 2 } }`, and the same shape for `pop`, `firm`, and `nation`).

The result is a `HashMap` keyed by id. A repeated id is `GoodLoadError::Duplicate`.

## Actors

`Actor::load_from_path` and `Actor::load_from_toml` live in `src/game/actor.rs`.

The document is one actor. The key is `pop`, `firm`, `institution`, or `nation`, and the value is the id. It does not build a pop, firm, institution, or nation. A credit tag on a good uses that same table.

## Processes

`Process::load_from_path` and `Process::load_from_toml` live in `src/game/process.rs`.

The document's `processes` array is read. Other tables are ignored. The caller passes the goods already loaded, keyed by id.

An empty goods map does not check good ids, so a process document can load on its own. A non-empty map rejects a good id that is not in it.

Complexity defaults to 1.0. Complexity and every input and output amount must be finite and greater than 0. A process may name each good once as an input. `tags` are `ProcessTag` names, such as `labor` and `industrial`. An omitted list is empty. A `subsistence` tag makes the process a subsistence option (`Process::is_subsistence`). Its time is in household-days, and it must have a required time input and no `labor` or `industrial` tag.

Input `type` is `destroyed` (the default), `consumed`, `capital`, or `factor`. `optional = true`, or any `optional_effects` entry, makes the input optional. Those effects are `throughput`, `input`, `output`, `extra_output`, and `birth_rate`.

An input names one `good`, or a `bucket` list of goods that all serve the slot, such as `{ bucket = [9, 12, 16], amount = 1.0, type = "capital" }` for wood, iron or bronze tools. Not both. A bucket may list `efficiency`, one value per member, each finite and above 0: it scales the slot's own effects for the runs a member serves, so `{ output = 0.5 }` at efficiency 1.5 adds 0.75, and a slot with no effects ignores it. Buyers rank members by cost per unit of benefit, see `docs/handoff/tech.md`. An omitted list is 1 for every member. A list on a one-good input, or of the wrong length, is `Invalid`. The first member is the slot's current good until `Factuals::pick_bucket_goods` moves it. A member counts as an input good, so no two slots share one, and time may not be in a bucket. Which input types may be buckets is the `[process]` config (`ProcessConfig`): capital and factor by default, not destroyed or consumed. `Factuals::check_buckets` holds loaded processes to it after the config loads. Destroyed and consumed buckets are not supported yet: setting `bucket_destroyed` or `bucket_consumed` to true is not rejected, but firm line sharing (`shared_share`, `shared_needs`), `own_supply` and `iteration_margin` read only a slot's current good, so a spent bucket would be counted wrongly. Leave them off until that is built.

Process `effects` are `development`, `unity`, `faith`, `authority`, `legitimacy`, and `birth_rate`. `MortalityRate` exists on `ProcessEffect` and is not a world-data key.

`categories` are string industry tags, such as `"smithing"` or `"tools"`. An omitted list is empty. Each is trimmed, and a blank or repeated tag is `Invalid`. A run gives tech experience toward the techs that share one, see Techs below. `ProcessTag` stays the fixed kind of process. `tech_source` names the tech that locks the process. 0, the default, is none.

Errors are `ProcessLoadError`: duplicate process id, duplicate input good, or `Invalid` with the reason.

## Techs

`Technology::load_from_path` and `Technology::load_from_toml` live in `src/game/tech.rs`. `TechTree` lives in `src/game/techtree.rs`.

The document's `techs` array is read. Other tables are ignored. A row has `id`, `name`, `description`, `categories` (string tags, several allowed), `cost` (the experience needed), `parents`, `start`, `processes`, `goods`, and `desire_changes`. Id 0 is none and is rejected, and so is a repeated id. A blank category, or a repeat in any list, is rejected. A `start` tech is known everywhere from day 1 and may cost 0. Any other tech needs a finite cost above 0. Each desire change is a table tagged by `change`: `add_desire` (`goods` as `{ good, efficiency = 1.0, type = "use" }` tables, `amount` default 1 and at least 1, `tier` default 2 and at most 2, `scalar` default `"household"`, `decay` default 1 and from 0 to 1, no repeated good), `add_good` (`to`, and `good` as one such table, not `to` itself), `remove_good` (`good`), `remove_desire` (`with`), and `lower_desire` (`with`). An efficiency must be finite and above 0. An unknown change or key does not parse. See `docs/handoff/tech.md`.

`TechTree::link` then checks the tree against the goods and processes loaded. Parents must be other techs and may not loop. It builds each tech's `children` and `tier`. A process a tech lists takes that tech as its `tech_source`, and a process may name its tech with `tech_source` itself, as the firm tester's steel firms do. A process locked behind two techs is rejected, and so is a `tech_source` that names no tech once the tree has one. Each good a desire change names must be loaded. Each good a tech lists must be loaded, locked by that tech alone, and made by one of that tech's processes. A process open from the start may not make a locked good or take one as a single-good input. A bucket may list a locked good: buyers skip it until it opens.

Errors are `TechLoadError`, which converts into `FactualsLoadError::DuplicateTech` or `InvalidTech`.

## Factuals

`Factuals::load_from_path` accepts a file or a directory.

A directory reads `goods.toml` (required), then `processes.toml` when present, then `techs.toml` when present, then `config.toml` when present, then `religions.toml` when present. Goods, processes, and techs go through the loaders above, and `Factuals::link_techs` links the tree. Config goes through `GameConfig::load_from_path` and replaces `Factuals.config`. Religions go through the loader in Religions below.

A file is one TOML document. `Factuals::load_from_toml` reads the goods array, then the processes array, then the techs array, from that document. Processes are checked against the goods already stored plus the goods in the document. A duplicate against either map already stored is `FactualsLoadError::DuplicateGood` or `DuplicateProcess`. The goods and process errors convert into `FactualsLoadError`.

A scenario that adds processes after the world loads calls `Factuals::link_techs` again, as the testers' `load_processes` do.

Species and cultures are not read. Those maps stay empty. There is no stratum map.

## Religions

`ReligionSet::load_from_path` and `ReligionSet::load_from_toml` live in `src/game/religion.rs`.

The document's `religions` and `institutions` arrays are read. A religion row has `id`, `name`, `attraction` (default 1, finite and at least 0), and `desires`. A desire is `{ id, good, amount = 1.0, tier }`: one good, consumed at efficiency 1, amount at least 1, tier 0, 1, or 2. Religion id 0 is the placeholder for holding none and may have no desires. An institution row is an `InstitutionData`: `id`, `name`, `kind` (`church`, the default), `religion`, and the church's numbers, each with a default. Its religion must be in the same file and may not be the placeholder, and the institution is listed on that religion. A repeated religion or institution id is rejected.

`Factuals::insert_religions` then checks that every good a religion desire or an institution names is loaded. Errors become `FactualsLoadError::InvalidReligion`. See `docs/handoff/religion.md`.

## Config

`GameConfig::load_from_path` and `GameConfig::load_from_toml` live in `src/game/config.rs`.

Missing keys keep `Default`. `pop` has `childhood_years`, `adulthood_years`, `child_sex_ratio`, `partnership_trend`, `turn_length` (default 1, at least 1), `subsistence_trade_days` (default 5, the trade days before subsistence values a good at its market price), `coin_hunger` (default 0.5, from 0 to 1, how far a pop short of its savings turns from making goods above the basic tier for itself toward earning coin), and `desire_share_minimum_divisor` (default 2, either 0 or at least 1). `market` has `amv_epsilon`, `salability_default`, `price_gain` (default 0.10, above 0), and `price_cap` (default 0.20, above 0 and at most 1). `labor` has `time_per_labor`, default 16, and it must be above 0. `tech` has `spread_days`, default 1000, finite and above 0: the days a tech one firm knows takes to reach its market, and `pop_experience_rate`, default 0.001, finite and at least 0: the experience one pop craft run gives its market, where a firm run gives its firm 1. The other sections have no keys. `validate` checks those bounds. The world file leaves the keys commented, so a load keeps the defaults.
