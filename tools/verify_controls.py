"""Isolated public-file + synthetic offline pixel benchmark; no model service requests."""

import argparse
import hashlib
import json
import os
import subprocess
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import numpy as np
from PIL import Image

parser = argparse.ArgumentParser(
    description="Render each slider locally using the packaged LumaIsle binary."
)
parser.add_argument("executable", type=Path)
parser.add_argument(
    "images",
    type=Path,
    help="Directory containing n05.jpg, n06.jpg, p01.jpg, p02.jpg and p11.jpg",
)
parser.add_argument("--report", type=Path, required=True)
args = parser.parse_args()
exe = args.executable.resolve(strict=True)
base = args.images.resolve(strict=True)
q = args.report.resolve().parent
if args.report.exists():
    parser.error("Choose an unused report path")
q.mkdir(parents=True, exist_ok=True)
env = {k: v for k, v in os.environ.items() if not k.startswith("LUMAISLE_")}
env.update(
    LUMAISLE_AI_URL="http://127.0.0.1:1/v1",
    LUMAISLE_AI_CONFIG=str(q / "off"),
    LUMAISLE_AI_LOG="0",
    LUMAISLE_PACKS=str(q / "no-packs"),
    RAYON_NUM_THREADS="2",
)


def run(*args):
    p = subprocess.run(
        [exe, *args], env=env, cwd=exe.parent, timeout=90, capture_output=True
    )
    if p.returncode != 0:
        raise RuntimeError(p.stderr.decode("utf8", "replace")[:104])
    return p.stdout


spec = json.loads(run("ai-tools"))["controls"]


def setup(s):
    k = s["key"]
    g = s["group"]
    opts = {}
    value = round(s["range"][1] * 0.68, 1)
    if s["default"] > 0:
        value = s["range"][0] if s["range"][0] >= 0 else -33
    if s["choices"]:
        value = 0 if s["default"] != 0 else s["choices"][min(3, len(s["choices"]) - 1)]
    if k.startswith("Remove_") and k != "Remove_freckles_and_acne":
        opts = {"Remove_freckles_and_acne": 83}
    if k == "cloth_prop_protect":
        opts = {"cloth_smooth": 68, "cloth_large_fold": 85, "cloth_detail": 60}
    if k.startswith(("High_frequency", "Low_frequency")):
        opts = {
            "High_low_sliderA_body_value"
            if k.endswith("body")
            else "High_low_sliderA_value": 80
        }
    if k.startswith("skin_unify_body_"):
        opts = {"skin_unify_body": 85, "skin_unify_face": 62}
    if g == 3 and k != "color_match_strength":
        opts = {"color_match_strength": 80}
    if k in ("idphoto_edge", "idphoto_opacity"):
        opts = {"idphoto_bg_color": 3}
    if k.startswith("bg_focus") or k.startswith("bg_bokeh"):
        opts = {
            "bg_depth_blur": 78,
            "bg_focus_mode": 1,
            "bg_focus_width": 31,
            "bg_bokeh_shape": 1,
            "bg_bokeh_gain": 80,
        }
        if k == "bg_focus_angle":
            opts["bg_focus_mode"] = 2
        if k == "bg_focus_mode":
            value = 2
        if k == "bg_bokeh_shape":
            value = 3
        if k == "bg_bokeh_gain":
            value = 0
        if k == "bg_focus_width":
            value = 10
        if k == "bg_focus_feather":
            value = 85
        if k == "bg_focus_angle":
            value = 52
    if g == 6 or g == 7:
        if k.endswith("_degree"):
            opts = {k.replace("_degree", "_choice"): 30}
            value = 15
    if g == 14:
        value = 25
    if g == 18:
        if k.endswith("_h"):
            opts = {k[:-2] + "_s": 65}
            value = 160
        if k in ("cg_balance", "cg_blend"):
            opts = {
                "cg_shadows_s": 68,
                "cg_highlights_s": 61,
                "cg_shadows_h": 219,
                "cg_highlights_h": 27,
            }
    if k.startswith("detail_sharp_") and k != "detail_sharp_amount":
        opts = {"detail_sharp_amount": 105}
    if k in ("detail_noise_detail", "detail_noise_contrast"):
        opts = {"detail_noise_luminance": 90}
    if k == "detail_noise_smoothness":
        opts = {"detail_noise_color": 90}
    if k.startswith("effects_grain_") and k != "effects_grain_amount":
        opts = {"effects_grain_amount": 75}
    if k in ("light_angle", "light_elevation", "light_warmth", "light_softness"):
        opts = {"light_strength": 70}
    if k in ("light_glow_radius", "light_glow_threshold"):
        opts = {"light_glow": 85}
    src = "p02" if k == "reduce_forehead_wrinkles" else "n05"
    if k.startswith("cloth_") or g == 8:
        src = "n06"
    if g == 17:
        src = "chart"
    if g == 19:
        src = "p01"
    if g in (15, 18, 20, 21):
        src = "p11"
    if k.startswith("face_light_"):
        src = "n05"
        if k not in ("face_light_strength", "face_light_eye"):
            opts = {"face_light_strength": 80}
    if k.startswith(("subject_", "background_light_")):
        src = "n05"
        if k == "subject_background_feather":
            opts = {"subject_light_strength": 55, "background_light_strength": -45}
    if k == "light_balance":
        # This control only fills a subject darker than the background.
        # Keep n05 as the negative case and test the response on backlit p01.
        src = "p01"
    if k.startswith("light_match_"):
        src = "n05"
        if k != "light_match_strength":
            opts = {"light_match_strength": 75}
    return src, opts, value


