#!/usr/bin/env python3
"""Check the runs of the shared hook prototype (docs/analysis/game-bench.md §148.4).

python3 research/check_hook_share.py LOG [LOG...]   (doctor_platform.log files)

The order in which the mods start is read from the log. Places 1 to 4 must
come out the same for every order; place 5, where one mod asks for an
exclusive hook, belongs to whoever came first.
"""

import argparse
import re
from pathlib import Path


def require(ok, label):
    if not ok:
        raise ValueError(label)


def check(path):
    text = path.read_text()
    asked = re.findall(r"mod: share ([AB]) results=(\S+) mixed=(\S+) again=(\S+) "
                       r"inside=(\S+) wrong=(\S+)", text)
    ran = {(int(p), who): int(n) for p, who, n in
           re.findall(r"mod: share place=(\d) ran=(\w+) frames=(\d+)", text)}
    require("mod: share ticks=60" in text, f"{path}: too short")
    if not asked:
        require(not ran, f"{path}: control: {ran}")
        print(f"{path.parent.name}: control, no hooks")
        return
    order = "".join(a[0] for a in asked)
    require(sorted(order) == ["A", "B"], f"{path}: {asked}")
    for number, (who, results, mixed, again, inside, wrong) in enumerate(asked):
        require(results == "0,0,0,0", f"{path}: {who}: {results}")
        require(mixed == ("0" if number == 0 else "-3"), f"{path}: {who}: mixed {mixed}")
        require((again, inside, wrong) == ("-3", "-3", "-3"), f"{path}: {who}: refusals")
    want = {1: "AB", 2: "BA", 3: "AB", 4: "A", 5: order[0]}
    require({p: who for p, who in ran} == want and len(ran) == 5, f"{path}: {ran}")
    for (place, _), frames in ran.items():
        require(frames >= 59, f"{path}: place {place}: {frames} frames")
    first = text.index("t_share.asi: calling") < text.index("mod: share " + order[0])
    print(f"{path.parent.name}: mods {order}, prototype {'first' if first else 'last'}: "
          + ", ".join(f"{p}={who}x{ran[p, who]}" for p, who in sorted(want.items())))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("log", type=Path, nargs="+")
    for path in parser.parse_args().log:
        check(path)


if __name__ == "__main__":
    main()
