# Changelog

Each finished step gets a version (`MAJOR.MINOR.PATCH`: a phase is a minor version, a step a patch) and a section
here. Versions before 0.2.1 weren't tagged per step; their history is in git and in `docs/design/`.

## 0.2.4 (2026-12-12): the weld-dev build profile

- **`weld-dev`:** Weld adds a `[profile.weld-dev]` to the work copy's workspace `Cargo.toml` (release without LTO,
  256 code units, incremental, `opt-level = 1`). `weld <server> cargo build --profile weld-dev` rebuilds SteelMC
  after a woven mod change in about 40 s instead of 12 min (first build 7.5 min); the server lands in
  `target/weld-dev/` and plays fine for testing. Release builds stay for finished mods.

## 0.2.3 (2026-12-12): Phase 2 step 6e, the ruby mod in both forms

- **`mode = "api"` for woven mods:** a mod written against `weld_mod` only is marked so in its `mod.toml`; the same
  folder is woven or built as a package (`weld mod build`). Weld refuses the mode for a mod with `init`,
  injections, inserts or crates.
- **`example_gems` (the ruby mod) on `weld_mod`**, one source for both forms.
- **Parity tests in `weld steel test`:** api-mode mods are built as packages too; a test checks the package
  registers the same content list and migrations as the woven form, and the mod's Flint tests run a second time
  with the package loaded instead (`WELD_PACKAGE_INSTEAD`, a test setting). Checked in game with the package form.
- **Roadmap:** a weld-dev build setting, mod bridges (low priority) and worldgen datapacks (later.md).

## 0.2.2 (2026-12-12): Phase 2 step 6d, WebAssembly mods at parity

- **WIT `weld:api@0.1.1`:** `mined-with`, `vanilla-behavior` and `drops(Loot)` for WebAssembly mods; packages built
  for 0.1.0 still load.
- **Instances stay alive** after `register`, for the hooks.
- **Hooks in WebAssembly mods:** `on_used` and `on_drops`, with the same names as woven mods, through the same lock,
  marker and time limits; a mod's output goes to the log line by line.
- **Bundle format 2:** each block's breaking and sliding settings reach Weld Client (no more ghost blocks when a
  block's hardness or tool rule differs from its `copy_of`). Needs Weld Client 0.1.1.
- **Names by translation key:** modded items are named `item.<mod>.<name>` / `block.<mod>.<name>`, as in vanilla,
  with `.name()` as the fallback text, so chat and hovers show the same name.
- **Time limits stop a WebAssembly mod mid-call:** each call's deadline is what's left of the mod's
  `tick_limit_ms` in this tick, on a clock that follows real time; any failure drops the mod's instance.
- **`ModState` in WebAssembly mods:** the same file as woven mods' (`weld_mod::state`, in the prelude).
- **`"stop"` tells players why** in their disconnect screen; `"disable"` tells ops in chat and again when they join.
- **New settings reach old config files:** at startup Weld adds the settings a mod's `config/weld/<id>.toml` lacks,
  with their comments, keeping the admin's values.
- Test package `failing_wasm` (a hook that never returns, one that panics). Tested in game with Weld Client 0.1.1:
  hooks, `ModState`, ghost-block fix, bundle cleanup, both failure modes.

## 0.2.1 (2026-12-12): Phase 2 step 6c, behaviours for woven mods

Everything in Phase 2 up to here: `weld steel check`, `[[insert]]` and the `weld_api` mod, registration and save
safety, Weld Client and "require the companion", WebAssembly mods loading from `mods/` (6a, 6b), and now 6c:

- **Declared drops:** `.drops(Loot)` with presets (`Loot::ore`, `itself`, `silk_touch_only`, `nothing`, `like`),
  conditions (`correct_tool`, `silk_touch`, `enchantment`, `tool_tier`, ...), counts, Fortune and explosions,
  checked against vanilla's own tables over 300 seeds.
- **Mining tiers:** `.mined_with(Tool, Tier)`: the wrong tool mines slowly and drops nothing and no experience, as
  vanilla.
- **`.vanilla_behavior()`:** a copy gets the copied block's own behaviour, generated from SteelMC's build script;
  a warning names the blocks that act only partly as vanilla (and why). Blocks with block entities are refused.
- **Hooks:** `.on_used(..)` and `.on_drops(..)` as closures. One call into a mod at a time, never a mod from inside
  a hook, and time limits (a warning over 20 ms a tick; a failure over 1 s in a tick or 100 ticks in a row over
  budget). `ModState<T>` for a mod's own state.
- **Failures:** `on_mod_failure = "stop"` (the default: everyone is told, the world is saved, the server stops) or
  `"disable"` (that mod is switched off; ops are told, also when they join). Woven mods keep SteelMC's
  `panic = "abort"`.
- **Weld:** `[[delegate]]` (an impl generated from a trait, passing every method on), `[[insert]] build = true`
  (a module next to a crate's build script).
