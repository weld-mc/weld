# Client-side mod content and code (Phase 2, step 8)

Status: **draft 4, 2026-12-19**: draft 1, its self-review and review rounds 1 to 4 folded in (changes marked "(r1)"
to "(r4)" in the decision log; round 4 was narrow: 8c's buttons and moves, has-the-bundle, keys), plus a `javap` pass over the 26.3 client. Built on: [phase2.md](phase2.md) §3 and
its step 5 (Weld Client v1, the content bundle, bundle formats), [wasm.md](wasm.md) (the server's WebAssembly mods),
[later.md](later.md) ("Client downloads", "Mods that span client and server").

**Where facts come from.** SteelMC: `file:line` at the pinned commit (`weld.toml`), paths under `steel-work/`.
Weld Client: `weld-client/` (0.1.1). **Minecraft 26.3's client: checked with `javap` in Loom's unobfuscated jar**
(`~/.gradle/caches/fabric-loom/minecraftMaven/net/minecraft/minecraft-merged-deobf/26.3/`), cited by class and
member (r2). **Fabric API's 26.3 modules aren't in the local cache** (only its `.pom`), so claims about them stay
**(unverified)** until a part's first build downloads them.

## The goal

A mod can give players more than a look-alike of a vanilla block: items with their own settings, its own creative
tab, its own screens, things on the HUD, its own keys, and in the end its own code running on the player's client.
A player installs Weld Client once and nothing else; everything a server's mods need on the client arrives with the
server's content bundle. In order (decided 2026-12-10): **data first** (the server describes, Weld Client draws),
then **Rust compiled to WebAssembly, run inside Weld Client** (one language on both sides, sandboxed).

Out of step 8: block entities and entities (step 9, "the full API"; a screen in step 8 holds its items only while
it's open), the launcher, plain-client translation.

## The parts

| Part | Runs where | Language | What users see |
|---|---|---|---|
| Mod API additions (`weld_mod`): item settings, tabs, menus, HUD, keys, client part | the mod (both forms) | Rust | mod authors |
| WIT additions (`weld:api`) for package mods: menu, HUD and key hooks and calls (r2) | the server's packages | WIT | mod authors |
| Weld API (`weld_api`, woven into SteelMC): menu types, menus, HUD state, key events | the server | Rust | nothing directly |
| The content bundle (`weld/content.json` and new files), formats 3 to 7 | built by the server, read by Weld Client | JSON + assets | nothing directly |
| Weld Client: registers settings, tabs, menu types, keys; draws screens and HUD; runs client code | the player's game | Java (Fabric) | players |
| Client runtime (8e, 8f): a WebAssembly engine inside Weld Client and the client API | the player's game | Java + Rust | players (the "run this server's code?" question) |

Repositories: no change. A part that changes both repos changes both in one step, each with its own version.

## Bundle formats (r1, r2)

Every part that adds something the client must act on gets its own format number, so an older Weld Client never
accepts a bundle whose new parts it would ignore (Gson drops unknown fields silently; the handshake refuses a newer
format than the client reads, `Handshake.java:107-110`).

| Format | Adds | Weld / Weld Client |
|---|---|---|
| 2 | today: block settings | 0.2.4 / 0.1.1 |
| 3 | item component patches, light overrides (8a) | 0.2.11 / 0.1.2 |
| 4 | creative tabs (8b) | 0.2.12 / 0.1.3 |
| 5 | mod screens (8c) | 0.2.13 / 0.1.4 |
| 6 | HUD templates and keys (8d) | 0.2.14 / 0.1.5 |
| 7 | client code (8f) | 0.2.15 / 0.1.6 |
| 8 | blocks with `on_used`, which take the click (9d) | 0.2.19 / 0.1.7 |
| 9 | blocks pistons can't move (9f-1) | next / 0.1.8 |
| 10 | grids of slots, blocks whose item holds its items (9f-4) | next / 0.1.9 |
| 11 | items shown on blocks, the number of `weld:block` (9f-6) | next / 0.1.10 |
| 12 | the mods' sounds, vanilla's count of them, a block's own sounds (9g-1) | next / 0.1.11 |
| 13 | the mods' particles and vanilla's count of them (9g-2) | next / 0.1.11 |
| 14 | the mods' attributes, changed ranges of vanilla's, and vanilla's count of them (9g-3) | next / 0.1.12 |
| 15 | the mods' effects and potions, and vanilla's counts of them (9g-4) | next / 0.1.13 |
| 16 | items' `provides_trim_material`, `jukebox_playable` and `provides_banner_patterns` (9g-6) | next / 0.1.14 |

**The format a server sends (r2)** = `max(floor, highest feature used)`. The *floor* is the oldest format the
newest Weld Client line for this Minecraft version reads (phase2.md "Bundle formats": a new jar line, for 27.0 say,
starts at the format current then, so a 27.0 server never sends format 2). The floor belongs to the Minecraft
version (r3): a table in Weld of Minecraft version → floor (26.3 → 2), read for the version the server targets. "Feature used" means used: light
copied from `copy_of` needs nothing (Weld Client copies it with `Properties.ofFullCopy`, `ContentRegistrar.java:90`);
only an override needs format 3 (r2). So a server whose mods use none of this sends format 2, byte for byte as today.

**A bundle is all or nothing (r2):** anything wrong in it (a patch, tab, layout, template, key) refuses the whole
bundle with the mod's name, as today's checks do (`ContentRegistrar` problems), so the ids never half-match. The log
names each problem; nothing is dropped silently.

**The server runs the same checks (r3)** when it builds the bundle: layout bounds, sprites, key names, the
component allowlist, vanilla's "durability and stackable" rule. A mod that fails one fails at start with its
name, so one bad mod can never lock every player out. The limits are shared constants, and a test checks that
Weld and Weld Client agree on them.

A0 (8a's first task) changes what Weld Client does with format-2 bundles (it copies `copy_of`'s components): a
client fix, no new format.

## Interaction map

| | Bundle / content list | Server menus | Play-phase payloads | Client render loop | Player trust |
|---|---|---|---|---|---|
| **Registration order (ids)** | menu types numbered differently, or shifted by another client mod (M1) | slot or data-slot count differs (M2) | — | — | — |
| **Join-time components** | a patch that fails to decode at join (A4) | — | — | — | — |
| **Bundle formats** | an old Weld Client gets a newer format; a new jar line gets one below its floor (B1, B2) | — | — | — | — |
| **Server menus** | — | — | button clicks for a closed or different menu (M3); mod hooks inside SteelMC's Exclusive barrier (P1) | — | — |
| **Play-phase payloads** | a HUD value for a template the client doesn't have (H3) | — | a flood of key events; a lost release (K1, K6) | — | — |
| **Client code** | a client part the bundle doesn't match (C3) | — | a payload the client part can't parse (C2) | a slow or looping client part (C1) | code without the player's yes (C4) |
| **A mod switched off** | — | its open menus (F1) | its HUD and keys (F1) | its client part (F1) | — |
| **Saved worlds** | a stack size lowered below saved stacks (A2); light changed under saved light (A3) | — | — | — | — |

## Cross-cutting concerns

- **Threads (client):** Minecraft's client has a main thread (game logic and rendering), netty threads and worker
  threads. Weld Client's play receivers run on the main thread (Fabric's default for play receivers
  **(unverified for 26.3)**; otherwise they hop with `client.execute`), so HUD values and menus are only touched
  there. Client code (8f) runs on its own workers (8e).
- **Threads (server) (r2, r3):** button clicks and play-phase custom payloads are scheduled **Exclusive**
  (`player/connection/java.rs:226-233`), "a global submission-order barrier" (`java.rs:78`). Running a mod hook
  there is no worse than in other handlers (block use already runs mod hooks in a Serialized one), but
  `click_menu_button` gets **no container lock** (`inventory/menu/kind.rs:52-59`) while `on_tick` does
  (`kind.rs:76-81`), and a hook that moves items needs one. So **buttons are deferred to the menu's tick, keys to
  the player's tick** (8c, 8d): at most one tick of delay, invisible to players, under the normal per-tick
  accounting.
- **Which players can take this (r3, r4):** the server keeps a per-player **has the bundle** flag, a field woven
  onto `Player` and copied from the connection's handshake state (`JavaTcpClient.weld_handshake`) when the player is
  built (`steel-login/src/handlers/config.rs:124-142`). Only a *Ready* reply sets it (after *Cached* the client
  restarts, so it never reaches the play phase). For it to mean anything with `require_companion = false`, **the
  handshake runs whenever there's a bundle** (r4): `send_hello` no longer depends on `require_companion`
  (`insert/steel_login.rs:85-99`); a bare pong (no Weld Client) then finishes configuration instead of kicking
  (`on_pong`, `steel_login.rs:174-179`), and *Need* sends the bundle as today. For players without the flag: `open()`
  of a Weld menu returns false with a debug line (an unknown menu type would disconnect them), HUD values aren't
  kept or sent, and `weld:*` play payloads from them are dropped by the head hook.
- **Crashes:** nothing a server sends may crash or hang Minecraft. The bundle is checked when it's read (all or
  nothing, above); item patches are decoded at join (8a, A4). Play-phase payloads carry only indices and values,
  read strictly. A client part that traps or stalls is switched off for the session.
- **A mod switched off on the server (r1, r2)** (`on_mod_failure`): nothing reaches across players. Its menus'
  `WeldMenuKind::still_valid` returns false, so `tick_open_menu` closes each one on its own player's tick and returns
  the items (`player_handlers.rs:870-873`; the button path checks `still_valid` too, `:248`). Its HUD templates are
  hidden at each player's next tick, its pending buttons and key states are dropped, its client parts are told to stop
  (F1).
- **Saving:** nothing new is saved on the server: menus hold items only while open; `Menu::removed` hands input
  sections and the carried item back (`inventory/menu/mod.rs:152-156`). HUD values live in memory per player (8d).
  Removing a mod: menu types, tabs and keys aren't in saved worlds, so 7f needs no change; item settings and light
  are (A2, A3). On the client: key rebinds (K4).
- **Tooling:** `weld mod build` also builds a mod's client part (8f); the dev loop stays
  `weld steel cargo build --profile weld-dev` plus `gradlew runClient`.
- **Trust:** a server is not trusted: data parts are checked against limits; client code runs only after the
  player agrees, in a sandbox with no file, network or OS access.
- **Testing:** step 8 adds JUnit tests to Weld Client for reading every new bundle field and its limits; the server
  side keeps unit tests; `tests/companion/fake_client.py` learns the new payloads; each part ends with Sjims's
  in-game test.

---

## 8a. Settings the client must know

### What exists today

- Mods' items have `copy_of`, `looks_like`, `name`, `model` (`crates/weld-mod/src/lib.rs:1158-1179`); blocks also
  `strength`, `hardness`, `blast_resistance`, `friction`, `mined_with`, `vanilla_behavior` (`lib.rs:901-943`).
- **The server copies `copy_of`'s item components** (`weld_api/src/lib.rs:435-439`; it then sets `item_model` to
  the look-alike's on purpose), but **Weld Client registers modded items with default properties**
  (`ContentRegistrar.java:100,106`): stack size 64, no food, no tool. A mod item copying an ender pearl or any food
  is mismatched today (r1).
- **In 26.3, item components aren't set when an item is built (r2):** `Item.components()` reads the registry
  holder's, and `Holder.Reference.components()` throws "Components not bound yet" until they're bound. They're built
  by initializers (`Item.Properties.component(...)`, `delayedComponent(...)`, registered in
  `BuiltInRegistries.DATA_COMPONENT_INITIALIZERS`) and bound **at each join** from the server's registries
  (`RegistryDataCollector.updateComponents`). So `copy_of`'s components can't be read at registration.
- Light is per block state on the server (`steel-registry/src/blocks/mod.rs:433-436`); Weld Client's blocks already
  copy the source's per-state light (`Properties.ofFullCopy`, `ContentRegistrar.java:90`).
- SteelMC writes component patches in vanilla's network form (`steel-registry/src/item_stack.rs:878-889`) and has no
  JSON form for components (r2).
- Block tags (`climbable`, `replaceable`) arrive at join with the registries, so a companion client predicts those
  right **(likely; checked in 8a's in-game test with a climbable modded block)**.

### Options

1. **A patch per component, each value in vanilla's network form** (chosen, r3): per item,
   `"components": {"minecraft:max_stack_size": "<base64>", …}` for the components that differ from `copy_of`'s
   (and `"!minecraft:x"` for one removed). The server writes each value with SteelMC's component encoders (the
   ones its patch writer uses, `steel-registry/src/data_components/registry/patch_network.rs`); the client decodes
   each at join with that component type's own `streamCodec()` on a `RegistryFriendlyByteBuf`. The ids are plain
   keys, so the **allowlist** (`max_stack_size`, `max_damage`, `damage`, `food`, `consumable`, `rarity`,
   `enchantable`, `repairable`, `tool`, `damage_resistant`…) is checked when the bundle is read, and an error names
   the exact component. Mods set components through typed builder methods; the server never parses a patch.
2. One whole patch in `DataComponentPatch.STREAM_CODEC` form (r2): its ids can't be listed without decoding every
   value before them, and some values need the server's registries, so the allowlist couldn't be checked before
   the join. Rejected (r3).
3. JSON form (r1): SteelMC has no JSON codecs for components; each allowlisted type would need a writer on the server
   and the client's codec on the other side. Rejected (r2).
4. Named fields one by one (draft 1): every setting changes both sides and the format. Rejected (r1).
5. Components with every stack: the client's prototype stays wrong; bigger packets. Rejected.

### Chosen design

**A0, the first task, settled by a spike on a dev client (r3).** What 26.3 does (checked with `javap`):
`DataComponentInitializers.runInitializers` runs each entry against **only its own item's builder**, and the maps
are built only after all have run, so one item can't read another's components. So Weld Client **replays
`copy_of`'s initializer entries** for the new item: an accessor mixin on the private `initializers` list finds the
entries for `copy_of`'s key. The replay includes vanilla's `finalizeInitializer` (it sets `item_name` and
`item_model` and adds the validator), so Weld's own entry runs after it and sets the name and model again, then
applies the patch. Weld's entry comes after the item's own (the `Item` constructor adds that one first). The spike
confirms this on a dev client: an ender-pearl copy stacks to 16, a food copy is edible, a sword copy has its
durability. A client fix: Weld Client 0.1.2.

**Spike result (2026-12-19): it works.** Weld Client's `ComponentCopy` finds `copy_of`'s entries through two
accessor mixins (the initializer list, and the package-private entry record), adds one entry per modded item that
replays them and then sets the item's own `item_name` and `item_model`. On a dev client, against the test server
with three temporary copies: an ender-pearl copy stacked to 16, a bread copy had `food` and `consumable`, an
iron-sword copy had stack 1, `max_damage` 250 and `tool`; names and models were the items' own; the other 19
modded items were unchanged. The same in a new singleplayer world (no errors while it loaded). Kept as the A0 fix.

**Singleplayer, LAN and `/reload` (r3):** `BuiltInRegistries` is shared by the whole game, so Weld's initializers
also run whenever the built-in server loads data (`ReloadableServerResources.loadResources` →
`DataComponentInitializers.build`), on a worker thread, with a plain `HolderLookup.Provider` (not the
`RegistryAccess` a `RegistryFriendlyByteBuf` needs). There Weld's entry **only replays `copy_of`** and skips the
patch (no Weld server, nothing to match); it keeps no state between runs, so it's safe on any thread. The patch is
applied only when the provider is the joining client's `RegistryAccess.Frozen`.

```rust
reg.item("polished_ruby").copy_of("minecraft:emerald")
    .stack_size(16)          // 1..=99
    .durability(250)         // max_damage, damage 0 and stack size 1, as vanilla's Properties.durability (r3)
    .food(4, 0.3)            // nutrition, saturation; also `consumable` (eating), as 26.3's Properties.food does
    .fire_resistant()
    .register();
reg.block("ruby_lamp").copy_of("minecraft:redstone_lamp")
    .light(15)                       // every state
    .light_when("lit", "true", 15)   // or per a state property; other states 0
    .register();
```

Server: the builder methods set components on the server's prototype (after copying `copy_of`'s), and the patch in
the content list is "the server's components minus `copy_of`'s, minus `item_name` and `item_model`": the two can't
disagree with each other (A1). Vanilla's rule that an item can't have durability and stack is enforced on the
server too, at start (r3).

