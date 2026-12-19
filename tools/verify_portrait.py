"""Offline portrait recipes, return-mask and image-layer regression checks.

Run with a built copy of LumaIsle. Optional photo inputs stay local.
Requires Pillow and NumPy. This script never calls a generation service.
"""

import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import subprocess
import tempfile

import numpy as np
from PIL import Image


def rgb(path):
    with Image.open(path) as image:
        return np.asarray(image.convert("RGB"), dtype=np.int16)


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def save(path, obj):
    path.write_text(json.dumps(obj, ensure_ascii=False, indent=2), encoding="utf8")
    return path


def exchange(app, folder):
    # A mock return with a known cast on both sides of the selection.
    y, x = np.indices((720, 960))
    base = np.stack([62 + 90*x//960, 94 + 72*y//720, 120 + 40*x//960], 2).astype(np.uint8)
    src = folder / "chart.png"
    Image.fromarray(base).save(src)
    original = digest(src)
    mask = {"shape": "rectangle", "outline": [[30, 24], [72, 75]]}
    doc = save(folder / "base.json", {"params": {"local_layers": [mask]}})
    job = json.loads(app("prepare-edit", "--project", doc, "-i", src, "-o", folder,
                         "--prompt", "test patch", "--selection", "1"))
    task = Path(job["dir"])
    upload = task / "upload"
    data = rgb(upload / "01-image.png")
    with Image.open(upload / "02-mask.png") as image:
        white = np.asarray(image) > 0
    target = np.array([58, 116, 166])
    data[white] = target
    data += np.array([16, -9, 12], dtype=np.int16)
    mock = folder / "return.png"
    Image.fromarray(data.astype(np.uint8)).save(mock)
    errors = []
    for amount in ("0", "100"):
        out = json.loads(app("finish-edit", "--task", task, "-i", mock, "--match-light", amount))
        with Image.open(out["layer"]) as image:
            alpha = np.asarray(image)[:, :, 3]
        merged = rgb(out["merged"])
        assert np.array_equal(merged[alpha == 0], base[alpha == 0])
        errors.append(float(np.abs(merged[220:495, 344:624] - target).mean()))
    assert errors[0] > 10 and errors[1] < 0.5
    options = save(folder / "layer.json", {"params": {
        "image_layers": [{"path": out["layer"], "scale": 100}]}})
    grade = {"exposure": 12, "contrast": 5, "temperature": -7, "tint": 5, "saturation": 10}
    edit = save(folder / "edit.json", [
        {"name": "mix_layer", "arguments": {"index": 1, "grade": grade}}])
    common = ["ai", "--only-layer", "1", "-i", src, "--project", options]
    project, png = folder / "graded.json", folder / "graded.png"
    app(*common, "--replay", edit, "--out-project", project, "-o", png)
    graded = rgb(png)
    assert np.array_equal(graded[alpha == 0], merged[alpha == 0])
    assert np.sum((graded != merged).any(2)) > 1000
    for target_file in ("again.png", "layers.psd"):
        app("process", "-i", src, "--project", project, "-o", folder / target_file)
    assert digest(folder / "again.png") == digest(png)
    app("process", "-i", folder / "layers.psd", "-o", folder / "psd.png")
    difference = int(np.abs(rgb(folder / "psd.png") - graded).max())
    assert difference <= 1
    invalid = save(folder / "invalid.json", [
        {"name": "adjust_photo", "arguments": {"params": {"exposure_c": 50}}}])
    app(*common, "--replay", invalid, "-o", folder / "reject.png", reject=True)
    assert not (folder / "reject.png").exists() and digest(src) == original
    app("ai", "-i", src, "--portrait-style", "natural", "-o", folder / "no-face.png", reject=True)
    assert not (folder / "no-face.png").exists()
    # Keeping the local grade must not bake it twice on the handoff.
    mask["exposure"] = 26
    graded_doc=save(folder/"preserve.json", {"params":{"local_layers":[mask]}})
    task=Path(json.loads(app("prepare-edit","--project",graded_doc,"-i",src,"-o",folder,
        "--prompt","preserve","--selection","1","--preserve-grade"))["dir"])
    app("process","-i",src,"--project",graded_doc,"-o",folder/"source-graded.png")
    staged=rgb(task/"private"/"base.png")
    assert np.array_equal(staged,rgb(folder/"source-graded.png"))
    assert np.sum((staged!=base).any(2))>1000
    print("PASS  local grade preserved once in generation draft")
    print("PASS  simulated return | mean patch error", errors, "| outside 0 | PSD max", difference)


def portrait(app, source, folder, index):
    folder.mkdir()
    original = digest(source)
    src = folder / "working.png"
    app("process", "-i", source, "--working-px", "1600", "--drop-exif", "-o", src)
    image = rgb(src)
    h, w = image.shape[:2]
    diagnosis = json.loads(app("ai", "-i", src, "--diagnose-portrait"))
    if not diagnosis["faces"]:
        print("SKIP ", index, "no reliable target")
    else:
        for style in ("auto", "natural", "airy", "editorial"):
            trace, project = folder / f"{style}-trial.json", folder / f"{style}.json"
            out, replay = folder / f"{style}.png", folder / f"{style}-replay.png"
            app("ai", "-i", src, "--portrait-style", style, "--trace", trace,
                "--out-project", project, "-o", out)
            plan = json.loads(trace.read_text("utf8"))["portrait"]
            assert plan["suggested"] and plan["recipe"]["style"] in ("natural", "airy", "editorial")
            if style != "auto":
                assert plan["recipe"]["style"] == style
            comparison = plan["comparison"]
            assert comparison["automatic"] == (style == "auto")
            assert 1 <= comparison["candidates"] <= (6 if style == "auto" else 2)
            for snapshot in ("before", "after"):
                if comparison[snapshot]:
                    assert all(1 <= v <= 10 for v in comparison[snapshot].values())
                else:
                    assert comparison["notice"]
            assert plan["preview_edge"] == 1600
            app("ai", "-i", src, "--replay", trace, "-o", replay)
            assert digest(out) == digest(replay)
            edits = json.loads(project.read_text("utf8"))["liquify"]["faces"]
            area = np.zeros((h, w), dtype=bool)
            for person in edits:
                assert all(person[k] == 0 for k in ("jaw", "slim", "smile", "eye_size", "restore"))
                x, y, u, v = person["bbox"]
                area[int(y*h):math.ceil((y+v)*h), int(x*w):math.ceil((x+u)*w)] = True
            delta = (rgb(out) != image).any(2)
            assert not delta[~area].any()
            print("PASS ", index, style, "| people", len(plan["faces"]), "| changed", int(delta.sum()))
            if style == "auto":
                ballots = save(folder / "comparison.json", [
                    {"A": "明透", "B": "自然", "choice": "B"},
                    {"A": "质感", "B": "自然", "choice": "都可以"},
                ])
                saved = folder / "preferred.json"
                app("ai", "-i", src, "--portrait-style", "auto", "--portrait-preferences",
                    ballots, "--trace", saved)
                prefs = json.loads(saved.read_text("utf8"))["portrait"]["comparison"]
                assert prefs["local_preference"]
                assert "weights" not in saved.read_text("utf8")
    assert digest(source) == original


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=Path)
    parser.add_argument("photos", type=Path, nargs="*")
    args = parser.parse_args()
    exe = args.executable.resolve(strict=True)
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        env = {k: v for k, v in os.environ.items() if not k.startswith("LUMAISLE_")}
        env.update(LUMAISLE_AI_URL="http://127.0.0.1:1/v1", LUMAISLE_AI_LOG="0",
                   LUMAISLE_AI_CONFIG=str(root / "none"), LUMAISLE_PACKS=str(root / "absent"),
                   RAYON_NUM_THREADS="3")

        def app(*argv, reject=False):
            proc = subprocess.run([exe, *argv], env=env, cwd=root, timeout=240, capture_output=True)
            if (proc.returncode == 0) == reject:
                raise RuntimeError(proc.stderr.decode("utf8", "replace")[:280] or "unexpected status")
            return proc.stdout

        exchange(app, root)
        for n, photo in enumerate(args.photos, 1):
            portrait(app, photo.resolve(strict=True), root / str(n), n)


if __name__ == "__main__":
    main()
