"""Compare two local executables on the same sRGB to Display P3 TIFF16 job."""
import argparse
import ctypes
import hashlib
import json
import os
from pathlib import Path
from statistics import median
import subprocess
import tempfile
from time import perf_counter_ns

import numpy as np
from PIL import Image


def peak(process):
    if os.name != "nt":
        return None
    from ctypes import wintypes

    class Counters(ctypes.Structure):
        _fields_ = [("cb", wintypes.DWORD), ("faults", wintypes.DWORD)] + [
            (name, ctypes.c_size_t) for name in ("peak_ws", "ws", "peak_pool", "pool",
                                                  "peak_nonpaged", "nonpaged", "file", "peak_file")]
    c = Counters()
    c.cb = ctypes.sizeof(c)
    call = ctypes.windll.psapi.GetProcessMemoryInfo
    call.argtypes = (wintypes.HANDLE, ctypes.POINTER(Counters), wintypes.DWORD)
    call.restype = wintypes.BOOL
    if not call(int(process._handle), ctypes.byref(c), c.cb):
        raise ctypes.WinError()
    return round(c.peak_ws / 2**20, 2)


def pixel_digest(path):
    """Check complete 16-bit strip payloads, excluding the ICC creation timestamp."""
    with Image.open(path) as im:
        t = im.tag_v2
        assert im.format == "TIFF" and t[258] == (16, 16, 16) and t[259] == 1
        assert t[34675][16:20] == b"RGB "
        offsets, sizes = t[273], t[279]
        assert sum(sizes) == im.width * im.height * 6
    h = hashlib.sha256()
    with path.open("rb") as f:
        for offset, size in zip(offsets, sizes):
            f.seek(offset)
            while size:
                b = f.read(min(2**20, size))
                if not b:
                    raise ValueError("truncated TIFF strip")
                h.update(b)
                size -= len(b)
    return h.hexdigest()


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("before", type=Path)
    cli.add_argument("after", type=Path)
    cli.add_argument("--width", default=2400, type=int)
    cli.add_argument("--rounds", default=7, type=int)
    args = cli.parse_args()
    w, h = args.width, args.width * 2 // 3
    if not (300 <= w <= 8192 and 3 <= args.rounds <= 30):
        cli.error("width 300..8192, rounds 3..30")
    programs = [p.resolve(strict=True) for p in (args.before, args.after)]
    with tempfile.TemporaryDirectory(prefix="LumaIsle colour timing ") as d:
        root = Path(d)
        opts = {}
        if os.name == "nt":
            si = subprocess.STARTUPINFO()
            si.dwFlags |= subprocess.STARTF_USESHOWWINDOW
            si.wShowWindow = subprocess.SW_HIDE
            opts = dict(startupinfo=si, creationflags=subprocess.CREATE_NO_WINDOW)
        env = dict(os.environ, RAYON_NUM_THREADS="4", OMP_NUM_THREADS="3", OPENBLAS_NUM_THREADS="1",
                   APPDATA=d, LOCALAPPDATA=d, LUMAISLE_AI_URL="http://127.0.0.1:1/v1",
                   LUMAISLE_AI_KEY="", LUMAISLE_PACKS=str(root / "empty"))
        x, y = np.arange(w, dtype=np.uint16), np.arange(h, dtype=np.uint16)[:, None]
        frame = np.empty((h, w, 3), dtype=np.uint8)
        frame[:, :, 0] = x // 11 + y // 7
        frame[:, :, 1] = y // 9
        frame[:, :, 2] = x // 8
        Image.fromarray(frame).save(root / "input.png", compress_level=3)
        del frame
        digests = set()
        reports = []
        for exe in programs:
            version = subprocess.check_output([exe, "--version"], cwd=d, env=env, **opts).decode().strip()
            reports.append(dict(version=version, milliseconds=[], peakMiB=[]))
        for n in range(-1, args.rounds):
            for i in ((0, 1) if n % 2 == 0 else (1, 0)):
                exe, result = programs[i], reports[i]
                job = [exe, "process", "-i", "input.png", "--color-space", "display-p3",
                       "--tiff16", "--cpu", "-o", "output.tiff"]
                start = perf_counter_ns()
                with subprocess.Popen(job, cwd=d, env=env, stdout=subprocess.PIPE,
                                      stderr=subprocess.PIPE, **opts) as proc:
                    try:
                        stdout, stderr = proc.communicate(timeout=240)
                    except subprocess.TimeoutExpired:
                        proc.kill()
                        raise
                    elapsed = (perf_counter_ns() - start) / 1e6
                    if proc.returncode:
                        raise RuntimeError((stdout + stderr).decode("utf8", "replace")[-300:])
                    rss = peak(proc)
                if n >= 0:
                    result["milliseconds"].append(round(elapsed, 2))
                    if rss is not None:
                        result["peakMiB"].append(rss)
                output = root / "output.tiff"
                digests.add(pixel_digest(output))
                output.unlink()
        assert len(digests) == 1, "Output pixel data differ"
        for r in reports:
            r["medianMs"] = median(r["milliseconds"])
            if r["peakMiB"]:
                r["medianPeakMiB"] = median(r["peakMiB"])
        ratio = reports[1]["medianMs"] / reports[0]["medianMs"]
        print(json.dumps(dict(size=[w, h], threads=4, rounds=args.rounds, warmups=1,
                              order="alternating", rgb16Sha256=digests.pop(),
                              versions=reports, timeReductionPercent=round((1 - ratio) * 100, 2)),
                         ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