with tempfile.TemporaryDirectory(dir=q) as tmp:
    work = Path(tmp)
    for n in ("n05", "n06", "p01", "p11", "p02"):
        src = base / (n + ".jpg")
        run(
            "process",
            "-i",
            src,
            "--drop-exif",
            "--working-px",
            "880",
            "-o",
            work / (n + ".png"),
        )
    (work / "chart.png").write_bytes(
        (Path(__file__).resolve().parent.parent / "test-photos/chart.png").read_bytes()
    )
    cube = work / "warm.cube"
    cube.write_text("LUT_1D_SIZE 2\n0.02 0.05 0.12\n0.91 0.88 0.81\n", encoding="ascii")

    def frame(src, opts, g):
        unique = hashlib.sha256(
            json.dumps([src, opts, g], sort_keys=True).encode()
        ).hexdigest()[:16]
        filename = work / (unique + ".png")
        if not filename.is_file():
            f = work / (unique + ".json")
            f.write_text(json.dumps(opts), encoding="utf-8")
            extra = (
                ["--reference", work / ("p11.png" if g == 3 else "n06.png")]
                if g == 3 or g == 20 and src == "n05"
                else (["--lut", cube] if g == 14 else [])
            )
            run(
                "process",
                "--working-px",
                "880",
                "--params",
                f,
                "-i",
                work / (src + ".png"),
                "-o",
                filename,
                *extra,
            )
        with Image.open(filename) as img:
            return np.asarray(img.convert("RGB")).astype(np.int16)

    cases = []
    for idx, s in enumerate(spec):
        src, o, v = setup(s)
        cases.append([s, src, o, v])
    # Prepare the shared starting renders once, then each slider independently.
    for s, src, params, value in cases:
        frame(src, params, s["group"])

    balanced = frame("n05", {}, 20)
    if not np.array_equal(balanced, frame("n05", {"light_balance": 68}, 20)):
        raise AssertionError("Backlight correction changed the non-backlit control")
    response = frame("p01", {"light_balance": 68}, 20) - frame("p01", {}, 20)
    if not (response.min() < 0 < response.max()):
        raise AssertionError("Expected both subject fill and background reduction")
    print("Backlight positive and negative controls passed", flush=True)

    def check(item):
        s, src, params, value = item
        key = s["key"]
        group = s["group"]
        rec = dict(key=key, group=group, source=src, auxiliary=params, value=value)
        try:
            x = frame(src, params, group)
            y = frame(src, {**params, key: value}, group)
            delta = np.max(np.abs(x - y), axis=2)
            rec.update(
                changed=int(np.count_nonzero(delta)),
                above_one=int(np.sum(delta > 1)),
                max=int(delta.max()),
                mean=round(float(delta.mean()), 6),
            )
        except Exception as e:
            rec.update(error=type(e).__name__, changed=0)
        return rec

    with ThreadPoolExecutor(max_workers=2) as pool:
        result = []
        for rec in pool.map(check, cases):
            result.append(rec)
            if not rec["changed"] or len(result) % 20 == 0:
                print(
                    len(result),
                    rec["key"],
                    rec["changed"],
                    rec.get("error", ""),
                    flush=True,
                )
        with args.report.open("x", encoding="utf8", newline="\n") as report:
            report.write(json.dumps(result, ensure_ascii=False, indent=2) + "\n")
    print(
        "checked",
        len(result),
        "visible",
        sum(x["changed"] > 0 for x in result),
        "errors",
        sum("error" in x for x in result),
        flush=True,
    )

if len(result) != len(spec) or any("error" in r or not r["changed"] for r in result):
    raise SystemExit(1)
