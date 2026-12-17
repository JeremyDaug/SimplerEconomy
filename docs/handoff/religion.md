# Religion and institutions

Religion, the placeholder for holding none, conversion and falling away, and the church, the first institution. Taboos, restrictions, swaps, priest styles, the church buying goods to expand, festival goods, the legal system, and the research club are not built.

## Where it lives

`Religion` (`src/game/religion.rs`) is cribbed from `Culture`: an id, a name, demographic desires keyed by id, an `attraction`, and the ids of the institutions tied to it. `Factuals::religions` holds every religion. `InstitutionData` (`src/game/institution.rs`) is an institution's fixed definition, on `Factuals::institutions`. `Institution` is its live state, the goods and coin it holds and its last day, on `Actors::institutions`. `Actor::Institution` names one.

World data is `religions.toml` in a world folder, read when present, see `docs/handoff/loaders.md`. `data/world` has none, so religion is off in the default world. `data/samples/religions.toml` is a working sample: copy it to `data/world/religions.toml` to turn it on. Goods 108 (charity) and 109 (religious services) are in `data/world/goods.toml`. Both are untradeable and gone by night.

## Belief

A pop's religion is `DemoRow::religion`. Id 0, `NO_RELIGION`, is holding none, and every pop starts there. `Pop::set_religion` moves a pop: the old religion's desires go, and the new religion's desires are created at the end of their tiers, scaled to the pop. `Factuals::source_demo_desire` reads religion desires, so amounts follow the pop's size the way species and culture desires do.

The religion stored under id 0 is the placeholder. It may hold no desires and no institutions. Its attraction is how strongly holding none competes with the real religions.

`PlayState::drift_religions` runs after the demographic changes each day, and only when the placeholder and at least one real religion are stored. Each listed pop, in id order, reconsiders with chance `religion.reconsider_chance` (config, default 0.01). One that reconsiders draws a religion with odds in proportion to each religion's attraction, its own and the placeholder's included (`pick_religion`). A pop that received the church's poor gift yesterday counts that church's religion at double attraction for the draw (`Pop::charity_pull`). The mark is cleared on the draw, so the pull lasts one reconsider. Drawing a real religion converts it. Drawing the placeholder is falling away. The draws use one `StdRng` seeded from `Market::day_seed ^ RELIGION_SALT`.

A whole pop changes at once. Pops that merge or move households need the same religion, see `PlayState::migrate` and `matching_pop`. A pop pruned under one household still merges into the most similar pop by species and culture, `merge_target`, and its households take that pop's religion.

## The church

`Institution::run_day` runs after production and before research conversion each day, from `PlayState::institutions_day`. Only pops listed on the market take part, in id order. Coin is the market's principal currency.

1. Tithe. Each believer pays `tithe_rate` (default 0.1) of the coin it holds, savings included. There is no threshold, so a poor believer pays too. Each believer is tithed with the `tithe` helper. Both sides are any `CoinHolder` (pop, firm, institution, or nation). The many side is a map of one kind; filter and amount see the concrete actor. A firm or nation can be taxed later with the same `tithe` helper or by passing its map to `move_coin`.
2. Charity. A believer with more than `charity_wealth_per_household` coin per household buys charity at `charity_price`, up to one level of its charity desires less the charity it already holds, paid only from coin above that line. The sale goes through `sell`: coin moves buyer to church, and the church creates the charity for the buyer.
3. Priests. The church needs `services_per_household` services per believer household, plus `bureaucracy_time_per_household` per believer household. The services rate comes from an allowed `Institution` process that outputs the services good, when one is named; otherwise `services_per_time`. It hires that time from believers' unreserved time, each giving the same share of its spare time, at the market price of time, as far as its coin pays.
4. Services. The services share of the hired time makes services, given free (`services_price` 0, fixed on the institution) to every listed pop by households. Believers want them. The process is special: only an institution that lists it may run it.
5. Research. The hired time makes research through `research::from_time` at `research_per_time` (default 0.05) a unit, recorded on `InstitutionDay::research`. `PlayState::institutions_day` puts it on the market's shared tech (`Market::tech`) as unfocused experience, see `TechTree::learn_unfocused`. The targets are every tech the market does not know whose learn speed is above 0, across categories. Each target draws a weight in id order, the amount is split by those weights, and each target keeps its share times its learn speed, as pop craft experience teaches the market in `TechTree::learn`. There is no log2 and no firm is needed. Each unlock is pushed onto `Market::tech_unlocks` with no firm and not by spread. The splits draw from one `StdRng` seeded from `Market::day_seed ^ CHURCH_RESEARCH_SALT`. No research good is made or handed to a firm. `research_good` is not read by the church's day.
6. The poor. Listed pops under `POOR_LINE` (2) coin per household are drawn at random from `market.day_seed`. Each gets `poor_gift_per_household` per household, from at most `poor_share` of the church's coin. A gift that does not fit is skipped. Recipients get the double attraction pull.
7. Festival. Once the church holds 10 coin per recipient household above `festival_reserve_per_household` times believer households, it pays 10 per household to every listed pop and keeps the reserve. It is a `move_coin` call with a reserve floor and all-or-nothing.

Produce, services, and research are pluggable modules (`Module`) an institution carries. Produce makes any good: no price is free, a number is a static price, a table is an amount times a unit (`days_needs` is one day's basic needs). The final price is amount times the unit. Services attaches an Institution process; each output may carry a price the same way. A host with no module of a kind falls back to the flat fields. The same modules can be plugged into a government later.

What is left stays with the church as its reserve.

## Coin

The church never makes or destroys coin. The tithe, charity, wages, gifts, and festival each move coin between it and a pop, and `PlayState::institutions_day` adds them to the day's transfers. `PlayState::coin_holdings` counts institutions after pops and firms, so the ledger balances with a church. Church coin does not decay.
