# Auction handoff (DELETE BEFORE PR)

Branch: `v1/auctioned-goods`

## Done
- Land (id 47) tagged Auctioned + Restricted + Immobile in `data/world/goods.toml`.
- `src/game/auction.rs`: highest-bid walk, trade at the bid, quiet-day follow (25%), dual asks.
- Capitalized valuation: daily stream × 30 days, shaded 70/30 toward market price. Daily stream is the land-use good's price when present, else notional 0.1.
- Want-to-sell: unreasonable ask always; reasonable ask only when coin < 0.5× value.
- Real transfer: 1 unit of the good and the bid price move via `property` (principal).
- Planning seam: `AuctionIntent` + `run_auctions_with`. `market_day` builds `default_intents` and uses them.
- File splits: `market_ownership.rs`, `market_prices.rs`, `market_tests.rs`, `market_day.rs`. `market.rs` ~2164 lines.
- Focused tests in `auction.rs` (quiet follow, thin/flush ask gate). All pass.
- Compile fixes for the splits are on the branch (`2048aa1` and later).

## Not done / known gaps
- Owning auctioned land does not produce land-use. No process or planning step connects them. The open-market land-use good (subsistence rent) and the auctioned land good are separate.
- Diagnostic test `landowners_produce_and_sell_land_use` (in `auction.rs`) forced a 1:1 production outside normal flow. Result: auction cleared (buyers bought land, price 3→~23), land-use stock never sold. Buyers had no desire/plan for land-use.
- Valuation still uses a flat horizon and shade. No per-actor private stream.
- Coin movement uses `property` quantity only (`savings` is private).
- Old price-movement tests (~71) still fail; they expect the pre-bid/ask gap step. Pre-existing on `EconCiv-V1-Market-Game`. Not caused by the file splits.

## Next if continuing
1. Connect held land to land-use production under existing process/planning rules so owners offer land-use and subsistence buys it.
2. Let pop/firm planning emit real `AuctionIntent`s instead of only `default_intents`.
3. Update or ignore the old `move_prices` tests.
4. Delete this file before the PR is finished.
