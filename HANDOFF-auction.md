# Auction handoff (DELETE BEFORE PR)

Branch: `v1/auctioned-goods`

## Done
- Land (id 47) tagged Auctioned + Restricted + Immobile.
- Land-use good (id 48) tagged LandUse. Decay 1.0.
- Internal process 48 "land use": required capital land, output 1 land-use, optional time boosts yield. Free baseline.
- `src/game/land_use.rs`: `run_baseline` after normal production. Output marked fresh.
- `land_rented` removed. `run_subsistence` now spends held land-use directly (aged first). `consume` no longer moves it.
- Day-1 seed: `seed_starting_land_use` gives every pop enough land-use for one anchor-rate subsistence, marked fresh. Runs with the coin seed on turn 1.
- Subsistence now runs in the production phase, after the market and before the free baseline. It can spend non-fresh land-use bought today; fresh baseline output is left for the next day.
- Auction valuation prefers process yield × land-use price. Free baseline means unsold decay is not a cost in the estimate.
- Highest-bid walk, trade at the bid, quiet-day follow, dual asks, real transfer, AuctionIntent seam, market file splits.
- Compile clean.

## Not done / known gaps
- Optional booster path is data-only. Firm planning can pick it up later; baseline ignores it.
- Per-actor AuctionNote now tracks a smoothed daily stream (sold + personal use of land-use, capital cost 0). Auction prefers it when present. Opportunity cost and share dividend valuation still open.
- Coin movement still uses property quantity only.
- Old price-movement tests still fail (pre-existing).
- Planning does not yet emit real AuctionIntents.
- Day-0 / kickstart (run production before effects) not implemented. The seed covers the first subsistence without a full failed day.

## Next if continuing
1. Add a per-actor valuation note (sold + used land-use, weighted by optional share) that the auction prefers over the process estimate.
2. Let firm planning discover and run the Internal process with optional inputs when profitable.
3. Let pop/firm planning emit real AuctionIntents.
4. Delete this file before the PR is finished.

## Later (noted)
- Opportunity cost for auctioned capital (next-best use as the cost of holding it). 0 is fine for now.
- Share valuation by average dividend. Separate from process streams; do not force it through AuctionNote.

## Optional split
- AuctionNote now tracks safe_share and optional_cost.
- Baseline output is safe to decay. Extra from optionals counts as a loss if it rots, and optional inputs count as a cost.
- optional_split / optional_pays / safe_to_decay expose the planning rule: use the optional only when the extra output value beats its cost.

## Realized safe share
- Safe share is now `baseline / actual_yield` from today, not the recipe.
- Baseline is always safe. Extra produced today is not.
- Loss on decayed units is `price * (1 - safe_share)`.
- Realized profit = `[price * (sold + used) - price * (1 - share) * decayed] / held - optional_cost`.
- `optional_pays` remains the ex-ante check (extra value > optional cost, capital priced at 0). Stick-or-drop compares realized profit to the pure baseline.

## Optional wired into baseline
- Firms holding land now try the land-use optional when the ex-ante check passes (extra output value > optional cost, capital priced at 0) and they hold the input.
- The optional is spent and the yield is boosted. `AuctionNote.using_optional` records it.
- Stick-or-drop: if the last day used an optional and the realized daily went negative, the booster is skipped next time.
- Pops still run the free baseline only.

## Real intents from planning
- Pop and Firm now store `auction_intent`. Planning writes it from the private note and holdings.
- `run_auctions` prefers stored intents. Falls back to `default_intents` when none were stored.
- Bid when the actor can pay, reasonable ask when holding and coin is thin, unreasonable ask whenever holding.

## Shares (started)
- GoodTag::Share added. Abstract template at id 10000 in goods.toml.
- Firm shares are firm_id + 10000. Always auctioned, bulkless, classed to the abstract.
- mint_for_firm creates the good, gives one share to the owner and keeps the other nine of SHARES_PER_FIRM (10) in the firm's treasury. Founding and the first day's starting firms (`PlayState::seed_starting_shares`) both use it.
- Three values later: dividend stream, liquidation value, market price. Foreign companies skipped.

## Share valuation
- ShareValue holds dividend (capitalized 30 days), liquidation (firm wealth / shares), and market price.
- Blended 50/30/20. Stored as a daily on the owner's AuctionNote for the share good.
- Auction prefers that note for share goods. note_share_values runs with the other notes.

