"""What each of Weld's hooks costs, compared with what it cost before (bench/costs.toml).

    python bench/costs.py            measures and compares; fails when something got half as slow again
    python bench/costs.py --write    records today's costs instead

Builds Weld's tests at full optimisation first (over ten minutes the first time), then runs the timing tests three times and takes the
middle. Computers differ, so each cost is compared after scaling by a few fixed pieces of work measured in the same run. Leave the
computer alone meanwhile. Run it before a release, and after a change to a path every hook takes.
"""

import argparse
import os
import pathlib
import re
import statistics
import subprocess
import sys
import tomllib

ROOT = pathlib.Path(__file__).resolve().parent.parent
COSTS = ROOT / "bench/costs.toml"
WORK = ROOT / "steel-work"
# Work Weld has no part in: how fast this computer is.
FIXED = ["the clock, once", "a block read in the world", "catching a panic", "cow"]
SLOWER = 1.5
# Animals sometimes look for a way off the test's small island for a long time, SteelMC's cows too.
LEFT_OUT = ["a mod's animal"]


def build():
    weld = ROOT / "target/release" / ("weld.exe" if os.name == "nt" else "weld")
    subprocess.run(["cargo", "build", "-q", "--release"], cwd=ROOT, check=True)
    command = [weld, "steel", "cargo", "test", "--config", 'profile.weld-bench.inherits="weld-dev"', "--config", "profile.weld-bench.opt-level=3"]
    out = subprocess.run([*command, "--profile", "weld-bench", "-p", "steel-core", "--lib", "--no-run"], cwd=ROOT, capture_output=True, text=True, encoding="utf-8", errors="replace")
    found = re.findall(r"Executable .*\((.*)\)", out.stdout + out.stderr)
    if out.returncode or not found:
        sys.exit("building failed:\n" + (out.stdout + out.stderr)[-3000:])
    return WORK / found[-1]


def measure(program):
    packages = WORK / "target/weld-test-packages"
    if not packages.exists():
        sys.exit("run `weld steel test` once first: it builds the test packages")
    asked = ["--include-ignored", "--nocapture", "--test-threads=1", "--skip", "scan_timing", "_timing", "measure_a_random"]
    out = subprocess.run([program, *asked], cwd=WORK / "steel-core", env={**os.environ, "WELD_TEST_PACKAGES": str(packages)}, capture_output=True, text=True, encoding="utf-8", errors="replace")
    if out.returncode:
        sys.exit("a measurement failed:\n" + out.stdout[-3000:])
    costs = {}
    for line in out.stdout.splitlines():
        line = re.sub(r"^test \S+ \.\.\. ", "", line)
        for part in line.split("; "):
            found = re.findall(r"(?:^|, |: )([^:]*?):? ([\d.]+) (ns|µs)", part)
            # What they're all about stands before the first: "a tick of one block: asleep 122 ns, awake 863 ns".
            about = part[: part.index(found[0][0])] if found else ""
            for what, number, unit in found:
                costs[about + what] = float(number) * (1000 if unit == "µs" else 1)
    return costs


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    ask = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ask.add_argument("--write", action="store_true")
    ask.add_argument("--program", help="a test program that is built already")
    asked = ask.parse_args()
    program = asked.program or build()
    runs = [measure(program) for _ in range(3)]
    now = {what: statistics.median(run[what] for run in runs if what in run) for what in runs[0]}
    now = {what: ns for what, ns in now.items() if not any(left in what for left in LEFT_OUT)}

    if asked.write:
        lines = ["# What each piece costs in ns, from `python bench/costs.py --write`. Compared after scaling, see there.", ""]
        lines += [f'"{what}" = {ns:.1f}' for what, ns in now.items()]
        COSTS.write_text("\n".join(lines) + "\n", "utf-8")
        print(f"{len(now)} costs written to {COSTS}")
        return
    before = tomllib.loads(COSTS.read_text("utf-8"))
    fixed = [now[what] / before[what] for what in now if what in before and any(what.endswith(f) for f in FIXED)]
    computer = statistics.median(fixed)
    print(f"this computer takes {computer:.2f} times as long as the one the costs are from\n")
    slower = []
    for what, ns in now.items():
        if what not in before:
            print(f"{'new':>8}  {ns:10.1f} ns  {what}")
            continue
        times = ns / before[what] / computer
        print(f"{times:7.2f}×  {ns:10.1f} ns  {what}")
        # A few ns more or less is chance.
        if times > SLOWER and ns - before[what] * computer > 10:
            slower.append(what)
    for what in before.keys() - now.keys():
        print(f"   gone                 {what}")
    if slower:
        sys.exit("\nslower than before:\n  " + "\n  ".join(slower))
    print("\nnothing got much slower")


if __name__ == "__main__":
    main()
