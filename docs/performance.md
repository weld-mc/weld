# What Weld costs

Weld weaves mods into the server's own code, so a server with it should be as fast as one without. These are the measurements, and how to repeat them.

## Against plain SteelMC

Measured 2026-12-24 on a desktop PC with Windows 11: SteelMC 0.17.2 for Minecraft 26.3, release builds as servers run them. Four rounds; in each, every server starts in a new
folder with the same seed, in another order. The middle of the four, with the lowest and highest.

| | Plain SteelMC | With Weld | With Weld and the example package |
|---|---|---|---|
| Start until players can join | 0.60 s (0.57 to 0.63) | 0.72 s (0.71 to 0.73) | 0.89 s (0.87 to 0.91) |
| New land, chunks a second | 390 (375 to 397) | 393 (379 to 400) | 388 (383 to 399) |
| A tick with one player and nothing around | 0.27 ms (0.25 to 0.29) | 0.26 ms (0.25 to 0.29) | 0.30 ms (0.27 to 0.32) |
| A tick with 200 animals | 2.26 ms (2.20 to 2.30) | 2.29 ms (2.26 to 2.32) | 2.32 ms (2.28 to 2.47) |
| A tick with 20 players far apart | 10.9 ms (10.7 to 11.1) | 11.0 ms (10.6 to 11.2) | 11.9 ms (11.7 to 12.0) |

- **Weld itself can't be told from chance** once the server runs. It adds an eighth of a second to the start.
- **The example package's 9 % with 20 players is its land, not its code**: it adds forests and caves with more blocks that tick at random. With random ticks off the gap is 0.06 ms, and
  a package that adds only items and drops takes as long as plain SteelMC (9.4 and 8.8 ms against 9.9 and 8.8, two looks each).
- Not measured: hours of play, a full modpack, real players, Linux, and other servers such as Paper or Fabric.

## What a hook costs

At full optimisation, on the same PC. A tick has 50 ms, so 1 ms is 2 % of it.

| | Woven mod | Package (`.weld`) |
|---|---|---|
| Something happens and no mod listens | 5 ns | 5 ns |
| A block's random tick | 0.2 µs | 1.4 µs alone, 0.45 µs when hundreds come in one tick |
| Something happens and one mod listens (`on_fluid_flow`) | 0.25 µs | 2.5 µs |
| A block of a mod's own that works every tick | | 0.9 µs; 0.13 µs asleep |
| `entities_near` with 100 creatures around | | 14 µs |

- **Let blocks sleep** (`sleep_for`) and random ticks be rare: that's most of what a mod can do for its speed.
- A package is about six to ten times the cost of a woven mod for each call, and still a few millionths of a second. Weave a mod in when it's called tens of thousands of times a tick.
- A mod is called by one world at a time. One that is busy in one world makes the others wait; the log says so when that takes longer than `tick_budget_ms`.
- The server compiles a package once and keeps the result in `weld-cache/`, which can be deleted at any time. Never copy that folder from somebody else.

## Measure it yourself

Leave the computer alone meanwhile. Both need Python 3.11 or newer and nothing else.

- `python bench/compare.py plain=<steel> weld=<steel> weld+=<steel> --packages <folder with .weld files>` compares server programs, about two minutes for each and round. The
  players are made up (`bench/players.py`); it starts its own servers in a temporary folder and never touches a world of yours.
- `python bench/costs.py` measures what every hook costs and compares it with `bench/costs.toml`. It fails when something got half as slow again. Run it before a release.