## Share distribution
- share_holders / shares_outstanding read who holds a firm's share good and how many.
- pay_owners distributes the profit dividend and the excess dividend by share count, not by the ownership fraction.
- The owner wage still follows the ownership fraction.

## Share rules tightened
- Firm records `shares_outstanding` (whole units). Set on mint.
- Dividends are divided by outstanding and rounded down to 0.001 coin.
- Shares are whole units only and do not decay.
- On firm death, remaining wealth is split to shareholders (rounded) and shares are destroyed.

## Buyback and reissue
- A firm can buy its own shares. The share is destroyed and `shares_outstanding` drops by one.
- Never below one outstanding. A buyback that would drop to zero is refused.
- `reissue` creates shares up to `SHARES_PER_FIRM` and gives them to an owner.

## Treasury and conserved liquidation
- Buyback stores the share as treasury and drops it from outstanding. Not destroyed.
- Never below one outstanding (at least one shareholder).
- Reissue prefers moving treasury shares back out before minting new ones.
- Liquidation moves every good to the firm's holders in proportion to their shares. The last holder takes the remainder so coin and goods are conserved. With no holder, the listed pop with the most households takes it all. Coin with no taker at all adds to the day's pruned. Shares are zeroed everywhere, the treasury included.

## Holders
- `share::holders` counts pops and other live firms holding a firm's share units, and pops with an ownership row for it. The treasury is not a holder.
- A pop that merges hands its shares and rows to its merge target. A pop that dies with no merge target hands them to the listed pop with the most households. With no pop left, each firm's units go to the live firm holding the most of its shares, then back to its own treasury (`PlayState::pass_shares`).
- Debug builds check at the end of each day that every live listed firm has a holder (`PlayState::check_holders`).

## Share tests
- dividend_pays_shareholders_from_profit: profit on the firm pays coin to the shareholder.
- liquidation_splits_goods_and_zeros_shares: death moves coin and goods, zeros shares, conserves totals.
- buyback_stores_treasury_and_drops_outstanding: buyback to treasury, reissue restores.
- liquidate_a_firm_without_losing_coin: a pop and a firm holder split the coin, then an heir, then no heir returns the coin to book.
- count_pops_firms_and_ownership_rows_as_holders: each kind of holder counts.
- In `playstate`: give_each_starting_firm_one_share_to_its_owner_and_nine_in_treasury, pass_a_dying_owner_s_shares_to_an_heir, liquidate_a_dead_firm_into_its_holders_and_lose_no_coin.

## Threshold pricing
- Bids and asks follow the market price. The blend is no longer the posted price.
- Buy vs rent: post a bid only when `daily * horizon` beats the auction price.
- Horizon is `auction_horizon` (75) times `time_preference` (1.0 placeholder).
- Holders post a reasonable ask only when coin is thin or ownership does not pay back.
- Unreasonable ask stays at 3x market when holding.

## Drifting bids and asks
- AuctionNote remembers last bid and ask.
- intent_for steps them 15% of the gap toward a target, at least one tick.
- Buyer drifts up toward the market while ownership pays back, never past that ceiling.
- Seller drifts down toward the market when they want out, up when they do not.
- Unreasonable ask is 3x the drifted ask.

## Time preference and savings equivalent
- Pop and Firm have `time_preference` (default 1.0). Horizon is `auction_horizon * actor.time_preference`.
- `auction_savings` values held auction goods at market, scaled by time preference.
- The savings reserve counts that value, so a holder can spend coin without falling short.
- Alternative use (sell because cash would do something better) is still later.

## Band and pressure
- Private center is `daily * horizon`. Market pulls it 5% of the gap per day.
- Band is ±50% of the center. Bid lives in the lower half, ask in the upper.
- Pressure from the savings gap (coin vs half the center) sets the position.
- Neutral pressure walks prices back toward the center.
- `asset_reserve_share` caps how much of the savings reserve can be auction goods. 0 at a 50-day net horizon, up to 0.85 at longer horizons.
- Firm "can I use this" rule and share-vs-share competition are later.

## Freeform steps
- Bids and asks are absolute remembered prices. They step ±2% per day based on pressure.
- Neutral pressure (within 0.05) steps nothing.
- Band is a hard edge only. Bid cannot pass the center or leave the lower half. Ask cannot fall below the center or leave the upper half.
- No target to walk toward.
