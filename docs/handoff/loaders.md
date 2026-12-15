# Loaders

How world data enters the library. The files are `data/world/goods.toml`, `data/world/processes.toml`, and `data/world/config.toml`.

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

An input names one `good`, or a `bucket` list of goods that all serve the slot, such as `{ bucket = [9, 12, 16], amount = 1.0, type = "capital" }` for wood, iron or bronze tools. Not both. The first member is the slot's current good until `Factuals::pick_bucket_goods` moves it. A member counts as an input good, so no two slots share one, and time may not be in a bucket. Which input types may be buckets is the `[process]` config (`ProcessConfig`): capital and factor by default, not destroyed or consumed. `Factuals::check_buckets` holds loaded processes to it after the config loads. Destroyed and consumed buckets are not supported yet: setting `bucket_destroyed` or `bucket_consumed` to true is not rejected, but firm line sharing (`shared_share`, `shared_needs`), `own_supply` and `iteration_margin` read only a slot's current good, so a spent bucket would be counted wrongly. Leave them off until that is built.

Process `effects` are `development`, `unity`, `faith`, `authority`, `legitimacy`, and `birth_rate`. `MortalityRate` exists on `ProcessEffect` and is not a world-data key.

Errors are `ProcessLoadError`: duplicate process id, duplicate input good, or `Invalid` with the reason.

## Factuals

`Factuals::load_from_path` accepts a file or a directory.

A directory reads `goods.toml` (required), then `processes.toml` when present, then `config.toml` when present. Goods and processes go through the loaders above. Config goes through `GameConfig::load_from_path` and replaces `Factuals.config`.

A file is one TOML document. `Factuals::load_from_toml` reads the goods array, then the processes array, from that document. Processes are checked against the goods already stored plus the goods in the document. A duplicate against either map already stored is `FactualsLoadError::DuplicateGood` or `DuplicateProcess`. The goods and process errors convert into `FactualsLoadError`.

Species and cultures are not read. Those maps stay empty. There is no stratum or religion map.

## Config

`GameConfig::load_from_path` and `GameConfig::load_from_toml` live in `src/game/config.rs`.

Missing keys keep `Default`. `pop` has `childhood_years`, `adulthood_years`, `child_sex_ratio`, `partnership_trend`, `turn_length` (default 1, at least 1), `subsistence_trade_days` (default 5, the trade days before subsistence values a good at its market price), `coin_hunger` (default 0.5, from 0 to 1, how far a pop short of its savings turns from making goods above the basic tier for itself toward earning coin), and `desire_share_minimum_divisor` (default 2, either 0 or at least 1). `market` has `amv_epsilon`, `salability_default`, `price_gain` (default 0.10, above 0), and `price_cap` (default 0.20, above 0 and at most 1). `labor` has `time_per_labor`, default 16, and it must be above 0. The other sections have no keys. `validate` checks those bounds. The world file leaves the keys commented, so a load keeps the defaults.
