"""The same work on several server programs, side by side in a table.

    python bench/compare.py plain=<path to steel> weld=<path to steel> [--rounds 4] [--packages <folder with .weld files>]

For each: how long until it takes players (its second start or later, so packages come from the cache), how much new land it makes a second, what a tick costs with animals around, and with 20
players far apart. Each round starts every program once in a new folder with the same seed, in another order, so a busy moment of the
computer doesn't hit one of them alone. Leave the computer alone while it runs. See docs/performance.md.
"""

import argparse
import asyncio
import pathlib
import re
import shutil
import statistics
import subprocess
import tempfile
import time

from players import Packets, Player

HERE = pathlib.Path(__file__).resolve().parent
PORT = 26680
VIEW = 8
ANIMALS = 200
WORLDS_SEED = "weld"


class Server:
    def __init__(self, program, folder, packages):
        self.folder = folder
        self.program = program
        self.packages = packages
        self.process = self.log = None

    def start(self):
        self.log = open(self.folder / "server.out", "ab")
        self.began = time.perf_counter()
        self.process = subprocess.Popen([self.program], cwd=self.folder, stdin=subprocess.PIPE, stdout=self.log, stderr=subprocess.STDOUT)

    def output(self):
        return re.sub(r"\x1b\[[0-9;]*m", "", (self.folder / "server.out").read_text("utf-8", "replace"))

    def run_once_for_the_settings(self):
        """The first start writes the settings files; then they're set for measuring."""
        self.folder.mkdir(parents=True)
        if self.packages:
            shutil.copytree(self.packages, self.folder / "mods")
        self.start()
        config, worlds = self.folder / "config/config.toml", self.folder / "config/worlds.toml"
        end = time.time() + 120
        while time.time() < end and not (config.exists() and worlds.exists()):
            time.sleep(0.2)
        time.sleep(2)
        self.stop()
        self.set(config, server_port=PORT, max_players=100, view_distance=VIEW, simulation_distance=VIEW, online_mode="false", encryption="false", allow_flight="true")
        self.set(worlds, seed=f'"{WORLDS_SEED}"')
        for old in ("saves", "server.out"):
            path = self.folder / old
            shutil.rmtree(path) if path.is_dir() else path.unlink(missing_ok=True)

    @staticmethod
    def set(file, **values):
        words = file.read_text("utf-8")
        for key, value in values.items():
            words, n = re.subn(rf"(?m)^[# ]*{key} *=.*$", f"{key} = {value}", words, count=1)
            if n != 1:
                raise RuntimeError(f"{file.name} has no `{key}`")
        file.write_text(words, "utf-8")

    def say(self, command):
        self.process.stdin.write(command.encode() + b"\n")
        self.process.stdin.flush()

    async def wait_for(self, pattern, seconds, after=0):
        end = time.perf_counter() + seconds
        while time.perf_counter() < end:
            if found := re.search(pattern, self.output()[after:]):
                return found
            if self.process.poll() is not None:
                break
            await asyncio.sleep(0.02)
        raise RuntimeError(f"no `{pattern}` within {seconds} s; the end of its log:\n" + self.output()[-1500:])

    async def ready(self):
        # From its log: Windows takes half a second or more to say that a port isn't open yet.
        await self.wait_for("Started Steel Server", 120)
        return time.perf_counter() - self.began

    def stop(self):
        if self.process is None:
            return
        if self.process.poll() is None:
            try:
                self.say("stop")
                self.process.wait(8)
            except (subprocess.TimeoutExpired, OSError):
                self.process.kill()
                self.process.wait()
        self.log.close()


async def quiet(players, since, still=1.5, most=90):
    """Until no player got a chunk for `still` seconds; when the last one came."""
    end = time.perf_counter() + most
    while time.perf_counter() < end:
        await asyncio.sleep(0.05)
        for p in players:
            p.check()
        last = max(p.last_chunk for p in players)
        if last > since and time.perf_counter() - last > still:
            return last
    raise RuntimeError("chunks kept coming, or none came")


async def tick_cost(server, players, ticks):
    """The middle of three sprints, after one that doesn't count."""
    costs = []
    for _ in range(4):
        after = len(server.output())
        server.say(f"tick sprint {ticks}t")
        # The time is told in hundredths of a ms, so for a quick tick the ticks a second say more.
        report = await server.wait_for(r"(\d+) ticks per second, or ([\d.]+) ms per tick", 300, after)
        costs.append(1000 / int(report[1]) if int(report[1]) > 100 else float(report[2]))
        for p in players:
            p.check()
    return statistics.median(costs[1:])


async def clear(server):
    """No creatures, nor what they drop."""
    for _ in range(2):
        server.say("kill @e[type=!minecraft:player]")
        await asyncio.sleep(2)