**When a patch fails at join (r2, r3):** an exception in vanilla's component update isn't caught there
(`RegistryDataCollector.updateComponents`); it ends as vanilla's generic "packet error" disconnect, and vanilla's
validator throws from the map's build, outside Weld's entry. So Weld Client wraps the update in a mixin: a failure
disconnects with "this server's content doesn't fit this Weld Client (mod `x`, item `y`)" and sets the bundle aside.
Nothing binds halfway (`build` throws before any map is applied). Most mistakes never get there: the allowlist,
limits and the durability rule are checked at read and on the server.

### Bugs we could cause

| # | Bug | Consequence | Test (step) |
|---|---|---|---|
| A0 | the client's items don't get `copy_of`'s components | flicker for stack sizes, food, tools (today) | A0's spike, then JUnit and dev-client check: an ender-pearl copy stacks to 16 (8a) |
| A1 | the server's components and the client's differ | flicker, wrong splits | unit test: patch = server components − `copy_of`'s − name and model; and once, a dev-client dump of the real components of every `copy_of` used, diffed against SteelMC's generated data (r3) (8a) |
| A2 | a stack size lowered below saved stacks | oversized stacks in chests | test SteelMC with a 64-stack of a 16-item; decide (8a) |
| A3 | light changed under saved light | patches until a block changes nearby | documented limit; open question 1 (8a) |
| A4 | a patch outside the allowlist, or failing to decode at join | broken items, or a crash at join | allowlist checked at read and on the server; the join mixin names the mod and item and sets the bundle aside; JUnit with a bad patch; dev-client test with a stackable sword copy refused at start (8a) |
| A5 | Weld's initializers break a singleplayer world or `/reload` | a world won't load | the patch is skipped without a joining `RegistryAccess`; dev-client test: open a singleplayer world with a bundle active (8a) |
| B1 | an old Weld Client gets format 3 | — | the handshake refuses it (`Handshake.java:107`); fake-client test (8a) |
| B2 | a server sends below its Minecraft line's floor | a new jar line refuses it | unit test: format = max(floor, features) (8a) |

### Open questions

1. ~~A2 and A3~~ Accepted as documented limits (8a build): a lowered stack size leaves saved bigger stacks as
   they are until moved, as vanilla does with a data pack; changed light shows once a block nearby changes.
2. ~~The first allowlist~~ What the builder methods set (8a build): `max_stack_size`, `max_damage`, `damage`,
   `food`, `consumable`, `damage_resistant`. More ids are added with the methods that need them.

**As built (8a):** the patch is the components a mod's settings changed (`ItemSettings::apply` returns them),
encoded when the bundle is built: some of SteelMC's encoders need the finished registry, so registration can't
encode every component to compare them. The start check builds them, so a failure stops the start. On the
client, the patch applies only while joining the Weld server whose content it is (its handshake said Ready);
singleplayer and other servers get the replay alone.

---

## 8e. Spike: WebAssembly in Weld Client (right after 8a)

A throwaway Fabric build, not merged. It runs right after 8a because it decides how much the data HUD (8d) must do
and the shape of 8f.

### Options (engines)

| Engine | Pros | Cons |
|---|---|---|
| **Chicory** (pure Java; Apache-2.0; interpreter plus ahead-of-time compilation to Java bytecode) | no native libraries, one jar for every OS; the JVM sandboxes it; Extism ships a Chicory-based SDK (r2) | slower than native engines **(the spike measures)**; core modules only **(unverified)**; stopping compiled code mid-loop **(unverified)** |
| wasmtime through JNI | the server's engine; fastest; fuel and epochs stop loops | a native library per OS and CPU; thin Java bindings; a native crash takes Minecraft down |
| GraalWasm (a library on a normal JDK) | fast after warm-up | large dependency **(unverified)**; warm-up per start |

Recommendation: **Chicory**, unless the spike shows it can't meet the budget.

### The shape: workers and draw lists (r1, r2)

A JVM thread can't be killed and compiled WebAssembly may not check for interrupts, so client code never runs on the
render thread. Each client part runs on a worker at tick or event rate (keys, payloads, ticks) and produces a
**draw list**; the render thread draws the latest finished list, swapped in through an atomic reference (no lock
shared with the render thread). A part that loops stalls only its worker: the worker is abandoned and the part
switched off. An abandoned worker may spin for the rest of the session, so at most two are abandoned per session;
after that, client code is off until a restart, with a message (r2).

### WIT on the client

If Chicory runs only core modules: (a) a small hand-written ABI behind the same Rust API; (b) the component model's
canonical ABI in Java (large); (c) a component-to-core adapter at build time **(unverified)**; (d) WIT kept as the
one description, client worlds limited to simple types, so wit-bindgen's core output plus a small Java subset of the
canonical ABI is enough (r1). The spike tries (d) first, then (a).

### What it measures (the budget)

- A worker producing a draw list of 20 elements: under 50 µs per update.
- Drawing a finished list on the render thread: under 20 µs; client-mod time on the render thread under 1 ms a
  frame with three mods.
- Instantiating a 1 MB module at join: under 200 ms.
- A looping part: detected and switched off within a second, with no frame-rate loss.

The result goes into this document (as-built) and decides 8d's scope and 8f's engine and ABI.

### Spike result (2026-12-19)

Chicory 1.7.5 (runtime, its runtime compiler, and its wasm parser: 505 KB in the jar; the compiler uses the ASM
that Minecraft already ships). The guests are Rust built for `wasm32-unknown-unknown`: a HUD of 20 elements (10 bars,
10 labels), in a hand-written layout (option a) and through wit-bindgen 0.46's core output (option d); a 926 KB
module of generated functions; a part that never returns. Measured in JUnit and in the dev client (a singleplayer
world, three HUD parts on their own workers at 20 Hz, drawn at the end of `Hud.extractRenderState`).

| Budget | Measured | Verdict |
|---|---|---|
| Update of 20 elements under 50 µs | compiled: (a) median 4.5 µs, p99 8 µs; (d) 6.5 µs, p99 22 µs. Interpreter: (a) 41 µs, (d) 240 µs | met, compiled only |
| Drawing under 20 µs per list, under 1 ms a frame with three mods | three lists (60 elements, 30 of them text): median 60 µs, p99 150 to 190 µs a frame; most of it is vanilla's text extraction | per frame met; per list at the median, over at p99 |
| A 1 MB module ready at join under 200 ms | parse about 300 ms + compile about 550 ms (150 ms from Chicory's compile cache), done once; then an instance from the compiled code 1.5 to 7 ms | met if parsing and compiling happen at game start, off the render thread |
| A looping part stopped within a second, no frame-rate loss | compiled code throws `ChicoryInterruptedException` within 1 ms of `Thread.interrupt()`; the watchdog switched it off with the frame rate unchanged. The **interpreter ignores interrupts**: its worker kept running | met, compiled only |

What it decides:
- **Engine: Chicory, always compiled** (`MachineFactoryCompiler`), never the interpreter: only compiled code is fast
  enough and can be stopped. Modules are parsed and compiled when the game starts (the bundle is installed then),
  on a worker, with the compiled classes kept by Chicory's `Cache` interface in Weld Client's folder, keyed by the
  module's hash; a join only builds instances.
- **Stopping a part**: the watchdog interrupts the worker and the part is switched off; workers no longer need to
  be abandoned, so the "at most two abandoned workers" rule stays only as a fallback (a worker that doesn't end
  within a second of the interrupt).
- **ABI: option (d) works**: wit-bindgen's core output plus about 20 lines of Java per shape (a `list<record>` with a
  string, `cabi_post_*` after reading). WIT stays the one description; client worlds keep to simple types. Whether
  Chicory runs components was not checked: (d) doesn't need it.
