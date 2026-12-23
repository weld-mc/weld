<p align="center"><img src="assets/logo/weld-wordmark.svg" alt="Weld" height="56"></p>

# Making mods with Weld

<p align="center"><a href="README.md">← Back to the overview</a></p>

This page is the quick tour for mod developers: how Weld works, a first mod, and the quirks worth knowing. Full
docs come later; until then the design documents in [`docs/design/`](docs/design/) explain every part in depth
(start with [`api.md`](docs/design/api.md), the mod API).

## How Weld works, in short

- **Built in, not loaded.** Weld adds mods to the server when it's compiled. There's no runtime mod loader and no
  reflection: what a mod changes is ordinary code in the server, so it runs at full speed.
- **Three kinds of mod**, from most to least preferred:
  1. **Data files** in Fabric's layout (`data/<mod>/recipe/...`, tags, loot tables). No code at all.
  2. **WebAssembly packages** (`.weld`, built with `weld mod build`), the default for code. They run sandboxed,
     load without rebuilding the server, and a mod that fails can't corrupt anything: the server saves and stops
     cleanly, or only that mod is switched off (`on_mod_failure`).
  3. **Woven mods**: Rust compiled into the server's own source, for what the API doesn't cover yet. The last
     resort.
- **One source, both forms.** A mod written against `weld_mod` (`mode = "api"`) builds as a package *and* woven,
  with the same behaviour; the tests run it both ways.
