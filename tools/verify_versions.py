"""Offline, temporary-file checks for named edits and non-destructive history."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

from PIL import Image


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("exe", type=Path)
    cli.add_argument("--gui", action="store_true")
    args = cli.parse_args()
    app = args.exe.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="LumaIsle history ") as folder:
        work = Path(folder)

        def run(*parts, reject=False):
            opts = {}
            if os.name == "nt":
                si = subprocess.STARTUPINFO()
                si.dwFlags |= subprocess.STARTF_USESHOWWINDOW
                si.wShowWindow = subprocess.SW_HIDE
                opts = dict(startupinfo=si, creationflags=subprocess.CREATE_NO_WINDOW)
            r = subprocess.run([app, *parts, "--cpu"], cwd=work, capture_output=True,
                               timeout=120, **opts)
            if r.returncode != int(reject):
                raise RuntimeError((r.stderr + r.stdout).decode("utf8", "replace")[-320:])

        def pixels(name):
            with Image.open(work / name) as im:
                return im.convert("RGB").tobytes()

        shutil.copyfile(app.parent / "docs/lab/c.png", work / "原片.png")
        original = hashlib.sha256((work / "原片.png").read_bytes()).digest()
        plan = [{"name": "adjust_photo", "arguments": {"params": {"exposure_c": 32}}}]
        (work / "plan.json").write_text(json.dumps(plan), "utf8")
        run("ai", "-i", "原片.png", "--replay", "plan.json", "--out-project", "版本.json",
            "-o", "first.png")
        doc = json.loads((work / "版本.json").read_text("utf8"))
        edit = {k: doc.get(k) for k in ("params", "raw", "crop", "liquify", "anchors", "cube")}
        edit["raw"] = edit["raw"] or {}
        edit["name"] = "提亮"
        doc["edit_versions"] = [edit, dict(edit, name="旧色表", cube="missing-table.cube")]
        doc["params"] = {}
        path = work / "有历史的工程.json"
        path.write_text(json.dumps(doc, ensure_ascii=False), "utf8")
        saved = path.read_bytes()
        command = ["process", "-i", "原片.png", "--project", path]
        run(*command, "-o", "current.png")
        run(*command, "--edit-version", "提亮", "-o", "named.png")
        assert pixels("first.png") == pixels("named.png") != pixels("current.png")
        for name in ("旧色表", "未知版本"):
            run(*command, "--edit-version", name, "-o", "bad.png", reject=True)
            assert not (work / "bad.png").exists()
        if args.gui:
            run("gui", "--params", path, "--panel", "编辑历史", "--screenshot", "history.png",
                "--quit", "--report", "state.log", "--export", "gui.png")
            assert pixels("gui.png") == pixels("current.png")
            assert (work / "history.png").stat().st_size > 1000
        assert saved == path.read_bytes()
        assert original == hashlib.sha256((work / "原片.png").read_bytes()).digest()
    print("PASS named edit, current recipe, missing and unknown versions, original and project intact")


if __name__ == "__main__":
    main()
