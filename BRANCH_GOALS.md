# Branch Goals: v1/pop-logic-cleanup

Temporary notes for this PR branch. Delete this file when the PR merges.

## Near-term goals (this branch focuses on the first)

1. **Concentrate and simplify pop logic** (primary for this branch).
   - Extract a single desire-aim calculator that morning reserve, shopping, and eating all call.
   - Collapse the dual shopping walks into one ranked pass that respects share caps then fills remaining need.
   - Keep the phase controller thin (tier order + savings gates only).
   - Behavior must stay identical: same purchases, same consumption, same cover. Existing tests must pass without semantic changes.

2. Later (not this PR unless asked): reduce myopia in pop/firm planning by blending realized returns with unmet/salability and a short days-of-cover target.

3. Later: small-imbalance price damping in `Market::move_prices` when |sought - offered| is small relative to volume.

## Out of scope

- External market, government, founding/death rule changes, new features.
- Moving tests out of `pop.rs` (they stay; the production logic just gets cleaner).

Stay on these topics.
