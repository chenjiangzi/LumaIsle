"""Reproduce the offline 960 px O-HAZE evaluation. Requires Pillow, NumPy and OpenCV.

Supply the original O-HAZE archive from https://data.vision.ee.ethz.ch/cvl/ntire18/o-haze/.
No archive paths are extracted. The only output is a JSON report on stdout.
"""
import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import subprocess
import tempfile
import zipfile

import cv2
import numpy as np
from PIL import Image


def measure(source, clean):
    """RGB MAE and PSNR, plus luminance SSIM on valid 11x11 Gaussian windows."""
    x, y = source.astype("float32"), clean.astype("float32")
    diff = x - y
    a = cv2.cvtColor(x, cv2.COLOR_RGB2GRAY)
    b = cv2.cvtColor(y, cv2.COLOR_RGB2GRAY)

    def avg(array):
        return round(float(array.mean()), 5)

    def blur(array):
        return cv2.GaussianBlur(array, (11, 11), 1.5)

    u, v = blur(a), blur(b)
    ssim = ((2 * u * v + 6.5025) * (2 * (blur(a * b) - u * v) + 58.5225)
            / ((u * u + v * v + 6.5025) * (blur(a * a) + blur(b * b) - u * u - v * v + 58.5225)))
    return dict(mae=avg(np.abs(diff)), psnr=round(10 * float(np.log10(255 ** 2 / max(.0001, avg(diff * diff)))), 4),
                ssim=avg(ssim[5:-5, 5:-5]))


def read_pair_image(archive, number, label):
    suffix = f"/{number:02}_outdoor_{label}.jpg".lower()
    matches = [e for e in archive.infolist() if e.filename.lower().endswith(suffix)]
    if len(matches) != 1 or matches[0].file_size > 80 * 1024 ** 2:
        raise ValueError(f"Expected one image for {number} {label}")
    with Image.open(io.BytesIO(archive.read(matches[0]))) as im:
        im.draft("RGB", (1500, 1300))
        rgb = im.convert("RGB")
        rgb.thumbnail((960, 960), Image.Resampling.LANCZOS)
        return rgb


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("archive", type=Path)
    args = parser.parse_args()
    cv2.setNumThreads(1)
    exe = args.exe.resolve(strict=True)
    rows = []
    with tempfile.TemporaryDirectory() as tmp, zipfile.ZipFile(args.archive) as archive:
        work = Path(tmp)
        env = {k: v for k, v in os.environ.items() if not k.upper().startswith("LUMA")}
        env.update(APPDATA=tmp, LOCALAPPDATA=tmp, LUMAISLE_AI_URL="http://127.0.0.1:1/v1", RAYON_NUM_THREADS="4")
        for idx in range(1, 46):
            hazy = read_pair_image(archive, idx, "hazy")
            target = np.array(read_pair_image(archive, idx, "GT"))
            hazy.save(work / "image.png", compress_level=2)
            png, trace = work / f"out-{idx}.png", work / f"trace-{idx}.json"
            subprocess.run([exe, "ai", "--cpu", "-i", "image.png", "--dehaze", "65", "--trace", trace,
                            "-o", png], cwd=tmp, env=env, capture_output=True, check=True, timeout=180)
            trial = json.loads(trace.read_text("utf8"))
            assert [c["key"] for c in trial["changes"]] == ["light_defog"]
            assert all(turn["transport"] == "offline" and turn["images"] == 0 for turn in trial["turns"])
            with Image.open(png) as result:
                assert result.size == hazy.size
                rows.append(dict(id=idx, amount=trial["changes"][0]["to"], before=measure(np.array(hazy), target),
                                 after=measure(np.array(result), target)))
            png.unlink()

    def aggregate(records):
        output = {}
        for metric in ("mae", "psnr", "ssim"):
            values = np.array([[r[k][metric] for k in ("before", "after")] for r in records])
            direction = -1 if metric == "mae" else 1
            output[metric] = dict(zip(("before", "after"), values.mean(axis=0).round(5).tolist()))
            output[metric]["improved"] = int(np.count_nonzero(direction * (values[:, 1] - values[:, 0]) > 0))
        return output

    with exe.open("rb") as stream:
        sha = hashlib.file_digest(stream, "sha256").hexdigest()
    print(json.dumps(dict(binary=sha, all=aggregate(rows), first12=aggregate(rows[:12]),
                          remaining33=aggregate(rows[12:]), pairs=rows), indent=2))


if __name__ == "__main__":
    main()
