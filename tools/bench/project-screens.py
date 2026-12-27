#!/usr/bin/env python3
"""Exercise the project browser in eight window sizes. Use test copies.

Only settings and screenshots are isolated here. The editor opens the
specified project normally and may update its derived data. No edits are
requested. Inspect the resulting screenshots for clipping and load errors.
"""

import argparse
import json
import os
from pathlib import Path
import struct
import subprocess
import tempfile

CASES = (
    (1366, 768, 1, "ru"),
    (1920, 1080, 1.25, "en"),
    (2560, 1440, 1.5, "ru"),
    (3840, 2160, 2, "en"),
    (1600, 900, 1.25, "ru"),
    (1920, 1200, 1.5, "en"),
    (2560, 1080, 1.25, "ru"),
    (1280, 1024, 1, "en"),
)


def capture(args, number, project):
    w, h, scale, language = CASES[number - 1]
    shot = args.output.resolve() / f"{number}-{w}x{h}-{language}.png"
    command = [str(args.editor.resolve())]
    if args.xvfb:
        command = ["xvfb-run", "-a", "-s", f"-screen 0 {w}x{h}x24", *command]
    with tempfile.TemporaryDirectory() as config:
        # Keep capture presets inherited from other tests out of this run.
        env = {k: v for k, v in os.environ.items() if not k.startswith("DOCTOR_TOOLKIT_GUI_")}
        env.update(
            DOCTOR_TOOLKIT_CONFIG_DIR=config,
            DOCTOR_TOOLKIT_GUI_PROJECT=str(project.resolve()),
            DOCTOR_TOOLKIT_GUI_OPEN_PROJECT=str(project.resolve()),
            DOCTOR_TOOLKIT_GUI_SHOT=str(shot),
            DOCTOR_TOOLKIT_GUI_SHOT_FRAMES=str(args.frames),
        )
        game = json.dumps(str(args.game.resolve()), ensure_ascii=False)
        (Path(config) / "settings.toml").write_text(
            f'language = "{language}"\nui_scale = {scale:.2f}\n'
            f"[window]\nwidth = {w}.0\nheight = {h}.0\nmaximized = false\n"
            f"[games.{game}]\nskip_first_run = true\n",
            encoding="utf-8",
        )
        subprocess.run(command, env=env, check=True, timeout=args.timeout)
    with shot.open("rb") as png:
        header = png.read(24)
    if header[:8] != b"\x89PNG\r\n\x1a\n" or header[12:16] != b"IHDR":
        raise ValueError(f"{shot}: missing PNG header")
    actual = struct.unpack(">II", header[16:24])
    print(f"{shot.name}  scale {scale}  captured {actual[0]}x{actual[1]}", flush=True)
    # A native window manager may adjust dimensions for system DPI and work area.
    if args.xvfb and actual != (w, h):
        raise ValueError(f"expected a {w}x{h} client area on the virtual display")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("editor", type=Path)
    parser.add_argument("game", type=Path, help="test installation bound to the projects")
    parser.add_argument("output", type=Path, help="new directory for the screenshots")
    parser.add_argument("projects", nargs="+", type=Path, help="one test project or eight in order")
    parser.add_argument("--case", type=int, choices=range(1, len(CASES) + 1))
    parser.add_argument("--frames", type=int, default=355)
    parser.add_argument("--timeout", type=int, default=300, help="seconds per window")
    parser.add_argument("--xvfb", action="store_true", help="use a fresh Linux virtual display per case")
    args = parser.parse_args()
    if not args.editor.is_file() or not args.game.is_dir():
        parser.error("check the editor executable and game directory")
    if len(args.projects) not in (1, len(CASES)):
        parser.error("supply one project to repeat or eight individual projects")
    if args.frames < 1 or args.timeout < 1:
        parser.error("frames and timeout must be positive")
    for project in args.projects:
        if not (project / "project.toml").is_file():
            parser.error(f"{project}: project.toml missing")
    args.output.mkdir(parents=True, exist_ok=False)
    projects = args.projects * len(CASES) if len(args.projects) == 1 else args.projects
    for number, project in enumerate(projects, 1):
        if args.case is None or number == args.case:
            capture(args, number, project)


if __name__ == "__main__":
    main()