- **Weld Client** (a Fabric mod, [weld-mc/weld-client](https://github.com/weld-mc/weld-client)) gives players a
  mod's textures, screens, HUD, keys and client code. It downloads a server's content when they join (then a
  restart, as blocks can only be added while the game starts).

## A first mod

```rust
use weld_mod::prelude::*;

pub fn register(reg: &mut Registrar) {
    // A block and its item, mined with an iron pickaxe; its texture is a file in assets/.
    let ore = reg.block("ruby_ore").copy_of("minecraft:diamond_ore").mined_with(Tool::Pickaxe, Tier::Iron).register();
    reg.block_item(ore);

    // A value kept across restarts, per player.
    let mined = reg.player_data::<u32>("rubies_mined");
    reg.on_block_broken(move |ev| {
        if ev.state().is("example_gems:ruby_ore") {
            mined.update(&ev.player_id(), |n| *n.get_or_insert(0) += 1);
        }
    });
}

weld_mod::export!(register);
```

[`mods/steel/example_gems`](mods/steel/example_gems) is the full example: ore, a lamp, a polisher that works by
itself, a crate, a HUD and a key, a vein-mining pickaxe, saved data, and a client part.

## Quirks worth knowing

- **World changes wait for the hook to return.** `set_block`, drops, saved data changes and scheduled ticks are
  queued and applied in order once the hook is done; a hook that fails leaves nothing half-done. A hook sees its
  own pending saved data changes.
- **Saved data lives beside SteelMC's files**, not inside them (`<uuid>.weld` next to player files,
  `<world>/weld/` for chunks and blocks). SteelMC's own files stay exactly as SteelMC writes them.
- **Block data belongs to its block**: it goes when the block is broken or replaced (pistons don't carry it).
- **A mod that's taken out keeps its data and content checks**: on the next start Weld asks on the console whether
  to remove its blocks and items from the world (with a backup), and keeps its saved data unless told otherwise.
- **The WebAssembly interface (WIT) only grows**: each Weld version adds to `weld:api` without breaking older
  packages; `weld_api = "0.1"` in `mod.toml` says which version a mod needs.
- **A block that keeps items is still a copy of a vanilla block**: `.keeps(menu)` gives it the slots, `.on_block_tick` its
  work. Call `ctx.sleep()` when there's nothing to do; anything that changes wakes it. `ctx.kept()` has the same calls in
  the block's other hooks ([`step9f.md`](docs/design/step9f.md)).
- **Client extras need Weld Client**; without it a mod still works on the server, without its screens and HUD.
- **Mods are per server**: woven mods use the server's own internals, so a woven SteelMC mod isn't a Pumpkin mod.
  Packages written against `weld_mod` don't touch internals.

## Woven mods in detail

The rest of this page is the reference for woven mods and for Weld itself.

### The weaver

- `weld.toml` lists the servers: where the untouched checkout is, where the woven work copy goes, which crate the
  mods are compiled into, and where the loader calls the mods' `init()`.
- `mods/<server>/<id>/` holds a mod: `mod.toml` (what it changes where), `src/lib.rs` (its code), optionally
  `config.toml` (its default settings) and `tests/*.json` (Flint tests). Mods are per server, since they use the
  server's own internals.
- `weld <server>` puts the mods in load order, compiles their code into the core crate as `<core>::mods::<id>`,
  edits the server's files where the mods ask, and mirrors the checkout into the work copy. Only changed files
  are written, and unchanged server files aren't even read again, so a re-weave takes about a second and cargo
  rebuilds only what changed.

### Use

```powershell
git clone https://github.com/Steel-Foundation/SteelMC.git steel-upstream
git clone https://github.com/Pumpkin-MC/Pumpkin.git upstream
cargo run --release -- steel cargo build --release   # weave, then build in steel-work/
cargo run --release -- steel test                    # weave, then run the mods' unit and Flint tests
cargo run --release -- pumpkin patch                 # only weave
```

| Command | What it does |
|---|---|
| `weld <server> patch` | Weaves the mods into the work copy (the default). `--full` compares every file again. |
| `weld <server> cargo <args>` | Weaves, then runs any cargo command in the work copy. |
| `weld <server> test` | Weaves, then runs the mods' unit tests (`cargo test` on `mods::`) and, where the server has Flint, the mods' Flint tests. |

### Writing a woven mod

```toml
# mods/steel/hunger_tweak/mod.toml
id = "hunger_tweak"          # the code becomes steel_core::mods::hunger_tweak
name = "Hunger Tweak"
version = "0.2.0"
license = "MIT"              # SPDX licence expression; must suit the server's licence (see Licence)
init = true                  # call the mod's init() as the server starts
after = ["other_mod"]        # load after these mods, when present
requires = ["library_mod"]   # these mods must be present (they load first)

[dependencies]               # crates the mod needs, added to the core crate
fastrand = "2"

[[inject]]
file = "steel-core/src/player/food_data.rs"
target = "FoodData::add_exhaustion"
at = "head"
hook = "on_add_exhaustion"   # a function in the mod's src/lib.rs
```

The mod's code is compiled into the server's core crate, so it can use anything there through `crate::`.

### Injections (`[[inject]]`)

`target` is `function`, `Type::method` (the type's own method, or its only trait method of that name), or
`<Type as Trait>::method`. When the target is a method, `head`, `tail`, `replace`, `before` and `after` hooks get
`self` first; `wrap`, `arg`, `read`, `write` and `constant` hooks get only what the table says.

| `at` | Extra keys | The hook gets | And returns |
|---|---|---|---|
| `head` | | `&mut` to every argument | `Option<Ret>`: `Some(v)` returns `v` at once |
| `tail` | | `&mut` to the return value, however the function returns | nothing |
| `replace` | | every argument | the function's result |
| `before` | `call` | (just `self`) | `Option<Ret>`: `Some(v)` makes the function return `v` |
| `after` | `call` | `&mut` to the call's result (awaited, for async calls) | nothing |
| `wrap` | `call` | the call as a closure: run it, skip it or run it twice | the call's result |
| `arg` | `call`, `arg` | that argument of the call (0 = first) | the value to pass |
| `read` | `field` | the value read | the value to use |
| `write` | `field` | the new value (also for `+=` and the like) | the value to store |
| `constant` | `value` | the literal (`1.0`, `-1`, `"text"`) | the value to use |

`call` is a method or function name (`heal`) or path (`FoodData::tick`; method calls match by name, since types
aren't known before compiling). Landmarks (calls, fields, literals) change every match unless `ordinal = n`
picks one (0 = first). `count = n` makes the weave fail when the server's code no longer has exactly `n`
matches, so changes upstream are noticed instead of silently missed. Calls inside macros (`format!`, `vec!`)
can't be matched, and `const fn`s can't call hooks.

`fn_args = true` on a `before` or `after` injection also hands the hook `&` to each of the function's arguments
as they are at that call (an argument moved earlier in the body is a build error there); with `fn_args_mut = true`
it gets `&mut` instead. `call_args = true` hands it
`&` to each of the call's own arguments: they're evaluated once into locals that the hook and then the call use
(refused when the call's receiver contains a call, since the arguments would then run first). The hook gets
`self`, then the function's arguments, then the call's, and for `after` `&mut` the result last.

A plain name or literal argument is lent where it is (`&x`); any other is moved into a local, which changes a few
things: temporaries inside it end at that `let` (a lock guard in the argument is released earlier), with `before`
its side effects run even when the hook cancels, a `&mut` argument is moved instead of reborrowed (a later use is a
build error), and a closure argument loses the type it would get from the call. With `after`, an argument the call
moves can't be lent (a build error). Another injection that edits inside a moved argument, or a second mod's
`call_args` on it, is refused when weaving, naming both mods.

`async = true` on a `head` or `before` injection into an async function makes the hook an `async fn`, awaited
there (to send packets or wait on I/O before deciding). The weave refuses it on other kinds and on functions that
aren't async.

`target` can also name a `static` set up by `LazyLock::new(|| { .. })`: the closure's body is then what `head`, `tail`,
`before`, `after` and the others work on, so a list a server fills once can get more in it.

### Inserting modules (`[[insert]]`)

```toml
[[insert]]                   # a file of the mod's becomes a module at the root of one of the server's crates
crate = "steel-registry"
module = "weld"              # steel_registry::weld
source = "insert/steel_registry.rs"
build = true                 # optional: into the crate's build script instead

[[insert]]                   # a copy of one of the server's own files, for code that only its build script has
crate = "steel-registry"
module = "weld_feature_files"
copy = "steel-registry/build/features/data.rs"
rename = { "crate::shared_structs" = "crate::weld_build_shared" }   # optional: text replaced in the copy
```

For a hook in a crate the core crate depends on, which can't see the mods. A `rename` that isn't in the file any more stops
the weave.

### Changing types

```toml
[[field]]                    # per-object mod data
file = "steel-core/src/player/food_data.rs"
target = "FoodData"
name = "ticks_seen"
type = "u64"
default = "0"                # optional; Default::default() otherwise (must be constant in const fns)

[[widen]]                    # make something private public (like Fabric's access wideners)
file = "steel-core/src/player/food_data.rs"
target = "FoodData::add"     # an item, Type::field or Type::method
visibility = "crate"         # optional: pub(crate) instead of pub (enough for a mod in the same crate)

[[derive]]
file = "steel-core/src/player/food_data.rs"
target = "FoodData"
traits = ["PartialEq"]
```

A new field is added to every `FoodData { .. }` literal and pattern in the server, and skipped by serde so saved
data stays as it was. To add methods or implement traits for a server type, just write the `impl` in the mod:
the mod is part of the core crate.

### Settings

A mod that uses Weld's API declares its settings in code (`reg.setting(..)`, design `docs/design/step9e.md`), and has no
`config.toml`. This is for the others:

A mod's `config.toml` holds its default settings. On first start it's copied to `config/weld/<id>.toml` in the
server folder for players to edit, and the mod reads it with `weld::config::<Settings>()` (a helper Weld adds to
every mod, next to `weld::ID`).

### Several mods together

Mods load in order of `requires` and `after`, otherwise alphabetically. Several mods can change the same
function or even the same call: the mod that loads first ends up outermost (its `head` runs first, its `wrap`
wraps the others). A `replace` can't be combined with anything else on that function, and two mods can't add a
field of the same name; Weld stops with an error naming both mods.

### Example woven mods

- `hunger_tweak` (both servers): scales how fast players get hungry (`head`, settings).
- `food_extras` (SteelMC): every kind of change above on the hunger system; plays like vanilla until its settings
  are changed.
- `floating_gravel` (SteelMC): gravel doesn't fall; has a Flint test.

## Licence

Weld's own code is under MIT or Apache-2.0, at your option. Mods run as part of the server, so the server's
licence decides what's allowed. A mod states its own licence in `mod.toml` (`license`, an SPDX expression).

- **Pumpkin (GPL-3.0):** a server you build yourself may run any mods, open or closed, publicly too, since you don't
  give the server program to anyone.
- **SteelMC (AGPL-3.0):** a public server must offer its players its source, mods included, so it may only run mods
  whose licence allows that (e.g. MIT, Apache-2.0, LGPL-3.0, MPL-2.0, GPL-3.0-or-later). Closed mods are for private servers only.
- **A built server with other people's mods inside** (a ready-to-run download) gives those mods away too. Share
  one only when every mod in it is open, compatible and allows redistribution, and offer the complete source next
  to it. Otherwise share the list of mods; each owner builds their own server. (Planned WebAssembly mods aren't
  built in: a plain Weld server can be shared, and its mods are downloaded from their authors.)
- **Mods are downloaded from where their authors published them**, never re-uploaded by Weld or by packs: many mod
  licences forbid re-uploading.

This is not legal advice.