- **8d's scope**: code can produce a HUD within budget, so 8d's data templates stay as designed (no code download
  needed for a simple HUD), and 8f's client code draws through the same draw lists.
- Not measured: memory limits for a guest (Chicory's memory limits are to be set per instance in 8f), many mods at
  once, a slow machine.

---

## 8b. A creative tab per mod

### What exists today

Mods' items are in no creative tab. In 26.3, `CreativeModeTab.builder(Row, int)` needs a fixed row and column, and
`CreativeModeTabs` throws "Duplicate position" for two tabs in one place (both in the jar); vanilla's tabs fill
both rows and vanilla has no pages (r2).

### Options

1. **Fabric's item group API (`fabric-item-group-api-v1`)** (chosen, r2): it adds tab pages, so any number of mods'
   tabs fit. One more Fabric API module (Weld Client uses registry sync and networking today).
2. Vanilla's tab registry directly (r1): no room for more tabs without pages. Rejected (r2).
3. Adding items to vanilla's tabs by kind: later, as an option (`.tab("minecraft:food_and_drinks")`).

### Chosen design

`reg.creative_tab().icon("polished_ruby").name("Gems")` (optional; without it one tab named after the mod). Content
list (its own format, r3): `"tabs": [{"mod": ..., "icon": ..., "name": ..., "items": [...]}]`. Only Weld Client acts on it.
Creative players taking items send vanilla's "set creative slot" packet, which SteelMC handles
(`java.rs:102,175`); that it accepts modded items there is checked in game.

### Bugs we could cause

| # | Bug | Consequence | Test (step) |
|---|---|---|---|
| T1 | a tab names an item that isn't registered | the bundle is refused (all or nothing) | JUnit (8b) |
| T2 | the server refuses modded items from the creative screen | creative players can't take them | in-game test (8b) |
| T3 | tabs collide with another client mod's | a startup crash ("Duplicate position") | Fabric's pages place tabs; in-game test with a second mod's tab (8b) |

### As built (0.2.12 / 0.1.3)

- Every mod with items gets a tab, so any server with modded items sends format 4 (the default tab counts as
  used). Its items are the client entries in the mod's namespace; the default name is `mod.toml`'s `name`
  (generated `NAMES` for woven mods, the manifest for packages), else the id.
- In 26.3 Fabric's module is `fabric-creative-tab-api-v1` (`FabricCreativeModeTab.builder()`); Weld Client
  registers each tab as `<mod>:tab`.
- Tested: T1 in JUnit (Weld Client `TabsTest`) and Weld's unit tests; T2 in game (a ruby and a lamp taken from
  the Gems tab; the server's `clear ... 0` found the ruby); T3 in game with Weld's five mods' tabs beside
  vanilla's on Fabric's second page (no other client mod's tab was tried).

---

## 8c. Screens described by data

### What exists today

- SteelMC's menu system: `MenuBuilder::new(menu_type, container_id)` (`inventory/menu/builder.rs:488`), sections,
  `data_slot(initial)` (`builder.rs:773`), shift-click routes with a fill direction (`route`, `builder.rs:797-805`;
  `quick_move` falls back to the route table, `kind.rs:137-138`), and `MenuKind` with `click_menu_button`
  (`kind.rs:52-59`, no container lock passed), `slots_changed`, `removed`, `on_tick` (once per tick per viewer
  while open, `kind.rs:75-76`) and `still_valid`. `Player::tick_open_menu` calls `on_tick` and closes invalid menus
  (`player_handlers.rs:866-877`); changed slots and data slots are sent every tick (`player_handlers.rs:880`).
- `still_valid_block(world, pos, block, player)` checks distance (`kind.rs:153`).
- `player.open_menu(title, create)` (`player_handlers.rs:547`); vanilla's button click reaches
  `Menu::click_menu_button` after a container id check (`player_handlers.rs:242-254`).
- `Menu::removed` returns input sections and the carried item (`menu/mod.rs:152-156`).
- Menu types: `MenuType { key, slot_count }`, a registry open until frozen (`steel-registry/src/menu_type.rs`).
- 26.3's client (r2): the open-screen packet decodes the menu type as a registry id
  (`ByteBufCodecs.registry(Registries.MENU)`), so **an unknown menu type is a decode error and a disconnect**; data
  slots are read as shorts (`ClientboundContainerSetDataPacket`), so `i16` is the wire limit. `MenuType`'s
  constructor and `MenuScreens.register` are **private**; `BuiltInRegistries.MENU` is public.

### Options

1. **A registered menu type per mod screen, drawn from a layout in the bundle** (chosen). Buttons use vanilla's
   button-click packet, numbers vanilla's data slots: no new packets. Weld Client registers each type in
   `BuiltInRegistries.MENU` and its screen with `MenuScreens.register`, both reached through an **access widener**
   (Fabric Loom's standard way to open a private member, part of Weld Client's own build) (r2), which also opens
   the package-private interfaces `MenuType.MenuSupplier` and `MenuScreens.ScreenConstructor` they take (r3).
2. Fabric's screen handler API: its extended types replace vanilla's open-screen packet. Rejected (r1). Opening data,
   if a screen needs it, goes as a `weld:` payload just before the open.
3. Vanilla chest menus with a resource-pack background: no buttons or bars. Rejected.
4. Client code draws screens (8f): later; 8f may add drawing to a data screen.

### Chosen design

```rust
let polisher = reg.menu("polisher")
    .size(176, 166).background("example_gems:textures/gui/polisher.png")
    .slot("input", 56, 35).accepts_tag("c:gems").input()      // returned on close
    .slot("output", 116, 35).take_only()
    .player_inventory(8, 84)
    .shift_click("input", "player", Fill::Forward)
    .shift_click("output", "player", Fill::Backward)           // into the hotbar first, as vanilla's furnace
    .shift_click("player", "input", Fill::Forward)
    .inventory_hotbar_fallback()                               // inventory ↔ hotbar when nothing else takes it (r2)
    .progress("progress", 79, 34, 24, 17, "example_gems:polisher_arrow").max(60).towards_right() // (r2)
    .button("polish", 52, 60, 72, 20).label("Polish")
    .reach_from_block()
    .on_button(|ctx, button| { /* "polish": start */ })
    .on_tick(|ctx| { /* advance ctx.data("progress"), move items */ })
    .register();

ctx.player().open(polisher, "Ruby Polisher"); // from a block's on_used
```

Server (`weld_api`): `register` adds a `MenuType` (`slot_count` = slots plus 36) and keeps the layout; `open` builds
a `MenuBuilder` (input sections, routes with direction and the fallback, data slots) and a `WeldMenuKind`.
**Button clicks wait in the menu (r3):** `click_menu_button` (which has `&mut self` for exactly the menu the
container id names) records the button in the `WeldMenuKind` itself and returns; `WeldMenuKind::on_tick` first
runs the pending buttons (the mod's `on_button`, in order), then the mod's `on_tick`, with the
containers locked (`on_tick` receives a `ContainerLockGuard`, `kind.rs:76-81`), so a hook may move items. `still_valid` uses `still_valid_block` for a
block-opened menu and is false once the mod is switched off (F1). Items on close: SteelMC's own return.

**Order (r3):** a button runs at the menu's next tick, after any slot clicks that arrived in the same tick
(those are Serialized and handled at once, `java.rs:214-224`). So "press Polish, then shift-click the output"
within one tick sees the output before the polish; mods treat buttons as requests for the next tick. Button ids
are checked against the layout before they're recorded.

**A press just before closing (r4):** `Menu::removed` returns the carried item and the input sections *before* it
calls the kind's `removed`, which gets no container lock (`inventory/menu/mod.rs:156-171`, `kind.rs:42`). So Weld
weaves a `head` insert into `Menu::removed` that, for a `WeldMenuKind`, runs the pending buttons under
`behavior.lock_all_containers()` (`behavior.rs:112`) before anything is returned, **only if the menu is still
valid and its mod is on** (a menu closed because its block broke, the player walked away or the mod was switched
off drops its pending buttons, F1). On death or disconnect pending buttons are dropped too; SteelMC then drops or
returns the items as it does for vanilla menus.

**Moving items, both forms the same (r3, r4):** slot writes in menu hooks are applied **at once, under the
menu's lock**, for woven and package mods alike (menu slots don't trigger other hooks, so the world writes' deferral
isn't needed). Hooks get `count(slot)`, `remove(slot, n)` (returns how many were removed; the items are gone, never
handed to the mod), `insert(slot, stack)` (returns what didn't fit) and `move(from, to, n)` (all or nothing), so a
mod can check the output's space before using the input. **A trap keeps the moves already done** (each move is
atomic, the hook as a whole isn't); mods order their moves so any prefix is safe (r4).

**Locks inside menu hooks (r4):** the container locks are non-reentrant mutexes (`inventory/lock.rs`), and a menu
with the player's inventory holds that one too (`builder.rs:989,1043`). So slot and data-slot calls work only
through the guard lent to the hook (the `lent` pattern of `HostHeldItem`, `package.rs:1244`), never by locking
again, and every other effect from a menu hook (open a menu, set HUD values, give an item, world writes) is
**queued and applied after the hook returns**, as `give` already is. That also keeps the lock order one way
(container locks, then the mod's lock, `hooks.rs:975`).

Bundle (its own format): `weld/menus.json` in registration order: size, background (a plain texture), slots (position,
`accepts`, `take_only`, `input`), player inventory position, shift-click routes (with direction) and the fallback,
the data-slot count, progress bars (data slot, max, sprite, direction), buttons, title position. Weld Client's
generic menu predicts shift-clicks from the same routes and accepts only the slots' `accepts`.

**Ids:** the content list gains `vanilla_menu_types` (as `vanilla_blocks` and `vanilla_items`, `bundle.rs:142-144`);
`ContentRegistrar.Counts` checks it, and the final menu ids are checked after loading, as for blocks and items.

### Performance

As vanilla's menus, plus one `on_tick` call per open Weld menu per tick (about 0.2 µs woven, 1-2 µs in a package,
from 7a/7b); a click costs recording the button in its menu. Measured in the step.

### Bugs we could cause

| # | Bug | Consequence | Test (step) |
|---|---|---|---|
| M1 | menu types numbered differently, or shifted by another client mod | disconnect (unknown id) or wrong screen | `vanilla_menu_types` and the after-load id check; JUnit; in-game test with two mods' menus (8c) |
| M2 | slot or data-slot count differs | desyncs; an out-of-range data slot throws on the client | unit test: counts equal the layout's; Weld Client checks both (8c) |
| M3 | a button click for a closed or different menu | a hook on the wrong menu | SteelMC's container id check; pending buttons live in their own menu; unit test (8c) |
| M8 | a press just before close is lost, or runs after the items were returned, or runs for an invalid menu | a lost polish, one with no input, or a dead mod acting | the `head` insert in `Menu::removed`, only for a valid menu with its mod on; unit tests for close, block broken, out of reach, mod off (8c) |
| M9 | a Weld menu opened for a player without the bundle, or the flag never set | disconnect, or Weld menus never open | the handshake runs whenever there's a bundle; only *Ready* sets the flag; `open()` returns false without it; fake-client tests with and without Weld Client and `require_companion = false` (8c) |
| M4 | items left in a Weld menu on disconnect or death | lost or duplicated | SteelMC's `removed` with input sections; in-game disconnect test (8c) |
| M5 | a layout outside the screen or with overlapping slots | broken screen | checked at read (bundle refused) (8c) |
| M6 | the client predicts a slot or shift-click the server refuses | flicker | `accepts`, routes, direction and fallback shared in the layout; unit and in-game test (8c) |
| M7 | a block-opened menu usable from afar | reach exploits | `still_valid_block`; unit test (8c) |
| P1 | button or key events pile up | memory, a burst of hooks | pending buttons capped per menu (8), key events coalesced per key (8d); unit test (8c, 8d) |
| F1 | a switched-off mod's menus, HUD or keys keep acting | a dead mod still acts | `still_valid` false, HUD hidden, events dropped; unit test (8c, 8d) |

### Open questions

3. ~~Screens hold items only while open until block entities (step 9).~~ Yes (Sjims, 2026-12-19).

### As built: 8c-1, the server in the woven form

`weld_api/src/menus.rs`. Differences from the design above:
- **Every screen slot is returned on close**, not only `.input()` ones (there's no `.input()`): with nothing
  kept between openings, an output left in the slot would otherwise be lost.
- Opened with `ctx.open_menu(menu, title)` on `UseContext` (no `ctx.player()` object yet); it returns false
  without Weld Client, for a switched-off mod, or for a screen that didn't register.
- `shift_click(from, to, fill)` has a sibling `shift_click_any(from, &[to...], fill)`; one route per source
  (SteelMC panics on overlapping sources, so it's checked at registration). "player" names the whole
  inventory; with the fallback, its routes' targets come first, then the other half (vanilla's crafting table).
- **Who has Weld Client (M9):** the handshake state lives on the connection, which the player object can't see,
  so a `before` hook on `queue_player_join` in `finish_configuration` records the player's UUID when the
  handshake ended *Ready*; `player_left_event` forgets it.
- `MenuContext`: `item`, `count`, `remove`, `insert` (returns what didn't fit), `move_items` (all or nothing),
  `data`/`set_data` (clamped to 0..max), `pos`, `world` (queued), `tell_player`, `player_name`. A slot or bar
  name the layout doesn't have panics, which fails the mod like any hook mistake.
- Checked at registration (M5): size 1 to 256, every part inside, slot squares (18 px) and the inventory
  (162 x 76) not overlapping, names unique and a-z0-9_, tags and items exist, max 1 to 32767, at most 64
  buttons, routes to known parts and never to themselves.
- Tested in `menus/tests.rs` (8 tests): M2, M3, M5, M7, M8 (a press before close, and dropped when invalid),
  P1, F1, slot moves. Not yet: M9 with fake clients (8c-2, with the bundle), M1, M4, M6 (in game, 8c-4).

### As built: 8c-2, bundle format 5 and Weld Client's screen

- The screens go in `weld/content.json` (`vanilla_menu_types`, `menus`), not a file of their own: one list,
  one hash, one check. Left out when no mod has a screen, so older formats are unchanged.
- **Positions are where items are drawn**, as in vanilla's menus (the furnace's input at 56, 17; the inventory
  at 8, 84), so vanilla's numbers can be copied; the 18-pixel square starts one pixel up and left.
- Weld Client registers a `MenuType` per screen in the server's order and draws it with one `WeldScreen`,
  through an access widener (`weld_client.classtweaker`: MenuType's constructor, `MenuScreens.register`).
  With no background it draws a plain panel in vanilla's colours with `container/slot` squares. It refuses
  the bundle when another mod added menu types first (M1), and checks every id after the game loads.
- `WeldMenu` builds the slots and data as the server does, and `ShiftClicks` mirrors SteelMC's routes (the
  first target that takes anything wins), so the client predicts the server (M6); the server corrects it.
- Tested: Weld's bundle test (format 5); JUnit `MenusTest` (M2, M5, M6's ranges). M9 with the fake clients
  (`tests/companion/fake_client.py`, new scenario `ready_joins`): only a client that ended the handshake
  *Ready* and joined is marked; one that stops after the handshake, a plain client and a mismatch are not.

### As built: 8c-3, the WebAssembly form (WIT 0.1.9)

- `registrar.menu-builder` records the calls; the server replays them onto the woven `reg.menu(..)`, so both
  forms get the same checks. `register` returns the mod's own screen number (its n-th screen), which
  `use-context.open-menu` takes; the screen opens when the hook returns (false at once without Weld Client).
- `hooks.menu-context` and the exports `call-menu-button` / `call-menu-tick`. A hook works on a copy of the
  screen's slots and progress values, put back when it returns (the menu's container stays locked during the
  call, so nothing else can change them meanwhile). A slot or bar name the screen lacks fails the hook.
- `weld-mod` has the same `menus` module as woven mods (`MenuBuilder`, `MenuContext`, `ModMenu`, `Fill`).
- Tested: `hello_wasm` has a polisher screen, opened with an emerald; a package test presses its button and
  ticks it through WebAssembly (the emeralds come back on close, the bar's value is right).

### As built: 8c-4, the Ruby Polisher

- Example Gems: `ruby_polisher` (a block drawn with the smithing table's textures) opens the polisher; a
  `polished_ruby` comes out. No background texture (the plain panel), the furnace's arrow sprite.
- Tested in game by Sjims (Weld Client 0.1.4): the screen, shift-clicks, polishing, items back on close, a press
  just before closing, walking away, breaking the block, disconnect and death (M4, M6). 8c is done.

---

## 8d. HUD elements and keys

### What exists today

- Nothing draws a mod's HUD. 26.3's HUD builds a render state each frame (`Gui.extractRenderState`) (r2).
- Play-phase custom payloads reach `Player::handle_custom_payload`, empty today (`player/mod.rs:825`), scheduled
  Exclusive. Weld's own payloads so far are configuration-phase (`companion.rs:7-9`).
- 26.3's keys (r2): `KeyMapping(name, type, key, Category)` is public, a mod's category comes from
  `KeyMapping.Category.register(Identifier)`, `Options.keyMappings` is a public final array built when the options
  load, and `KeyMapping.MAP` lists several mappings per physical key (so a mod key on a vanilla key fires both).
  `KeyMapping.releaseAll()` releases every key (vanilla calls it when a screen opens).

### HUD: chosen design (templates, r1)

```rust
let bar = reg.hud("polish_bar").bar("example_gems:hud/polish_bar").at(Anchor::TopCenter, 0, 20);
let note = reg.hud("polish_note").text(64).at(Anchor::BottomCenter, 0, -60);   // up to 64 characters

ctx.player().hud().set(bar, 0.4);
ctx.player().hud().set_text(note, "Polishing…");
ctx.player().hud().hide(note);
```

- Content list (8d's format): `"hud": [{"id", "kind": "bar" | "text" | "icon", "sprite", "anchor", "x", "y",
  "max_chars"}]`. Sprites are GUI sprites under `assets/<mod>/textures/gui/sprites/`; the bundle check confirms each
  exists.
- `weld:hud` payloads carry `(template index, value or text, visible)`; handled only in the play phase (dropped
  with a log line otherwise).
- **Server-side state (r2):** the server keeps each player's last value per template, sends only changes, and
  resends all visible values when the player joins. A respawn or a dimension change keeps them (the player hasn't
  left); leaving clears them on the client.
- Weld Client draws visible templates each frame through Fabric's HUD element API (`fabric-rendering-v1`)
  **(unverified for 26.3)**, else a mixin into `Gui.extractRenderState`.
- Kept as alternatives: vanilla's boss bars and action bar (for mods that must work without Weld Client, later);
  client code drawing (8f).

### As built: 8d-1, the HUD on the server

`weld_api/src/hud.rs`. `reg.hud(name).bar(sprite)` / `.text(max_chars)` / `.icon(sprite)`, `.at(Anchor, x, y)`
(nine anchors, top left by default). Differences from the design:
- **`ctx.hud()`** on the hooks that have a player (`UseContext`, `MenuContext`, the break, broken, placed and
  joined events; key hooks in 8d-2), not `ctx.player().hud()`: hooks have no player object.
- `set(bar, value)` for bars (0 to 1), `set_text(note, text)` for texts (cut to `max_chars`), `show(icon)` for
  icons, `hide(any)`. Using the wrong one on a template fails the hook, like a wrong slot name.
- Values are kept per player UUID after they leave (until the server stops), so a relog shows them again (H5);
  only changes are sent, and nothing goes to a player without Weld Client or for a switched-off mod.
- `weld:hud`: a VarInt template index (all mods' templates in registration order), then 0 hide, 1 a bar
  (f32), 2 a text (string), 3 show. Written raw like vanilla's custom payloads.
- Checked at registration: exactly one kind, a valid name and sprite, text 1 to 256 characters, offsets within
  4096 pixels. Whether the sprite exists is checked when the bundle is built (8d-3, H4).
- Tested (`hud/tests.rs`): registration and its errors, the payload bytes, change-only sending and values
  kept for a relog. Not yet: sending to a real connection (8d-3, with the client).

### As built: 8d-2, keys on the server

`weld_api/src/keys.rs`. `reg.key(name).name(..).default_key(..).on_pressed(..).on_released(..).register()`;
the name defaults to one made from the id (`show_time` is "Show time"), the default key to none
(`key.keyboard.unknown`). Key hooks get a `KeyContext` (player name and id, position, `tell_player`, `give`,
`world()`, `hud()`).
- Default key names are checked at registration against vanilla's names (K5), and again by Weld Client.
- `weld:key` is a VarInt key index (all mods' keys in registration order) and a byte, 1 pressed or 0 released,
  read strictly (K2). The `head` hook on `Player::handle_custom_payload` takes only `weld:` channels, and drops
  them from players without Weld Client (K3).
- **Coalescing, refined:** each key keeps a short queue (up to 4) of changes; an unchanged state is ignored
  (K7), one change per key runs each tick (K1), and when the queue is full the newest state still wins, so a
  release is never lost (K6). Unlike "latest state only", a tap that arrives in one bunch still runs as a press
  and then a release.
- A dead player's events are dropped and their held keys released in the tick; leaving releases held keys
  (their `on_released` runs) before the player is forgotten.
- Tested (`keys/tests.rs`): registration and its errors, key names, the payload, the queue and the tick's
  changes. Not yet: real presses (8d-3 and 8d-5).

### As built: 8d-3, bundle format 6 and Weld Client

- Content list: `"hud": [{"id", "kind", "sprite" | "max_chars", "anchor", "x", "y"}]` and `"keys": [{"id",
  "name", "default", "category"}]`, written only when there are any (format 6). A key's category is its mod's
  creative tab name, else its id in title case. Weld Client names them itself in its content pack's language
  files (`key.<mod>.<name>`, `key.category.weld_client.<mod>`), as it does blocks and items. (A first try put
  them in the bundle under a `weld` namespace; the content pack only offers its mods' namespaces, so the
  Controls screen showed the raw keys.)
- **Sprites (H4)** are checked in the start check, not when the bundle is built: a mod's sprite in its own
  namespace needs its `assets/<mod>/textures/gui/sprites/<path>.png`, or the server doesn't start. Vanilla's
  sprites aren't checked.
- Weld Client: both Fabric modules exist for 26.3, as `fabric-rendering-v1` (`HudElementRegistry.addLast`)
  and **`fabric-key-mapping-api-v1`** (`KeyMappingHelper`, the module's 26.3 name), so no mixins were needed
  for them. `HudOverlay` reads `weld:hud` strictly (H3) and draws; `Keys` registers at startup, sends held
  states each client tick, releases what it sent when the player object changes (respawn, dimension), and
  keeps bindings in `config/weld-client/keys.json`, written after every options save (an `Options.save`
  mixin) and applied once the game has loaded (K4). A default on a vanilla key logs a warning.
- Tested: the bundle test (`huds_and_keys_are_written_and_raise_the_format`), Weld Client's JUnit
  (`HudKeysTest`: checks, payload reading, placement, held states).

### As built: 8d-4, the WebAssembly form (WIT 0.1.10)

- `registrar.hud-builder` (bar, text, icon, `at(anchor, x, y)`, register) and `registrar.key-builder` (name,
  default-key, on-pressed, on-released, register); `hooks.key-context` and the export `call-key`.
- **One `set-hud(hud, hud-value)` per context** (use, menu, key, break, broken, placed, joined), with
  `variant hud-value { hide, bar(f32), text(string), show }`, instead of a lent HUD resource: checked when
  called (a wrong kind or number is misuse and fails the hook), applied when the hook returns.
- A package's HUD numbers count its own elements (`hud::of_mod`), as its screens do.
- Tested: `a_packages_key_runs_its_hooks_in_the_package` (hello_wasm's key gives an emerald and sets its bar).

### As built: 8d-5, ruby sense, and what the in-game test changed

- Example Gems: hold K to sense ruby ore within 8 blocks (a bar for the nearest, a line counting them).
- **`on_held(every, hook)`** (WIT 0.1.11): the test showed a reading taken only at the press feels stuck, so
  keys gained a hook that runs every `every` ticks while held (1 to 1200; the first `every` ticks after the
  press). Ruby sense refreshes every 10 ticks.
- **Relog bug:** leaving with a key held showed its HUD again at the next join. The leave event forgot the
  player's Weld Client before releasing their keys, so `on_released`'s `hide` wasn't recorded. Keys are now
  released first.
- Tested in game by Sjims (2026-12-19): the HUD, holding and releasing, screens releasing keys, the names and
  category in Controls, a rebind kept across a restart, and a relog with the key held.

### Keys: chosen design (r1, r2)

```rust
reg.key("show_time").name("Show polishing time").default_key("key.keyboard.k")
    .on_pressed(|ctx| { /* ctx.player() */ })
    .on_released(|ctx| { /* optional */ });
```

- Content list (8d's format): `"keys": [{"id", "name", "default"}]`; default names checked against vanilla's key
  names at read. One category per mod, registered as `weld_client:<mod>` (r3): `Category.register` throws
"already registered" on a duplicate, so a namespaced id keeps another client mod's category from crashing startup.
Weld Client gives each category its mod's display name (else the raw translation key shows), and the bundle check
confirms each mod id is a valid identifier path (r4).
- Registered at startup through Fabric's key binding API (`fabric-key-binding-api-v1`) **(unverified for 26.3)**,
  which adds keys to `Options.keyMappings`; otherwise a mixin on the options' key list. A default on a key vanilla
  uses gets a warning in Weld Client's log (both would fire).
- **Held state, not presses (r2):** each client tick Weld Client reads `isDown()` for its keys and sends a change
  only (`weld:key`: index, pressed); vanilla's `releaseAll` when a screen opens therefore reaches the server as a
  release. Events are coalesced to the latest state per key; a release is never dropped. Death and loading screens
  release keys on the client too (vanilla's `releaseAll`), and the client forgets its last-sent states at a respawn
  so a key still held afterwards is sent again (r3). Key events from a dead player are dropped until the respawn
  (r4). The server keeps each player's key states, **ignores an event
  that doesn't change the state** (so `on_released` can't fire twice), and releases every held key on disconnect.
- The server reads `weld:key` in a `head` injection on `Player::handle_custom_payload` that handles only `weld:`
  channels, stores the new state (coalesced per key, P1), and the player's tick calls the hooks.
- **Rebinds (r1):** vanilla saves bindings to `options.txt` from the keys registered at that start, so a start with
  another server's bundle would drop this server's rebinds **(likely)**. Weld Client keeps its own `keys.json` per
  key id and applies it at registration.

### WIT for package mods (r2)

Package mods get the same through `weld:api` (a patch version while on 0.1):
- Registration: `menu-builder`, `hud-builder`, `key-builder`, item component setters, `creative-tab`.
- Hooks (exports, looked up by name as today): `menu-button(menu, player, button)`, `menu-tick(menu, player)`,
  `key-changed(key, player, pressed)`.
- Calls inside those hooks: read and write a menu's data slots, `take`/`put`/`move` on its slots (applied at once
  under the lock, as for woven mods, r3), open a menu, set HUD values. World writes keep their own rules (wasm.md).
- A trap in a menu hook follows `on_mod_failure` and closes the menu (F1 path).

### Bugs we could cause

| # | Bug | Consequence | Test (step) |
|---|---|---|---|
| H2 | HUD values touched off the main thread | a race while drawing | receivers on the main thread; JUnit of the state (8d) |
| H3 | a payload with a template index the client doesn't have, or text over its limit | an exception in the handler | read strictly, ignored with a debug line; JUnit (8d) |
| H4 | a sprite outside the GUI atlas or missing | a missing-texture square | bundle check (refused) (8d) |
| H5 | a relog shows no HUD until the mod sends again | stale HUD | the server resends on join; fake-client test (8d) |
| K1 | a flood of key events | hook bursts | changes only, coalesced per key (P1); unit test (8d) |
| K2 | a key index outside the list | a panic | read strictly, ignored; unit test (8d) |
| K3 | another payload hits the head hook, or `weld:*` from a player without the bundle | swallowed packets, or hooks for a client that can't have keys | only `weld:*`, and only from players with the flag; unit test (8d) |
| K4 | rebinds lost after another server's bundle | players rebind again | Weld Client's `keys.json`; in-game test across two bundles (8d) |
| K5 | an unknown default key name | an exception at startup | checked at read (bundle refused) (8d) |
| K6 | a release lost, or never sent (a screen opened) | the server thinks a key is held forever | releases never dropped; `isDown` each tick; released on disconnect, death, dimension change; unit and in-game test (8d) |
| W1 | a package's menu hook traps mid-way | moves done so far stay | each `move` atomic, no items handed to the mod; documented; `on_mod_failure` closes the menu (items returned); unit test with a package (8c, 8d) |
| W2 | a host call inside a menu hook locks a container already held | the player's thread deadlocks | slot calls only through the lent guard; other effects queued until the hook returns; unit test calling `give` and `open` from `on_tick` (8c) |
| K7 | `on_released` twice, or a held key never re-sent after a respawn | hooks run twice; a stuck "not held" | the server ignores unchanged states; the client resets at respawn; unit and in-game test (8d) |

---

## 8f. Client code

A mod's own code, Rust compiled to WebAssembly, running in the player's game: for what data can't say (a sparkle
when a polish finishes, a reading that animates, a key that answers before the server does). Built on the 8e spike
(Chicory, compiled, workers and draw lists, WIT through wit-bindgen's core output).

### What exists today

- **Mods are built** two ways: woven mods are crates compiled into the server (`src/weave.rs`, their assets embedded
  as `crate::mods::ASSETS` by `src/generate.rs:108`); packages are `.weld` zips built by `weld mod build`
  (`src/package.rs:46`: `mod.toml`, `mod.wasm`, `assets/<id>/...`), read again by the server
  (`weld_api/src/package.rs:179`).
- **The bundle** (`weld_api/src/bundle.rs:92`) holds the content list and every mod's assets; its SHA-256 is its
  identity, checked at every join. A client part travels inside it, so C3 (client and server parts out of step) is
  closed by the hash: a client only plays with exactly the server's bundle.
- **The join** (`weld_api/insert/steel_login.rs`): in configuration the server sends `weld:hello` and a ping, then
  waits for `weld:hello_reply`. Configuration runs under SteelMC's 30 s login deadline
  (`steel-login/src/handlers/login.rs:254`, `tcp_client.rs:64`; `send_bundle` lifts it only while sending), with
  no keep-alives (play only, `steel-core/src/player/connection/java.rs:490`); the game drops a connection after
  30 s without a packet (`Connection`'s `ReadTimeoutHandler(30)`, in the 26.3 jar). Weld Client replies from its
  receiver on the network thread (`Handshake.java`), so the reply always beats the game's own pong; a pong first
  means "no Weld Client" and a kick (`insert/steel_login.rs:176`). (r1 review: a held reply breaks both.)
- **Weld Client** registers the started bundle's content at game start (`WeldClient.onInitialize`); HUD elements
  and keys are data (8d); screens are data (8c), drawn by `WeldScreen`.
- **The 8e spike** (branch `spike-8e` in weld-client, never merged): `SpikeClientCode.java` has the worker, the
  watchdog and a draw list read from guest memory; budgets met with compiled code only.

### What a client part can do (and not)

| Can | Can't |
|---|---|
| draw into its mod's HUD layer and into its mod's open screens (a draw list each) | touch files, the network, the OS, other mods' parts (no WASI at all: C5) |
| react to its mod's keys (the same press the server gets, with no round trip), messages from its server part, its screens opening and closing, ticks it asks for | run on the render thread or the client thread |
| read a snapshot of the player: position, rotation, health, food, held item, selected slot, the open screen if it's one of its mod's, game time | read the world's blocks or entities (later: see open question 3) |
| send messages to its server part | send anything else, or move the player |

### Options

**Where the question is asked** (a "no" disconnects: Sjims, 2026-12-19):
1. **Leave, ask, reconnect** (chosen, r1 review): on a `weld:hello` whose content has code the player hasn't
   trusted, the client leaves at once (before replying) and shows the question in place of the disconnect screen.
   **Run it** saves the trust and reconnects (`ConnectScreen.startConnecting`); **Leave** goes back to the server
   list. No server change, no protocol change; a "no" never enters the world. Costs one reconnect, the first time.
2. Hold the reply in configuration until the player answers (the first draft): SteelMC's 30 s login deadline
   and the game's pong (which would then beat the reply and read as "no Weld Client") break it; fixing both needs a
   new status, an answer payload, keep-alives in configuration and a handshake protocol bump. Rejected.
3. In play, right after the join: the player stands in the world with the question open, and the server's part
   may already be sending messages. Rejected: a "no" should never enter the world.
4. When the bundle is downloaded: the code may change on a later download; the question must follow the code.
   Rejected.

**The API's shape:**
1. **Handlers registered in `init`, events dispatched by name** (chosen): `init` registers closures for keys
   ("sense"), message channels, screens, ticks; Weld Client calls one export per event. Close to the server API.
2. A `tick()` the guest polls everything from: simpler host, but every part runs every tick, idle or not.
   Rejected: the budget is per call, and most parts are idle most ticks.

**Draw lists:** returned from each call (the spike) or set through imports. **Set through imports** (chosen):
`set-hud(list<element>)` / `set-screen(list<element>)` read a list from guest memory with no allocation on the guest's
side and no `cabi_post`; a call that sets nothing leaves the last list up.

**Messages between the parts:** one payload type `weld:mod` (body: mod index, channel, bytes) (chosen), or a payload
type per channel registered from the bundle. One type is enough, is registered once at startup, and the server's
payload hook (`keys::weld_payload`) already takes every `weld:` channel.

### Chosen design

**Building.** A mod with client code names its client crate in `mod.toml`:

```toml
[client]
crate = "client"                       # a folder with a cdylib crate depending on `weld-client-mod`
source = "https://github.com/..."      # optional: shown in the question
```

`weld mod build` (packages) and the weave (woven mods) build it for `wasm32-unknown-unknown` (a core module, no
WASI; its own cargo run, since packages build `wasm32-wasip2`), linked with `-C link-arg=--max-memory=67108864`
(Rust declares no maximum by default, and a dependency can't add link arguments), and check it (C5, C11): imports
only functions of `weld:client/host@0.1.0` (no memory, table or global imports); no `start` section (it would run
at instantiation); one memory, not shared, with a declared maximum of at most 64 MiB; tables at most 65,536
entries, at most 100,000 functions and 10,000 globals (tables are Java arrays, outside the memory cap);
only the WebAssembly features on an allowlist (Rust's defaults for the target: multi-value, reference types, bulk
memory, sign extension, mutable globals, non-trapping float-to-int). Anything else refuses the build. It goes into the package as
`client.wasm` / embed it as `crate::mods::CLIENT_CODE` (the weave builds it only for mods with `[client]`, so
servers without client code need no `wasm32-unknown-unknown` target). The server checks a package's `client.wasm` again at load
(the same checks, size at most 8 MiB), and Weld Client checks it a third time. The bundle carries it at `weld/code/<mod>.wasm`; the content list gets a `code` list
(bundle format 7): `{ mod, name, version, source, sha256, size }`.

**The crate** `weld-client-mod` (in `crates/`, like `weld-mod`):

```rust
weld_client_mod::main!(|c: &mut Client| {
    c.on_key("sense", |ctx, pressed| { ... });
    c.on_message("polished", |ctx, bytes| { ctx.screen().sparkle_at(...) });
    c.on_screen("polisher", |ctx, open| { ... });
    c.on_tick(2, |ctx| { ... });                 // every 2 ticks, only while registered
});
// ctx: player() (the snapshot), hud() / screen() (draw lists), send(channel, bytes), log(text)
```

Names (keys, screens) are the ones the mod registered on the server; an unknown one stops the part at `init` with
the name in the log (the content list has them all).

**WIT** `weld:client@0.1.0`, kept to simple types (8e's finding). The imports are an interface, `host`
(`world client { import host; export ...; }`), so wit-bindgen imports them from `weld:client/host@0.1.0` rather
than `$root` (r2 review):
- exports: `init()`, `on-key(key: u32, pressed: bool)`, `on-message(channel: string, data: list<u8>)`,
  `on-screen(screen: u32, open: bool)`, `on-tick()`.
- imports (`host`): `player() -> player-state` (a record of numbers only: the held item is its registry number,
  `u32`, the same on client and server; so no string goes into the guest from an import),
  `set-hud(group: u32, anchor, x: s32, y: s32, list<element>)` (up to 8 groups, each placed like an 8d element),
  `set-screen(list<element>)`, `send(channel: string, data: list<u8>)`, `log(text: string)`,
  `subscribe-key(name: string) -> u32`, `subscribe-screen(name: string) -> u32`, `tick-every(ticks: u32)`.
- `element`: `rect(x, y, w, h, argb)`, `sprite(id, x, y, w, h)` (a GUI sprite in the bundle or vanilla's),
  `text(x, y, argb, string)`, `item(id, x, y)`. HUD coordinates are from the group's place; screen coordinates
  are from the screen's top-left, as 8c's layouts.

Only `on-message` carries a string and a list *into* the guest; it needs the guest's `cabi_realloc` called from
Java: not covered by the spike **(unverified; 8f-4 checks it first, with a JUnit guest)**. Strings the guest passes
out (`subscribe-key`, `log`, draw lists) are read from its memory, as in the spike.

**Weld Client: checking and compiling, once, in one place** (r1, r2 review). `CodeCheck.checkAndCompile(bundle)`
checks each `weld/code/<mod>.wasm` (the build's checks) and compiles it (`MachineFactoryCompiler` with
`withInterpreterFallback(FAIL)`: a function too large for the JVM refuses the module instead of quietly running in
Chicory's interpreter, which ignores interrupts and so could never be stopped; r2 review). A module that fails
refuses the whole bundle (all or nothing, like the content), with the mod named. Every path runs it off the network
and client threads, after the client has left (compiling up to 32 MiB can outlast the 30 s the server and the game
allow a quiet connection; r2, r3 review). The order of steps on each path (r3 review):
- **Download:** chunks → `bundle_end` → the client leaves at once with the install screen (below) → on the store's
  thread: write the temporary file → content checks → `checkAndCompile` → move into `bundles/` → `makePending` →
  `evict`. A refusal deletes the temporary file, so a refused bundle is never on disk to be retried at every join.
- ***Cached*** (a zip already stored, maybe from before 8f, or its compiled code gone): reply *Cached* and leave at
  once with the install screen → on the store's thread: `checkAndCompile` → `makePending`. A refusal deletes the
  stored zip.
- **Game start** (the started bundle): the loader thread parses each module and runs the **checks every start**
  (cheap, and a Weld Client update that tightens a check then applies to code compiled before it; r3 review), then
  loads the compiled code, compiling on a miss. A check or `FAIL` refusal sets the bundle aside; a failure that may
  not repeat (an I/O error, out of memory) only turns client code off for this session.
- **A game closed mid-way:** before the move, only a temporary file is left (`*.part` files are swept at startup);
  after it, the next join takes the *Cached* path, which compiles again.
- **The same server joined again while installing:** a set of hashes being installed; a hello for one leaves with
  "Still installing this server's content".

Compiled code is kept by Chicory's `Cache` (keyed by Chicory itself, by the module's digest) in a folder named for
Chicory's version and the compile options (`code-cache/chicory-1.7.5-fail/`), so an update never loads old classes.
Weld Client's cache writes a temporary file and moves it into place; when Chicory fails to load an entry (it does so
itself, inside `compile()`), Weld Client deletes the entry and compiles again without the cache. An entry is pruned
when no stored bundle uses its module any more (one mod's module can be in several servers' bundles), in `evict` and
`removeReplaced`.
Compiling translates the module and runs none of its code. `weld mod build` warns about very large functions
(the likely `FAIL` cases), since it can't run Chicory itself.

**Weld Client: loading at game start.** For the started bundle, a loader thread parses each module and loads its
compiled code from the cache (about 0.45 s a MB: parsing 0.3 s, the cache 0.15 s; a cache miss checks and compiles
again). Nothing is instantiated. A part still loading at
the join starts when it's ready; its events wait in its queue meanwhile.

**Weld Client: the question** (asked at install when it can be, else at the join; r2 review).
- **The install screen:** the client has left, so the screen comes from the same `createDisconnectScreen` mixin, with
  a flag set in `onEnd` or on the *Cached* path. It shows "Installing this server's content…" and follows the store
  thread's result: the refusal and its reason, or "Installed, restart Minecraft" with the question below. Back before
  it finishes leaves the work running; the question is then asked at the join.
- **At install:** a download or a *Cached* switch with code: the "Installed, restart Minecraft" screen also asks: the mods (name,
  version, source link through vanilla's link-confirm screen), what code can and can't do (the table above, a line
  each), **Run it** / **Don't run it**. Run it saves `{ mod id: sha256 }` for the server; either way the install
  stands (a "no" is asked again at the join).
- **At the join:** on a `weld:hello` that would answer *Ready*, the mods with code are compared with
  `config/weld-client/code-trust.json` (`{ server address: { mod id: sha256 } }`). All trusted with the same hash →
  *Ready* at once. Otherwise (a "no" at install, or changed or new code) the client leaves at once, without
  replying, and shows the question instead of the disconnect screen: a mixin on
  `ClientCommonPacketListenerImpl.createDisconnectScreen` (protected, called from `onDisconnect`) returns the
  question when a flag set in `onHello` just before `sender.disconnect` says so. The flags are `volatile`, consumed
  when read, and cleared at `ClientConfigurationConnectionEvents.INIT` (as `joining` is), so a stale one never
  replaces the screen of a later disconnect or a transfer. **Run it** saves the trust and
  connects again (`ConnectScreen.startConnecting`); **Leave** (and Esc) goes back to the disconnect screen's
  parent. A "no" isn't saved (the next join asks again; nothing to undo). The pong can't come first: the game
  answers the ping on the client thread, after the receiver has closed the connection.
- **The address** (r2 review): after a transfer the game keeps the first server's `ServerData`, so its `ip` names
  the wrong server. A mixin on `ConnectScreen.connect` (private, called by `startConnecting`, which `handleTransfer` uses
  too) records the `ServerAddress` really connected to and the `TransferState`, kept with the connection and cleared at
  `INIT` when the connection isn't the recorded one. The key is the host in lower case, ":" and the port. It keys
  the trust, and **Run it** reconnects there with the same `TransferState` (a transfer's cookies kept). It also fixes
  `Handshake.rememberServer`, which has the same mistake; entries under the old key (no port) are moved on first
  read. A join with no recorded address (Realms connects through its own screen) offers **Leave** only.

The server sees a client that left during configuration: nothing to change there.

**Weld Client: running.** At *Ready* each part gets its queue (so a message sent at the join waits there), and
its own worker thread, which instantiates it from its compiled code (never on the client thread: instantiation runs
data segments; with no `start` section, nothing else), with memory capped at its declared maximum (64 MiB at most)
and 256 MiB for all parts together (a bundle whose parts declare more is refused at download). Then `init` runs. Events:

```
client tick (END_CLIENT_TICK, client thread):
    snapshot = PlayerState.of(mc)            // once, shared; an immutable record
    for part in running parts:
        for key changes of its keys:  part.queue(Key(id, pressed))
        if part's screen opened/closed: part.queue(Screen(id, open))
        if part.ticks due:            part.queue(Tick)
        part.snapshot = snapshot              // volatile; player() reads it
network thread: weld:mod for part m  →  parts[m].queue(Message(channel, bytes))
worker:   loop { event = queue.take(); call the export; }   // set-hud/set-screen swap an AtomicReference
render thread: HUD layer and WeldScreen draw each part's latest lists (8e's draw; capped 128 elements a list)
```

Workers are platform threads (`getThreadCpuTime` is -1 for virtual threads). Before each call the worker clears
its interrupt flag, and each call has a number the watchdog checks before interrupting, so an interrupt meant for a
call that just ended never lands on the next one or on `queue.take()` (r2 review).

Key and screen changes are always queued (the client tick already sends at most one change per key per tick); a
tick is never queued twice (one pending flag); messages are dropped once 256 wait, and counted (logged once a
second at most). So a part never misses a release.

**What a part hands back is checked when it hands it** (on its worker, r1 review): at most 8 `set-*` calls per
event (each copies a list, and the garbage isn't counted as the part's CPU time); `set-hud` / `set-screen` copy the
list out of guest memory into an immutable list, refusing (a trap: the part is off) more than 128 elements, text over
256 characters, an unknown item or sprite id, an anchor or group out of range. So the render thread only draws, and
never meets an id it can't resolve. Screen lists carry the screen's opening number: a list set for a screen that has
since closed is dropped, never shown on the next one. `send` refuses a channel name over 64 characters and a whole
`weld:mod` body over vanilla's serverbound limit (32,767 bytes; an oversized payload drops the connection) and more than 16 sends a tick (a trap); `log` keeps
at most 20 lines a second.

**Watchdog** (one thread, every 10 ms), on the worker's **CPU time** (`ThreadMXBean.getThreadCpuTime`, so a GC pause
or a hitch on a slow laptop isn't blamed on a part; r1 review): a call using over 50 ms, or a part using over 200 ms
in a second, is switched off (`init` and the part's first second get ten times that: the JVM runs new classes in
its interpreter before compiling them; on Windows CPU time moves in about 15.6 ms steps, so the limits stay coarse); a call that hasn't ended after 2 s of wall-clock time is switched off whatever its CPU
time says: the worker is interrupted (compiled code stops within 1 ms: 8e), its lists cleared, a chat
line ("Example Gems's client code was stopped: it took too long") and `weld:code_off {mod}` sent to the server. A
trap (a Chicory exception, `StackOverflowError`, an out-of-memory in the guest) does the same with its reason (C2).
A worker that doesn't end within a second of its interrupt is abandoned; after two abandoned, all client code stays
off until a restart (8e's fallback).

**The server's side of a part**: `ctx.send_to_client(channel, bytes)` (any context with a player) and
`reg.on_client_message(channel, |ctx, bytes| ...)`, in both forms. Sends to a player without Weld Client, or whose
part was switched off, are dropped (debug log); `ctx.has_client_code()` says which. Incoming `weld:mod` messages are
read strictly, under vanilla's serverbound limit (32,767 bytes), at most 16 per player per tick (more are dropped), and run at the player's tick like
keys, through the mod's one way in. Messages from a player whose part was switched off are dropped. A player whose
part fails keeps playing: the mod works without its extras, and the server's code checks `has_client_code()` where
it matters (a crash is a bug, unlike a "no", which is a choice).

### Performance budget

- A call that updates a 20-element list: under 50 µs (8e: 6.5 µs median compiled).
- The render thread: under 1 ms a frame with three parts drawing (8e: 60 µs median, 190 µs p99 for 60 elements).
- The client tick: the snapshot plus queueing under 50 µs with five parts (a JUnit bench).
- Game start: off the client thread, about 0.45 s a MB from the cache (parse 0.3 s, load 0.15 s; 8e); compiling
  (0.85 s a MB) happens at install, after the client has left. The join builds instances only (1.5-7 ms each).
- Memory: each part's declared maximum, 64 MiB at most, and 256 MiB for all parts; tables and counts capped; 8 MiB per module, 32 MiB of
  modules per bundle.

### Bugs we could cause

| # | Bug | Consequence | Test (part) |
|---|---|---|---|
| C1 | a part loops or is slow | its worker stalls; the frame rate must not | a looping guest and a slow guest are switched off on CPU time, frame rate unchanged (JUnit with a fake clock; in game) (8f-3) |
| C2 | a part traps (a bad payload, a bug) | it traps every time | switched off at the first trap, server told: JUnit with a trapping tick in 8f-3, a payload the part can't parse in 8f-4 (8f-3, 8f-4) |
| C3 | the client part doesn't match the server part | wrong behaviour | both from one build, in one bundle covered by its hash; names checked at `init` (8f-1, 8f-3) |
| C4 | code runs without the player's yes | trust broken | nothing is instantiated before *Ready*; untrusted or changed code leaves before replying (JUnit on the trust file; fake client: no reply, the connection closes) (8f-2) |
| C5 | a part escapes the sandbox | the player's computer at risk | core module, function imports only from `weld:client/*`, checked at build, server load and download; Chicory gets no WASI (unit tests: modules importing `wasi:`, `env`, a memory) (8f-1, 8f-3) |
| C6 | the question outlasts the connection, or the pong beats the reply | a kick as a slow login or as "no Weld Client" | the client leaves before replying, so nothing waits (fake client; in game: reading the question a minute) (8f-2) |
| C7 | a part reads the game's state from its worker | rare crashes in the game | parts see only the snapshot, an immutable record built on the client thread (review; no import reaches `Minecraft`) (8f-3) |
| C8 | a flood of messages from a modified client | server tick time | 32,767 bytes and 16 per tick per player, strict reading (fake client) (8f-4) |
| C9 | a part's lists outlive its screen or the connection | stale drawings | lists cleared on screen close and disconnect, screen lists tagged by opening; parts stopped at disconnect (JUnit; in game) (8f-3) |
| C10 | `cabi_realloc` from Java writes outside the guest's buffer | garbage in the guest, a trap | lengths checked against the returned pointer; JUnit with strings at the size limits (8f-4) |
| C11 | guest code runs at instantiation, or on the client thread | the game freezes | no `start` section (checked three times); instantiation on the part's worker (unit test: a module with `start` refused) (8f-1, 8f-3) |
| C12 | a module that can't compile, or compiles badly | a crash at every start | checked and compiled at download, all or nothing (JUnit: a bundle with a broken module is refused) (8f-3) |
| C13 | parts take the game's heap | the game runs out of memory | declared maximum per part, 256 MiB in all, refused at download (JUnit) (8f-1, 8f-3) |
| C14 | `send` over vanilla's limit, or too often | the player's connection drops; server load | checked host-side: a trap (JUnit) (8f-4) |
| C15 | a bad id or a huge list in a draw list | a crash or a stall on the render thread | checked and copied on the worker at `set-*` (JUnit) (8f-3) |
| C16 | a function Chicory can't compile runs in its interpreter | a part that can't be stopped | `InterpreterFallback.FAIL` refuses it at install (JUnit with a huge function) (8f-3) |
| C17 | compiling outlasts the connection | a kick instead of "installed" | the client leaves before compiling (fake client; JUnit timing) (8f-3) |
| C18 | trust keyed or reconnected to the wrong server after a transfer | code trusted for the wrong server, a reconnect to the lobby | the real `ServerAddress` recorded at connect (in game with a transfer, or a unit test on the recorder) (8f-2) |
| C19 | a stale interrupt hits the next call | a well-behaved part switched off | call numbers; the flag cleared before each call (JUnit racing the watchdog) (8f-3) |
| C20 | a half-written or old compile cache | a crash at every start | temporary file and move; folder named by Chicory's version; a failed load is deleted and compiled again (JUnit) (8f-3) |
| C21 | a refused bundle kept on disk, or compiling on the network thread | the same refusal or a timeout at every join | the order of steps per path (JUnit on `BundleStore` with a refused module; fake client on *Cached*) (8f-3) |
| C22 | checks skipped on a cache hit | a tightened check never applied | checks every start (JUnit) (8f-3) |
| C23 | a stale disconnect flag or address | the wrong screen after an unrelated disconnect; trust keyed wrongly | flags consumed and cleared at `INIT` (unit test) (8f-2) |

### Open questions

1. `cabi_realloc` from Java (strings into the guest, `on-message` only): checked first in 8f-4, with a JUnit guest.
   The `variant` element's layout in Java: checked in 8f-3 (the spike had a flat record).
2. ~~Holding the reply in configuration~~: dropped (r1 review: the login deadline and the pong break it); the
   client leaves and reconnects instead.
3. Reading blocks around the player: not in 8f (a snapshot of blocks each tick is costly, and nothing needs it
   yet); a later step, with its own snapshot design.
4. Sounds and particles from a part: not in 8f; the server can play both today.

### As built: 8f-1, the build side

- `[client]` in `mod.toml` (`crate`, optional `source`, an `https://` link of at most 256 characters), in the
  CLI's `config::ClientPart`, the package builder's manifest and the server's package manifest.
- `crates/weld-client-mod`: the WIT (`wit/client.wit`, `weld:client@0.1.0`, imports in the `host` interface) and
  the API (`main!`, `Client::on_key` / `on_message` / `on_screen` / `on_tick`, `Ctx::player` / `hud` /
  `screen` / `send` / `log` / `item_number`, `Element::rect` / `sprite` / `text` / `item`). wit-bindgen 0.46 (the
  version the 8f-0 spike checked).
- `weld_api/src/client_check.rs`: the checks, one file compiled by both the server and the CLI (`#[path]`):
  wasmparser's validator with the feature allowlist, function imports from `weld:client/host@0.1.*` and only the
  host's names, one plain memory with a maximum of at most 1024 pages, no `start`, table, function and global
  limits, the world's exports plus `memory` and `cabi_realloc`, 8 MiB at most; functions over 16 KiB are
  reported (the build warns).
- `src/client.rs`: `cargo rustc --release --lib --target wasm32-unknown-unknown -- -Clink-arg=--max-memory=67108864`
  in the client crate's folder, then the checks. `weld mod build` adds `client.wasm` to the package; the weave
  embeds each woven mod's as `CLIENT_CODE` (`(id, source, include_bytes!(<built path>))`).
- The server checks a package's `client.wasm` when it reads it (with `[client]` both or neither), checks the
  woven ones again after registration, and keeps all of them in `Registered::code` (load order, with name and
  version). The bundle has `weld/code/<mod>.wasm` and a `code` list (`mod`, `name`, `version`, `source`,
  `sha256`, `size`); format 7.
- `tests/packages/hello_wasm` has a client part (a key and a message handler): 47 KB, passing the checks as
  built by the real crate. Tests: the checks on hand-built modules, `[client]`'s own rules, the woven embedding
  (building the crate for real), a package's client part read, refused and collected, the bundle's format 7.

### As built: 8f-2, the question

- Content format 7 in Weld Client (`ContentList.Code`, `codeProblems`); the bundle reader checks each listed
  module's size and hash in the zip.
- `CodeTrust` (`config/weld-client/code-trust.json`, written atomically; unreadable means nothing is trusted).
- `ConnectionTarget` and `ConnectScreenMixin` (`ConnectScreen.connect`): the address really connected to and the
  `TransferState`, taken over at configuration `INIT`, dropped at disconnect. `BundleStore.offeredBy` is keyed by
  it, moving an entry under the old key.
- `DisconnectScreenMixin` (`createDisconnectScreen`) shows `CodeScreens`: the question at the join (Run it saves
  and reconnects, Leave goes back; no recorded address: Leave only) and the install screen ("Installing…", then
  the refusal, or "installed" with the question). Downloads and *Cached* switches leave at once and install on a
  thread; a join for a bundle being installed is told to wait.
- Tested in game (Sjims, 2026-12-19): the question at install and at the join, a "no" asked again, Run it.

### As built: 8f-3, running parts

- Chicory 1.7.5 (`wasm`, `runtime`, `compiler`, bundled as jar-in-jar; ASM is the one Fabric Loader ships, 9.10.1
  in the game's libraries, the version Chicory is built against).
- `CodeCheck`: the build's checks again in Java, plus each import's and export's core signature (all `i32`, the
  counts wit-bindgen lowers to; a module built for another `weld-client-mod` is refused); the feature allowlist
  as a scan for instructions of other features. `checkAndCompile` is all or nothing, 256 MiB of declared memory
  in all, `InterpreterFallback.FAIL`.
- `CodeCache`: `code-cache/chicory-1.7.5-fail/<module sha256>/`, entries written by move; a failed load deletes
  the entries it read and compiles again; pruned to the modules of stored bundles (`state.json`'s `code`, recorded
  before compiling, so a bundle stored before 8f keeps its code).
- Paths: the download checks and compiles before the move (a refusal keeps nothing); *Cached* runs
  `BundleStore.prepare` (a refusal deletes the bundle); game start runs `ClientCode.load` on a loader thread
  (checks every start). A refusal at start isn't set aside, unlike the design: the content is fine and a refusal
  can't crash the game, so that server plays without the client code, checked again next start.
- `GuestAbi`: the canonical layouts (`element` 28 bytes: the case at 0, the payload at 4; `player-state` 64
  bytes; `option<u32>` 8), everything read checked (lengths, bounds, UTF-8, ids, 128 elements, 256 characters).
- `PartRunner`: a platform worker per part, instantiating and running `init` there; key and screen events always
  queued, one pending tick, 256 messages at most; 8 drawing changes per event, 16 sends a tick, 20 log lines a
  second. Only a stopped part is interrupted, and it makes no more calls (C19).
- `Watchdog`: every 10 ms, on `ThreadMXBean` CPU time; the design's limits, warm-up ×10 for `init` and the first
  second; abandoned workers counted, two turn client code off until a restart.
- `ClientParts`: parts start when play begins after a *Ready* (configuration has no play connection), get the
  snapshot and ticks each client tick, key changes of their keys, screen opens and closes (`WeldScreen`); HUD
  groups are placed by their elements' extent at the group's anchor; screen lists are tagged by opening and
  cleared on close; all end at disconnect. A stopped part loses its drawings; a chat line, `weld:code_off`.
- Example Gems' client part, for the test: K shows the position from the snapshot (every 5 ticks), the polisher
  a line over its screen. Tested in game (Sjims, 2026-12-19).

### As built: 8f-4, messages

- A `weld:mod` body names the mod by its **id** (a VarInt length and UTF-8, as the channel), not an index: both
  sides know the ids, and `weld:code_off` already carries one. Read strictly on both sides (`messages.rs`,
  `ModMessages`): a mod id, a channel of 1 to 64 characters without control characters, the whole body under
  32,767 bytes.
- `ctx.send_to_client(..)` and `ctx.has_client_code()` are on every context with a player and a mod: use,
  screen, key and message hooks, and the broken, placed and joined events (`on_block_break` runs before the
  break, for every mod, so it has none). A WebAssembly hook's sends go when it returns, as its chat lines; more
  than 64 in one hook fail it. WIT `weld:api@0.1.12`: those two on each context, `on-client-message`, the
  `message-context` resource and the `call-client-message` export.
- `has_client_code` is "has Weld Client, the mod has a client part, and it wasn't switched off". A player who said
  no isn't on the server (the bundle isn't started). Parts that don't start (code refused at the game's start,
  or all code off after two abandoned parts) are switched off at the join too: Weld Client sends
  `weld:code_off` for each.
- Messages run in the player's tick, with the keys (`tick_keys`), before them.
- `cabi_realloc` from Java (C10): asked for one buffer per string or list (`(0, 0, 1, len)`), checked to lie in
  the memory before anything is written; an empty one isn't asked for (pointer 1, the alignment). CodeCheck now
  checks `cabi_realloc`'s signature (four i32, one i32 back). JUnit: hello.wasm gets an empty message, a 64-emoji
  channel and the largest body; a guest whose `cabi_realloc` answers 0 or the memory's last bytes is stopped.
- Messages that arrive between the join and the parts' start (they load meanwhile) wait, at most 256, so a
  join's `welcome` isn't lost.

### As built: 8f-5, the sparkle

- The Ruby Polisher's screen hook sends `polished` when a ruby is done; the client part plays five sprite frames
  (`example_gems:sparkle_0` to `_4`, 16 by 16, in the mod's own GUI sprites) over the output slot, two ticks
  each, out and back: a second. Only while the polisher's screen is open; closing it ends the sparkle. The
  8f-3/8f-4 test behaviour (coordinates and ping on K, the line over the polisher, `welcome`) is gone. Tested in
  game 2026-12-20.

### Build order (8f)

0. ✅ **8f-0** spike (2026-12-19, throwaway, in a scratch folder), settling what the r2 review couldn't on paper:
   - a wit-bindgen 0.46 guest for `wasm32-unknown-unknown` with `import host;` imports `log` and `set-hud` from
     module `weld:client/host@0.1.0` (not `$root`), and has no `start` section;
   - Rust declares no memory maximum by default (limits flag 0); with `-C link-arg=--max-memory=67108864` it
     declares 1024 pages (64 MiB);
   - Chicory 1.7.5 with a 120,000-instruction function: the default compiles the rest and quietly runs that
     function in the interpreter (a log warning only); `withInterpreterFallback(FAIL)` refuses the module with
     "WASM function size exceeds the Java method size limits".
1. **8f-1** the build side: `[client]` in `mod.toml`, the `weld-client-mod` crate and WIT `weld:client@0.1.0`,
   building and checking `client.wasm` in both forms, the bundle's `weld/code/` and `code` list (format 7) (C3, C5).
2. **8f-2** the question: Weld Client's trust file, the address recorder (`ConnectScreen.connect` mixin), the
   install screen, the question at install and at the join (`createDisconnectScreen` mixin), the reconnect (C4, C6,
   C18, C23). Needs r4's handshake-whenever-there's-a-bundle change in `send_hello` if it isn't built
   yet (`insert/steel_login.rs:85`).
3. **8f-3** running parts in Weld Client: checking and compiling at download, loading at start, workers and
   queues, the snapshot, the CPU-time watchdog, checked draw lists on the HUD and in Weld screens, chat lines and
   `weld:code_off` (C1, C2, C5, C7, C9, C11, C12, C13, C15, C16, C17, C19, C20, C21, C22).
4. **8f-4** messages between the parts: `weld:mod` both ways, `send_to_client`, `on_client_message`,
   `has_client_code`, in both forms (WIT `weld:api@0.1.12`), `cabi_realloc` from Java (C2, C8, C10, C14).
5. **8f-5** the example: the Ruby Polisher's sparkle (the server part sends `polished`; the client part draws a
   sparkle over the output slot for a second), and an in-game test with Sjims.


---

## The example mod

A **Ruby Polisher** in `example_gems`, built up part by part, in both forms:

- 8a: polished rubies stack to 16; a ruby lamp gives light 15 when lit.
- 8b: a "Gems" creative tab.
- 8c: the polisher opens its screen: a ruby in, press "Polish", the arrow fills over 3 seconds, a polished ruby out;
  shift-click works; items go back on close; it closes when you walk away.
- 8d: a HUD bar while polishing; hold K to show the time left.
- 8f: a client part draws a sparkle when a polish finishes.

## Safety nets

- **No change:** a server whose mods use none of this sends a format-2 bundle byte for byte as today (unit test);
  Weld Client 0.1.2+ with it behaves as 0.1.1 apart from A0's fix (in-game join of today's test server).
- **Spikes:** A0's spike on a dev client (inside 8a) and 8e. Each part's first build downloads its Fabric modules and checks the
  **(unverified)** marks in that part before building on them.

## Build order

Each part: build → check → Sjims tests in game → commit, with its own versions (format table).

1. **8a** settings: A0's spike on a dev client and the fix, then component patches, light and the server-side
   bundle checks (A0-A5, B1, B2).
2. **8e** spike (throwaway; may trim 8d's HUD).
3. **8b** creative tab (T1-T3).
4. **8c** screens, the polisher, pending buttons, slot moves, the has-the-bundle flag, the menu WIT (M1-M9, P1,
   F1, W1, W2).
5. **8d** HUD and keys and their WIT (H2-H5, K1-K7, F1, W1).
6. **8f** client code: its own design round, then built in five parts (C1-C23).

Every bug-table row above has its step.

## Open questions (all)

1. Saved stacks above a lowered stack size, and light under a changed light level (A2, A3). Before 8a.
2. The first component allowlist. Before 8a.
3. Screens with items only while open, until block entities. Before 8c.
4. Client WebAssembly engine and ABI. Answered by the 8e spike.
5. A player's "no" to code a mod needs: disconnect, or play without. **Answered (Sjims, 2026-12-19): disconnect.**

Answered (r2, from the 26.3 jar): an unknown menu type disconnects; data slots are `i16` on the wire.

## Decision log

| Date | Decision | Why |
|---|---|---|
| 2026-12-10 | Client parts data-driven first, then Rust compiled to WebAssembly in Weld Client | one language on both sides, sandboxed (later.md) |
| 2026-12-19 | Step 8's scope: 8a settings, 8b tab, 8c screens, 8d HUD and keys, 8e spike, 8f code; block entities stay in step 9 | Sjims approved the outline |
| 2026-12-19 | Screens use vanilla's button-click packet and data slots | SteelMC already routes both |
| 2026-12-19 | Chicory recommended for the client's WebAssembly, pending the spike | pure Java, sandboxed by the JVM |
| 2026-12-19 | Weld Client versioned per part next to Weld | phase2.md |
| 2026-12-19 (r1) | A format number per part | one shared format let an old client ignore new parts |
| 2026-12-19 (r2) | Format sent = max(the Minecraft line's floor, features used); a bundle is all or nothing | a new jar line refuses formats below its floor; ids must never half-match |
| 2026-12-19 (r1, r2) | A0 first: the client copies `copy_of`'s components through join-time initializers, after a mini-spike | a live mismatch today; 26.3 binds components at join, not at registration |
| 2026-12-19 (r2) | Item patches in vanilla's network form, decoded with vanilla's codec; the allowlist is component ids | SteelMC has no JSON codecs but writes the network form; vanilla decodes it exactly |
| 2026-12-19 (r1) | Per-state light (`light`, `light_when`); only overrides need format 3 | light is per state; copies already inherit it |
| 2026-12-19 (r1, r2) | Menu types registered directly through an access widener; ids checked like block ids | Fabric's extended types replace the open packet; `MenuType` and `MenuScreens.register` are private |
| 2026-12-19 (r1, r2) | Layouts carry routes with fill direction, the inventory-hotbar fallback, the data-slot count, bar maxima | client and server must predict shift-clicks the same |
| 2026-12-19 (r2, changed r3) | Button and key hooks deferred to a tick | (r3) `click_menu_button` has no container lock; the r2 reason (the barrier) didn't hold |
| 2026-12-19 (r2) | A switched-off mod's menus close through `still_valid` on each player's own tick | closing other players' menus from a failing hook is a threading hazard |
| 2026-12-19 (r1, r2) | HUD templates in the content list; the server keeps values per player and resends on join | checked once; tiny payloads; a relog shows the HUD |
| 2026-12-19 (r1, r2) | Keys as held state read each tick, coalesced, releases never dropped; rebinds in Weld Client's own file | a dropped release sticks; screens release all keys; `options.txt` drops unregistered keys |
| 2026-12-19 (r2) | Creative tabs through Fabric's item group API | vanilla's tabs are fixed positions with no pages; two in one place crash |
| 2026-12-19 (r2) | WIT additions for menus, HUD and keys, with world-write rules for item moves | "both forms" needs them |
| 2026-12-19 (r1, r2) | Client code on workers producing draw lists, swapped atomically; at most two abandoned workers a session | a JVM thread can't be killed; an abandoned one may spin |
| 2026-12-19 (r1) | The code question remembered per server and mod id | asking at every bundle change wears players down |
| 2026-12-19 (r3) | Patches per component, each value in network form; `.durability` writes `damage` too | ids readable before the join; vanilla's durability sets three components |
| 2026-12-19 (r3) | A0 replays `copy_of`'s initializer entries (accessor mixin), then sets name, model and the patch; only the replay in singleplayer and `/reload` | 26.3 runs each entry against its own builder only; the built-in server runs the initializers too |
| 2026-12-19 (r3) | A mixin around the join's component update names the failing mod and item | vanilla turns the exception into a generic packet error |
| 2026-12-19 (r3) | The server runs every bundle check at start | one bad mod must not lock every player out |
| 2026-12-19 (r3) | Pending buttons live in the menu and run at its tick (and before close); the reason is the missing container lock | the per-player queue reordered and lost presses; the barrier itself wasn't the problem |
| 2026-12-19 (r3) | Menu slot moves applied at once under the lock, both forms; `take`/`put`/`move` | deferred writes couldn't check the output's space |
| 2026-12-19 (r3) | A has-the-bundle flag per player | `require_companion = false` has no handshake |
| 2026-12-19 (r3) | Keys: the server ignores unchanged states, the client resets at respawn; categories namespaced | no double releases; a duplicate category crashes startup |
| 2026-12-19 (r3) | Format numbers after 3 given out as parts are built; the floor per Minecraft version | 8e may change 8d; the floor is a version's, not a server's |
| 2026-12-19 (r4) | Pending buttons run in a `head` insert in `Menu::removed`, only for a valid menu with its mod on | `removed` returns items before the kind's hook, with no lock |
| 2026-12-19 (r4) | The handshake runs whenever there's a bundle; a bare pong joins when the companion isn't required | otherwise the has-the-bundle flag is never set |
| 2026-12-19 (r4) | Menu hooks use only the lent guard; other effects queued until the hook returns; `remove` returns a count | non-reentrant container locks; items handed to a mod could be lost |
| 2026-12-19 | 8f: a "no" to a server's code disconnects (Sjims) | each mod behaves one way; no mod handles a missing client part |
| 2026-12-19 (8f r1) | The question: leave, ask, reconnect, not a held reply | SteelMC's 30 s login deadline and the game's pong break a held reply |
| 2026-12-19 (8f r1) | Client code checked and compiled at download, all or nothing; no `start` section; instantiated on workers | a bad module can't crash every start or freeze the client thread |
| 2026-12-19 (8f r1) | The watchdog measures CPU time; memory capped per part and in all | GC pauses don't kill parts; parts can't take the game's heap |
| 2026-12-19 (8f r2) | Ask at install when possible; leave-ask-reconnect only for new or changed code | saves a reconnect on most first joins |
| 2026-12-19 (8f r2) | Chicory with `InterpreterFallback.FAIL`; compile after leaving; one check-and-compile for every path | the interpreter can't be stopped; compiling can outlast the connection |
| 2026-12-19 (8f r2) | Trust keyed by the address really connected to (a mixin), not `ServerData.ip` | a transfer keeps the first server's `ServerData` |
| 2026-12-19 (8f r3) | Every install path leaves first, then checks and compiles before the bundle is kept; checks run every start | no compile on the network thread, no refused bundle retried, tightened checks apply |

## Glossary

- **Data part:** something a mod describes (a setting, tab, screen layout, HUD template, key) that Weld Client
  draws or registers; no mod code runs on the client.
- **Client part:** a mod's WebAssembly code that runs inside Weld Client (8f).
- **Component patch:** the item components that differ from `copy_of`'s, in vanilla's network form.
- **Floor:** the oldest bundle format the newest Weld Client line for a Minecraft version reads.
- **Menu type:** Minecraft's registry entry for a kind of container screen; both sides must number them the same.
- **Data slot:** a 16-bit number a menu keeps in sync from server to client.
- **Layout:** a screen's description in the bundle.
- **HUD template:** a HUD element declared at registration; the server sends only its value.
- **Draw list:** what a client part produces for the render thread to draw.
- **Exclusive (SteelMC):** a packet handled as a global barrier; nothing else scheduled runs alongside it.
- **Access widener:** Fabric Loom's way to make a private Minecraft member usable by a mod, declared in the mod.
