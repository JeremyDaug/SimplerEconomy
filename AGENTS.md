# Simpler Economy

Design source of truth is `Design_V1_Market_Game.md`, the V1 market game. The user owns that file. Do not edit it unless asked. Plain statements in it are decided. An **Open question** with a **Proposal** is not decided; build to the proposal only when the work needs it, and say so.

`TODO.md` is the V1 build order from that doc. Work one step at a time, and do not start a step until the one before it passes its milestone.

## Scope

Do not open the Obsidian vault, and do not mine other git branches, unless the user names a specific note or target.

Do not invent a milestone. The milestones are the ones in the design doc's Build Order and Test Milestones. Later versions are in its Roadmap; do not pull them into V1.

## This tree

Rust 2024 library, crate `simpler_economy`. No library binary. No Bevy in simulation code. Use `std` collections. V1 has one market and no map. Bring Bevy back with a client.

World data is `data/world/goods.toml`, `processes.toml`, `techs.toml`, and `config.toml`. Goods and processes are the live systems. Their loaders are `Good::load_from_toml` and `Process::load_from_toml`. `Factuals` loads a world folder from those, then config. The load note is `docs/handoff/loaders.md`.

`Household` stays whole. Other game types keep their fields and stay method stubs. Do not fill a stub unless asked. `TechTree` holds the techs from `data/world/techs.toml`. The tech note is `docs/handoff/tech.md`.

The pop tester is `examples/pop_tester`. It runs one pop through the turn.

Whole goods use `trunc` or `floor` at the call. `whole_units_up` rounds a wage basket away from zero.

## Checks

- `cargo test --lib` for library changes.

Match the surrounding module. Follow the style rules below. No drive-by formatting. When the user names a file, edit only that file.

## Style

A boolean checker that changes nothing is named as a question. `exchange_ok` is `is_exchange_ok` or `is_valid_exchange`.

Reads from storage types (`Actors`, `Factuals`, and the same kind of holder) go through a getter. If the getter is missing, add it and keep the expect or panic on that getter. Call sites use the getter.

### Comments

Every function doc starts with a `#` header of the name. The header may expand the name: `get_sol` can be `# Get Standard of Living`.

The doc says the inputs, the logic, and the outputs. Small and private functions get that doc too.

A step inside a function gets a one-line comment of what that step does when the code does not already say it. `Factuals::load_from_dir` names each file it reads that way. Longer notes stay on the parts that are hard to follow.

When a comment already matches the code, add a link, a highlight, or a connection. Leave the paragraph in place. If a comment looks unclear or wrong and the function was not just changed, ask before rewriting it. When the function changed and the comment no longer matches, edit the comment to match the new logic.

A comment states a fact the surrounding code owns. Put that fact on the type or function that decides it, once. Other functions in the same change, and callers that do not decide it, do not repeat it.

## PR rules for gated features

New features that can be locked behind technology must include a tech hook. This covers laws, modules, share-count cap boosts, and anything else that should not be free from day one.

- Declare a stable feature key (snake_case string). Put it on a tech in `data/world/techs.toml` under `features`.
- Universally available features go on the root tech (the start tech named "root"). Everything else goes on the tech that unlocks it.
- Code that uses the feature checks `TechTree::is_feature_open` with the market's tech state (and the actor's when it has one). A feature listed on no tech is open to all; a feature listed only on non-start techs is locked until known.
- Share-count boosts are features of the form `share_cap:+N` (additive) or `share_cap:*N` / `share_cap:xN` (multiplicative, typical 10x or 100x). Additions apply first, then multiplies. The effective cap is `(SHARES_PER_FIRM + sum of +N) * product of *N`.
- When you add a new module kind, law action, or other gateable rule, add the hook in the same PR. Do not leave the feature open by omission if it is meant to be locked.
- Access: a firm that discovers a tech gets it immediately. Once the market knows, everyone has it. Governments count as having their institutions' tech; governments and institutions count as having their firms' tech. Knowledge does not flow down unless the higher body grants it. Wire the holders list at each use site; the check is not automatic yet.

Bump the patch version in `Cargo.toml` on every PR that changes library code. Only the user changes minor or major.

## Session roles

These are session hats, not standing Grok Bots. Default is Implementer.

Name a role in the first message: Design, Implementer, or Reviewer. One role at a time.

- Design — read-only. `Design_V1_Market_Game.md` first, then `TODO.md`. Conflicts between the doc and the code get listed, not resolved by inventing mechanics. No file edits.
- Implementer — named files only. This style section. `cargo test --lib` after a library change.
- Reviewer — no new features. Simplify, refine, debug. Cite the design doc. Edits only when asked to apply a specific fix.

Cursor copies live in `.grok/agents/`. The working skill lives in `.grok/skills/econciv-reboot/`.
