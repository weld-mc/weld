# Step 10: performance

The last step of Phase 2 (phase2.md, "Performance"). Every hook exists now, so one improvement lands everywhere it fits. Performance is Weld's main selling point, so the step ends with
numbers anyone can check. Choices marked *(Claude's)* were made while Sjims was away and are easy to change.

## 1. Rules

1. **Measured first, at full optimisation** (`opt-level = 3`, as a server ships), on a quiet PC, twice; before and after with the same program. A change that gains less than a tenth of what
   it's for goes out again: speed isn't worth code nobody needs.
2. **Nothing a mod may rely on changes.** Above all:
   - one call into a mod at a time, over all worlds;
   - a mod's changes are applied after its hook, in order; a failed call changes nothing;
   - a stuck package is stopped at `tick_limit_ms`, a mod that's too slow is told and then switched off;
   - inside a mod, no lock is waited for that a thread may hold while it waits for the mod. (An entity's effects, attributes and health have locks too; whoever holds one lets go before
     any mod is called.)
3. The same in both forms, and every existing test stays as it is.

## 2. Where the time goes

Measured 2026-12-24 at `opt-level = 3` on Sjims's PC (Windows 11), each test twice.

| What | Now | Budget |
|---|---|---|
| A woven mod's empty hook (a random tick) | 0.20 µs; 0.6 µs with three worlds in the same mod all the time | 0.2 µs |
| A package's random tick, reading a property | 3.0 µs alone, 1.5 µs in tens, 1.3 µs in hundreds | 1.5 µs alone |
| The same with three worlds in the same mod all the time | 23 µs alone, 4.3 µs in hundreds | none set |
| `on_fluid_flow` and the like: nobody listens / a woven mod / a package | 5 ns / 0.27 µs / 3.6 to 5.1 µs | 5 ns / 0.2 / 3 µs |
| `entities_near` with 100 around | 42 to 49 µs | 20 µs |
| A block that works every tick, asleep / awake | 0.13 / 1.5 µs | 0.1 / 0.5 µs |
| A mod's ground, a chunk with it / without | 0.16 to 0.22 ms / 10 µs | 0.1 ms / none |
| Mobs of mods looking for a place, a try | 11 to 19 µs | 20 µs, met |
| Extra worn items, nothing changed | 0.09 µs a player | 0.1 µs, met |
| Advancements' look at an inventory | 0.6 to 0.9 µs a player, 1.0 to 1.4 with a change | 1 µs, met |
| A mod's animal against a cow | 0.95 to 1.03 times | 1.1 times, met |

(One animal in ten or so takes SteelMC ten times as long for a while, cows as well: it looks for a way off the small test island.)

What a call is made of (`call_parts_timing`, `package_parts_timing`):

| Part | Cost |
|---|---|
| Into a woven mod, all of it | 92 ns; 112 where it may change the world |
| - the clock, read twice | 71 |
| - the settings (a lock and a count that all worlds share) | 18 |
| - the mod's lock, when nobody else is in it | 10 |
| - catching a panic; the list of changes | 2; 13 |
| Into a package, the smallest call there is | 810 ns |
| - what Weld does for it (a context, the log's pipes, the deadline) | 115 |
| - one question back to the server (a state, a property) | about 330 |

So of the backlog's ideas, going without the lock would gain a tenth of a small call at most as long as nobody waits for it, and only the clock and wasmtime's own work are worth a look.
**Waiting is another matter:** a mod that is busy in one world holds up every other world that needs it, for as long as it takes. The threes in the table do nothing but call the same mod, so
they show the worst case; a real tick spends little of its time in any one mod.

## 3. What changes

### A. Packages start from a cache (10-1)

Today each package is compiled to machine code at every start. `weld-cache/` beside `mods/` keeps the result.

- **A cache of our own, not wasmtime's.** Wasmtime's reads an entry back without checking that it is what was written: a file damaged on the disk would run as machine code. Ours is a file per
  package: a SHA-256 of what follows, then the code. A file that doesn't match its own sum is compiled again and written anew.
- **The name of the file** is the SHA-256 of the package's code and wasmtime's own statement of what compiled code fits (`precompile_compatibility_hash`: its version, the processor's features, the
  settings).
- **Trust:** loading machine code skips the sandbox. Only what this server compiled itself is loaded, never anything from a `.weld`. The sum is against damage, not against people: who can write
  in the server's folder can already replace the server program, so the folder adds no new way in. The page about hosting says never to copy it from someone else.
- **Not writable** (a full disk, a read-only folder): the package is compiled as today, with one line in the log. Deleting the folder is always safe.
- Written to a file of its own name first, then renamed, so a stop halfway leaves no half entry under the real name.
- **What no package used at this start is deleted** once all are loaded, so updates leave nothing behind (half-written files after an hour: another server may be at it). Only files with our own ending, only in that folder.

### B. Calls into packages (10-2)

1. **Wasmtime's bookkeeping for calls that wait for each other is switched off** (`concurrency_support(false)`). Weld never makes such a call. A package
   that uses them no longer compiles and is refused, as it was before for want of what it imports. One line; what it gains is in §7.
2. **Then, and only if it still pays: fewer questions back.** What nearly every handler asks (`ctx.pos()`, `ctx.state()`, `state.is(..)`, a property) could go along with the call, with the
   package keeping each state's name and properties by its number (they don't change while the server runs). That is a second set of exports next to the old ones and a `State` of two kinds in
   `weld-mod`, so it's done when a question still costs 200 ns or more after 1. **It cost 300, so it's done**, smaller than planned: only ticks (random, scheduled, a working block's) bring
   position and state along (`call-ticks`, `call-working-blocks`); every other hook's `State` asks for its number once, and what the number means is kept.

### C. The bookkeeping around a call (10-3)

- **The limits are three plain numbers** instead of a lock and a count shared by all worlds. (In tests each thread has settings of its own, so `limits_timing` measures this on shared ones.)
- **The lock stays** (*Claude's*, against the backlog). It costs 10 ns. Without it two worlds could run the same woven mod at once, and "read the count, add one, write it" would lose counts:
  rarely, silently, and only on busy servers.
- **A long wait is told**: when a hook waited longer than `tick_budget_ms` because its mod was busy in another world, the log says so, at most once a minute. Until now nothing did: the wait
  isn't the mod's time. What shortens it is what shortens calls, and one call for many (random ticks and working blocks have that).
- **The clock stays** (*Claude's*). A cheaper one counts whole milliseconds, kept by a thread of its own; when that thread is late, a mod that did nothing wrong gets the blame for the delay, and
  could be switched off for it. A server with 10,000 calls into woven mods in one tick spends 0.7 of its 50 ms on the clock.

### D. The budgets that were missed (10-4)

- **`entities_near`**: what each creature holds is read when a mod asks for it, not for all 100 (a player's still at once, since their inventory may be locked); each distance is worked out
  once instead of in every comparison, and only for those of the kind asked for. (A package gets each creature's hands with it, so it still pays for them: the interface since 0.1.14.)
- Found on the way, in the review: reading a creature's hands or enchantments inside a hook waited for its equipment, which another thread may hold while it waits for that mod. All three would
  have waited forever. Now it gives up after 20 ms, as for a player's inventory, and the answer is unknown.
- **A block that works every tick**: the 1.5 µs were measured with a block that also gives comparators another signal each tick, which is the game's own work. Measured apart now.
- **A sleeping block** (0.13 against 0.1 µs): stays (*Claude's*). 1,000 sleeping machines cost 0.13 ms a tick. Taking them off SteelMC's list means putting them back at every way of waking, and
  one that's forgotten is a machine that stops.
- **A mod's ground** (0.2 against 0.1 ms): stays (*Claude's*). It's done once in a chunk's life, only where a mod's biome lies, and making a chunk takes many times that.
- `on_fluid_flow` and the like: what B and C give.

### E. Weld against plain SteelMC (10-5)

- **The same work on both**: a server program of plain SteelMC, one woven without mods, one with Example Gems, all at full optimisation: start-up, new land per second, and a tick with a few hundred
  animals. A script does all of it, so anyone can.
- `docs/performance.md`: the numbers, the computer they're from, how to repeat them, and what each hook costs, in words a server's owner understands.
- **A slowdown is noticed**: `bench/costs.toml` holds each measurement as a multiple of a fixed piece of work timed in the same run, since CI's computers differ. More than half as much again
  fails a run that is started by hand (*Claude's*: not on every push, as shared computers are too uneven to stop work over).

### Not in this step

- **A load test with players, against Paper.** Paper needs Mojang's EULA accepted, which is Sjims's to do. Question 1.
- **Woven mods as crates of their own** (shorter builds): it changes how the weaver lays everything out, and doesn't make a server faster. Question 2.

## 4. Bugs to expect

| # | Bug | Seen by players as | Test |
|---|---|---|---|
| P1 | The cache holds code for another processor, wasmtime or setting | a crash at the start, or worse | the name covers them; a test changes one byte anywhere in an entry and starts |
| P2 | Two servers in one folder, or a stop halfway through writing, leave half an entry | the same | written aside, then renamed; a test with a cut-off entry, and one with two starts at once |
| P3 (only with B2) | A package keeps a state's meaning by number, and a `/reload` or an update changes the numbers | the wrong block | numbers are fixed for the program's run, and the package's memory goes with it; a test with every state |
| P4 (only with B2) | What went along with a call is old by the time it's used (the hook changes the block itself) | a hook sees the past | changes are applied after the hook, so within a call nothing changes; `block_at` still asks |
| P5 (only with B2) | A package built before this step meets the new server, or the other way round | the mod is refused | the test packages 0.1.0 and 0.1.2 run as before; a new package names the interface it needs |
| P7 | A setting for the limits changed while running isn't taken over | `/weld config` does nothing | the existing test for it |
| P8 | A shorter `entities_near` gives another order, or misses one at the edge | mods act on the wrong one | 1,000 random fields, old against new |
| P10 | Two servers in one folder delete each other's half-written files | "can't keep compiled mods" at a start | only those older than an hour go; the test with starts at once cleans too |
| P9 | A block that sleeps deeper doesn't wake for a hopper, a comparator or a neighbour | a machine that stops | the 18,000 random steps of 9f and 9m, and every way of waking |

## 5. Steps

1. **10-1** the cache. 2. **10-2** packages' calls. 3. **10-3** the bookkeeping. 4. **10-4** the missed budgets. 5. **10-5** against plain SteelMC, `docs/performance.md`, the check.

Each: build, measure, check, commit to `holiday`.

## 6. Questions for Sjims

1. A load test with players (made-up ones) against Paper: is that wanted for the release? You would have to accept Mojang's EULA for the Paper server.
2. Woven mods as crates of their own, for shorter builds: its own step before Phase 3, or not at all? Recommended: wait until someone has a big pack that builds slowly.

## 7. What it gained

The same measurements after 10-1 to 10-4:

| What | Before | After | Budget |
|---|---|---|---|
| Loading a package (hello_wasm, 48 blocks and items) | 165 ms | 15 ms from the cache | |
| The smallest call into a package | 810 ns | 300 ns | |
| A package's random tick, reading a property: alone / in tens / in hundreds | 3.0 / 1.5 / 1.3 µs | **1.4 / 0.7 / 0.45 µs** | 1.5 µs alone |
| The same, three worlds in the same mod all the time | 23 / 7.2 / 4.3 µs | 11 / 3.4 / 1.6 µs | none |
| `on_fluid_flow`, a package | 3.6 to 5.1 µs | 2.5 µs | 3 µs |
| `entities_near` with 100 around | 42 to 49 µs | 14 µs | 20 µs |
| The limits, three worlds at once (one: 18 to 2 ns) | 110 ns | 5 ns | |
| A block that works every tick, without a new comparator signal | not measured apart | 0.86 µs | 0.5 µs |
| `on_fluid_flow`, a woven mod | 0.27 µs | 0.25 µs | 0.2 µs |

Still over: a working block (1,000 of them cost 0.9 ms a tick; it's the locks and copies that keep its items whole, and SteelMC's own 0.7 µs more for a new signal) and a woven mod's
happening (the clock and the look at the world). Both stay (*Claude's*).

**10-5, against plain SteelMC** (`docs/performance.md`): Weld without mods 0.97 to 1.01 times plain SteelMC in every running measurement, 0.12 s more at the start. The example package's
9 % with 20 players comes from the land it adds (random ticks), not from calls. `bench/costs.py` agrees with itself within 11 %; it fails at 50 %.

Building Weld without the other example mods for this found that it didn't compile (it leaned on a function another mod opened), and that two mods opening the same item broke the build.
Both are fixed, and GitHub's check compiles Weld API alone.
