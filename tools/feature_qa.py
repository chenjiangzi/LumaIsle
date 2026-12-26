"""Utilities for offline feature checks in a temporary directory."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

from PIL import Image


class Check:
    def __init__(self, description):
        parser = argparse.ArgumentParser(description=description)
        parser.add_argument("exe", type=Path)
        parser.add_argument("--gui", action="store_true")
        args = parser.parse_args()
        self.app = args.exe.resolve(strict=True)
        self.gui = args.gui
        self.folder = tempfile.TemporaryDirectory(prefix="光屿 QA ")
        self.root = Path(self.folder.name)
        self.env = dict(os.environ, LUMAISLE_AI_URL="http://127.0.0.1:1/v1",
                        LUMAISLE_AI_CONFIG=str(self.root / "offline.json"),
                        LUMAISLE_AI_LOG="0", LUMAISLE_AI_KEY="",
                        LUMAISLE_PACKS=str(self.root / "empty-packs"),
                        PYTHONDONTWRITEBYTECODE="1", PYTHONUTF8="1",
                        OMP_NUM_THREADS="3", OPENBLAS_NUM_THREADS="1", RAYON_NUM_THREADS="4")
        for name in ("APPDATA", "LOCALAPPDATA"):
            (self.root / name).mkdir()
            self.env[name] = str(self.root / name)
        for name in ("a", "b", "c"):
            filename = f"{name}.png"
            shutil.copyfile(self.app.parent / "docs" / "lab" / filename, self.root / filename)
        self.signatures = {n: self.sha(n) for n in ("a.png", "b.png", "c.png")}

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        try:
            for name, original in self.signatures.items():
                if self.sha(name) != original:
                    raise RuntimeError(f"Original modified: {name}")
        finally:
            self.folder.cleanup()

    def sha(self, name):
        return hashlib.sha256((self.root / name).read_bytes()).hexdigest()

    def exists(self, name):
        return (self.root / name).exists()

    def write(self, name, data):
        (self.root / name).write_text(json.dumps(data, ensure_ascii=False), "utf8")

    def read(self, name):
        return json.loads((self.root / name).read_text("utf8"))

    def image(self, name):
        with Image.open(self.root / name) as im:
            return im.convert("RGB")

    def run(self, *parts, reject=False):
        opts = {}
        if os.name == "nt":
            si = subprocess.STARTUPINFO()
            si.dwFlags |= subprocess.STARTF_USESHOWWINDOW
            si.wShowWindow = subprocess.SW_HIDE
            opts = dict(startupinfo=si, creationflags=subprocess.CREATE_NO_WINDOW)
        response = subprocess.run([self.app, *parts, "--cpu"], cwd=self.root,
                                  env=self.env, capture_output=True, timeout=180, **opts)
        if response.returncode != int(reject):
            detail = (response.stderr + response.stdout).decode("utf8", "replace")[-400:]
            raise RuntimeError(f"{parts[0]} returned {response.returncode}. {detail}")
        return response.stdout.decode("utf8", "replace")
