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
| next | menus (8c), HUD templates and keys (8d), client code (8f) | one number each, given out when the part is built (r3) |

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

Outline; designed in detail from the spike's results, with its own review round.

- **What a client part can do:** produce draw lists for the HUD and its Weld screens; react to its keys, its own
  payloads from its server part (`weld:<mod>/<channel>`, both ways) and ticks; read the player's state (health,
  position, held item, open screen) and the blocks around them. No files, network or OS: only Weld's imports.
- **Where it comes from:** each mod's `client.wasm`, built by `weld mod build` (a `[client]` part of `mod.toml`;
  the same for woven and package mods). It travels in the bundle (8f's format), covered by the bundle hash.
- **Asking the player (r1):** the first time, Weld Client lists the mods with code (name, source link) and asks
  "run this server's mod code?". Remembered per server and mod id; asked again only when a mod with code is added or
  its code changes. No means the code doesn't run and the server is told (a mod that needs its client part makes
  the server disconnect the player with a message).
- **Failures:** a trap or a stalled worker switches that mod's client part off for the session (8e's cap on
  abandoned workers), with a chat line; the server is told.

| # | Bug | Consequence | Test (step) |
|---|---|---|---|
| C1 | a client part loops or is slow | its worker stalls; the frame rate must not | workers and draw lists; test with a looping mod (8e, 8f) |
| C2 | a payload the client part can't parse | it traps every time | switched off after the first trap (8f) |
| C3 | the client part doesn't match the server part | wrong behaviour | both from one mod build, in one bundle (8f) |
| C4 | code runs without the player's yes | trust broken | the question comes before instantiation; a "no" never instantiates (8f) |
| C5 | a client part escapes the sandbox | the player's computer at risk | imports only from Weld's list; no WASI; review (8f) |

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
6. **8f** client code: its own design round, then built (C1-C5).

Every bug-table row above has its step.

## Open questions (all)

1. Saved stacks above a lowered stack size, and light under a changed light level (A2, A3). Before 8a.
2. The first component allowlist. Before 8a.
3. Screens with items only while open, until block entities. Before 8c.
4. Client WebAssembly engine and ABI. Answered by the 8e spike.
5. A player's "no" to code a mod needs: disconnect, or play without. Before 8f.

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