async def work(server, packets):
    result = {}
    server.run_once_for_the_settings()
    server.start()
    result["start, s"] = await server.ready()
    one = Player(packets, "Bench0", PORT, VIEW)
    await one.join()
    await quiet([one], 0)
    server.say("gamemode creative Bench0")
    server.say("gamerule spawn_mobs false")
    server.say("time set noon")

    speeds = []
    for i in range(4):
        had, since = one.chunks, time.perf_counter()
        server.say(f"tp Bench0 {4000 * (i + 1)} 200 {-3000 * i}")
        last = await quiet([one], since)
        speeds.append((one.chunks - had) / (last - since))
    result["new land, chunks/s"] = statistics.median(speeds)

    since = time.perf_counter()
    server.say("tp Bench0 0 200 0")
    await quiet([one], since)
    # The land left behind is saved and let go meanwhile.
    await asyncio.sleep(10)
    await clear(server)
    server.say("fill -16 198 -16 15 198 15 minecraft:grass_block")
    await asyncio.sleep(0.5)
    result["a tick, nothing around, ms"] = await tick_cost(server, [one], 2000)
    for i in range(ANIMALS):
        kind = ("cow", "sheep", "pig", "chicken")[i % 4]
        server.say(f"summon minecraft:{kind} {i % 20 - 9.5} 199 {i // 20 * 2 - 9.5}")
    await asyncio.sleep(1)
    result[f"a tick, {ANIMALS} animals, ms"] = await tick_cost(server, [one], 500)
    await clear(server)

    crowd = [Player(packets, f"Bench{i}", PORT, VIEW) for i in range(1, 20)]
    everybody = [one, *crowd]
    for p in crowd:
        await p.join()
        server.say(f"gamemode creative {p.name}")
    await quiet(crowd, 0)
    had, since = [p.chunks for p in crowd], time.perf_counter()
    for i, p in enumerate(crowd):
        server.say(f"tp {p.name} {800 * (i % 5)} 200 {800 * (i // 5 + 1)}")
    await quiet(crowd, since, most=180)
    if short := [p.name for p, before in zip(crowd, had) if p.chunks - before < VIEW * VIEW * 3]:
        raise RuntimeError(f"didn't get their land: {short}")
    await asyncio.sleep(10)
    result["a tick, 20 players apart, ms"] = await tick_cost(server, everybody, 500)
    await clear(server)
    result["the same without the land's animals, ms"] = await tick_cost(server, everybody, 500)
    for p in everybody:
        await p.leave()
    return result


async def main():
    ask = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ask.add_argument("programs", nargs="+", metavar="name=program")
    ask.add_argument("--rounds", type=int, default=4, help="an even number, so that each program goes first as often")
    ask.add_argument("--packages", type=pathlib.Path, help="a mods folder for the programs whose name ends in +")
    ask.add_argument("--packets", default=HERE.parent / "steel-upstream/steel-registry/build_assets/packets.json")
    asked = ask.parse_args()
    programs = [p.split("=", 1) for p in asked.programs]
    packets = Packets(asked.packets)
    found = {name: [] for name, _ in programs}
    with tempfile.TemporaryDirectory(prefix="weld-compare-", ignore_cleanup_errors=True) as root:
        for n in range(asked.rounds):
            for name, program in programs[n % len(programs):] + programs[: n % len(programs)]:
                program = str(pathlib.Path(program).resolve())
                server = Server(program, pathlib.Path(root) / f"{n}-{name.replace('+', '-packages')}", asked.packages if name.endswith("+") else None)
                try:
                    found[name].append(await work(server, packets))
                except RuntimeError as e:
                    print(f"round {n + 1}, {name}: left out, {e}", flush=True)
                    continue
                finally:
                    server.stop()
                print(f"round {n + 1}, {name}: " + ", ".join(f"{k}: {v:.2f}" for k, v in found[name][-1].items()), flush=True)
    if none := [name for name, rounds in found.items() if not rounds]:
        raise SystemExit(f"no round worked for {none}")
    first = programs[0][0]
    print("\n| | " + " | ".join(found) + " |\n|---|" + "---|" * len(found))
    for what in found[first][0]:
        middle = {name: statistics.median(r[what] for r in rounds) for name, rounds in found.items()}
        cells = [f"{v:.2f} [{min(r[what] for r in found[name]):.2f} to {max(r[what] for r in found[name]):.2f}]" + ("" if name == first or not middle[first] else f" ({v / middle[first]:.2f}×)") for name, v in middle.items()]
        print(f"| {what} | " + " | ".join(cells) + " |")


if __name__ == "__main__":
    asyncio.run(main())
