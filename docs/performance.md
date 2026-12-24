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
- Not measured: hours of play, a full modpack, real players, Linux, and other servers than Paper.

## Against Paper

Measured the same day in a run of its own, on the same PC: Paper 26.3 build 278 on Java 25, with 4 GB of memory and the settings Paper recommends for Java. Three rounds; a fourth, the
first, is left out because other programs were busy during it.

| | Plain SteelMC | With Weld | Paper |
|---|---|---|---|
| Start until players can join, with a new world | 0.59 s (0.59 to 0.61) | 0.73 s (0.70 to 0.74) | 13.0 s (12.8 to 13.5) |
| New land, chunks a second | 387 (385 to 399) | 403 (388 to 415) | 87 (86 to 88) |
| A tick with one player and nothing around | 0.25 ms (0.24 to 0.25) | 0.25 ms (0.25 to 0.26) | 0.23 ms (0.21 to 0.25) |
| A tick with 200 animals | 2.20 ms (2.19 to 2.23) | 2.30 ms (2.29 to 2.38) | 1.93 ms (1.80 to 2.38) |
| A tick with 20 players far apart | 10.9 ms (10.4 to 11.1) | 10.6 ms (10.5 to 10.7) | 13.3 ms (12.9 to 13.4) |

- **The servers don't do the same work.** Paper has all of vanilla; SteelMC still lacks some of its mobs and other things that would take time in a tick. So the ticks show that the two are in
  the same range, not which one is faster.
- **New land and the start are where they differ**: about 4 times the chunks a second, and a start in under a second.
- Paper got what helps it: time to warm up before each measurement, as Java gets faster while it runs, and no limit on how fast it sends chunks or lets players join.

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

- `python bench/compare.py plain=<steel> weld=<steel> weld+=<steel> --packages <folder with .weld files>` compares server programs, a few minutes for each and round. With
  `paper=<paper.jar>` it runs Paper too, once you have started that jar yourself and accepted Mojang's EULA beside it. The
  players are made up (`bench/players.py`); it starts its own servers in a temporary folder and never touches a world of yours.
- `python bench/costs.py` measures what every hook costs and compares it with `bench/costs.toml`. It fails when something got half as slow again. Run it before a release.
