#!/usr/bin/env python3
"""Read the motion and expression parameters of PC 1.0.789.0 pad files.

Run with the two raw resources from 'doctor-toolkit dump' as arguments.
Offsets and the limits of the interpretation are in docs/formats/resource-types.md §8.1.
"""

import argparse
import json
import math
from pathlib import Path
import struct

from enum_values import emotions

# The channel indices at 0x007EF360 are relative to the 128 floats,
# not to the start of the record. The channel reader is 0x007F3200.
CHANNELS = {"eyelids": 11, "gaze": 17, "jaw": 23, "rotation_160": 29}

# Same order as the XYZ triples starting at 0x140. Names are lowercased
# to match rig-export. The executable binds the pose slots at 0x007FB040.
OFFSET_BONES = (
    "corrugator_l", "corrugator_r", "frontalis_l", "frontalis_r",
    "orboris_tm", "orboris_tl", "orboris_cl", "orboris_bl",
    "orboris_bm", "orboris_br", "orboris_cr", "orboris_tr",
    "levatlabsup_l", "levatlabsup_r", "cheek_ul", "cheek_ur",
)


def read_pad(path):
    data = path.read_bytes()
    if len(data) != 0x3C + 7 * 0x22C or struct.unpack_from("<I", data)[0] != 7:
        raise ValueError(f"{path.name}: expected seven PC records of 556 bytes")
    group, names = emotions(path)
    records = []
    for i, name in enumerate(names):
        start = 0x3C + i * 0x22C
        if struct.unpack_from("<I", data, start)[0] != 128:
            raise ValueError(f"{name}: expected 128 parameters")
        values = struct.unpack_from("<128f", data, start + 0x2C)
        if not all(map(math.isfinite, values)):
            raise ValueError(f"{name}: invalid float")

        def section(offset, count):
            index = (offset - 0x2C) // 4
            return values[index:index + count]

        records.append({
            "name": name,
            "channels": {key: values[k:k + 6] for key, k in CHANNELS.items()},
            "parameters_2c": section(0x2C, 11),
            "unassigned": section(0xB8, 7),
            "eyelids": section(0xD4, 15),
            "jaw_range": section(0x110, 2),
            "axis_scale": section(0x118, 3),
            "rotation_factors": section(0x124, 7),
            "offsets": [section(at, 3) for at in range(0x140, 0x200, 12)],
            "tail": section(0x200, 11),
        })
    return {"file": path.name, "set": group, "offset_bones": OFFSET_BONES, "emotions": records}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("pad", nargs="+", type=Path)
    print(json.dumps([read_pad(p) for p in parser.parse_args().pad], indent=2))
