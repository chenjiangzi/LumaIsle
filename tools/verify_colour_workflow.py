"""Offline checks for ICC previews, layered PSD, and paired light profiles."""
import json
import struct
import sys
import zlib
from pathlib import Path

import cv2
import numpy as np
from PIL import Image

# The portable Python runs in isolated mode without a script directory.
sys.path.insert(0, str(Path(__file__).resolve().parent))
from feature_qa import Check
from verify_pro_engine import delta, rgb_profiles, tiff16


def chunk(tag, data):
    return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data))


def png16(q, name, pixels, profile):
    # OpenCV writes full-depth RGBA. Insert the ICC without quantizing through Pillow.
    order = [2, 1, 0] if pixels.shape[-1] == 3 else [2, 1, 0, 3]
    ok, encoded = cv2.imencode(".png", pixels[:, :, order])
    assert ok
    body = bytes(encoded)
    if profile:
        body = body[:33] + chunk(b"iCCP", b"RGB\x00\x00" + zlib.compress(profile)) + body[33:]
    (q.root / name).write_bytes(body)
    q.signatures[name] = q.sha(name)


def same_profile(a, b):
    return a[:24] == b[:24] and a[36:] == b[36:]


def check_icc(icc):
    d50 = bytes.fromhex("0000f6d6 00010000 0000d32d")
    assert icc[68:80] == d50, "Incorrect PCS illuminant"
    assert len(icc) % 4 == 0 and struct.unpack_from(">I", icc)[0] == len(icc)
    tags = struct.unpack_from(">I", icc, 128)[0]
    white = False
    for index in range(tags):
        key, offset, size = struct.unpack_from(">4sII", icc, 132 + 12 * index)
        assert offset % 4 == 0 and offset + size <= len(icc)
        if key == b"wtpt":
            assert icc[offset + 8:offset + 20] == d50
            white = True
    assert white


def read_psd(data, width, height, depth, profile):
    assert data[:6] == b"8BPS\0\1"
    assert struct.unpack_from(">HIIHH", data, 12) == (3, height, width, depth, 3)
    size = struct.unpack_from(">I", data, 30)[0]
    if depth == 16 or profile:
        assert data[34:40] == b"8BIM\x04\x0f"
        n = struct.unpack_from(">I", data, 42)[0]
        icc = data[46:46+n]
        assert icc[16:20] == b"RGB " and icc[36:40] == b"acsp"
        check_icc(icc)
        if profile:
            assert same_profile(icc, profile)
    group = 34 + size
    jump = struct.unpack_from(">I", data, group)[0]
    if depth == 16:
        assert data[group+4:group+12] == b"\0" * 8
        assert data[group+12:group+20] == b"8BIMLr16"
        offset = group+24
    else:
        offset = group+8
    count = struct.unpack_from(">h", data, offset)[0]
    end = group + 4 + jump
    assert data[end:end+2] == b"\0\0"
    p = np.frombuffer(data[end+2:], dtype=">u2" if depth == 16 else "u1")
    return p.reshape(3, height, width).transpose(1, 2, 0), count


def layers(q, profiles):
    width, height = 192, 112
    rng = np.random.default_rng(203)
    source = rng.integers(0, 65536, (height, width, 3), dtype=np.uint16)
    paint = rng.integers(0, 65536, (height, width, 4), dtype=np.uint16)
    paint[:13, :, 3] = 65535
    paint[20:40, :, 3] = 0
    for space in ("srgb", *profiles):
        profile = profiles.get(space)
        src, overlay = f"{space}-src.png", f"{space}-overlay.png"
        png16(q, src, source, profile)
        png16(q, overlay, paint, profile)
        spec = {"params": {"image_layers": [{"path": overlay, "scale": 100}]},
                "source": src, "raw": {"working_space": space},
                "export": {"format": "psd", "color_space": space, "psd_16_bit": True}}
        project = f"{space}-layers.json"
        q.write(project, spec)
        psd = space + ".psd"
        q.run("process", "-i", src, "--project", project, "-o", psd)
        body = (q.root / psd).read_bytes()
        pixels, count = read_psd(body, width, height, 16, profile)
        assert count == 3
        alpha = paint[:, :, 3:].astype(float) / 65535
        expected = np.rint(source * (1-alpha) + paint[:, :, :3] * alpha)
        assert delta(pixels, expected) <= 1
        q.run("process", "-i", psd, "--working-space", space, "--color-space", space,
              "--tiff16", "-o", space + "-reopened.tiff")
        assert delta(pixels, tiff16(q, space + "-reopened.tiff", profile)) == 0
        folder = "split-" + space
        q.run("extract-psd", "-i", psd, "-o", folder)
        path = folder + "/layers.lumaisle.json"
        extracted = q.read(path)
        assert extracted["export"]["psd_16_bit"]
        stored_space = "pro-photo-rgb" if space == "prophoto-rgb" else space
        assert extracted.get("raw", {}).get("working_space", "srgb") == stored_space
        assert extracted["export"].get("color_space", "srgb") == stored_space
        saved_layer = next((q.root / folder).glob("0002-*.png"))
        rgba = cv2.imdecode(np.frombuffer(saved_layer.read_bytes(), np.uint8), cv2.IMREAD_UNCHANGED)
        assert rgba.dtype == np.uint16
        assert delta(rgba[:, :, 3], paint[:, :, 3]) == 0
        visible = paint[:, :, 3] > 0
        assert delta(rgba[:, :, [2, 1, 0]][visible], paint[:, :, :3][visible]) <= 1
        with Image.open(saved_layer) as img:
            assert "icc_profile" in img.info
        second = space + "-second.psd"
        q.run("process", "-i", folder + "/base.png", "--project", path, "-o", second)
        pixels2, count2 = read_psd((q.root / second).read_bytes(), width, height, 16, profile)
        assert count == count2 and delta(pixels, pixels2) <= 1
        out8 = space + "-8.psd"
        q.run("process", "-i", src, "--working-space", space, "--color-space", space, "-o", out8)
        eight, n8 = read_psd((q.root / out8).read_bytes(), width, height, 8, profile)
        assert n8 == 2 and delta(eight, np.rint(source / 257.0)) == 0
        print(f"PASS {space} PSD 8/16 pixels, ICC, alpha, extraction and re-export")
    q.run("process", "-i", "a.png", "--psd16", "-o", "wrong.png", reject=True)
    q.run("process", "-i", "display-p3-src.png", "--project", "display-p3-layers.json", "--color-space", "srgb",
          "--tiff16", "-o", "cross.tiff")
    q.run("process", "-i", "display-p3-src.png", "--project", "display-p3-layers.json", "--color-space", "srgb",
          "--psd16", "-o", "cross.psd")
    crossed, count = read_psd((q.root / "cross.psd").read_bytes(), width, height, 16, None)
    assert count == 4 and delta(crossed, tiff16(q, "cross.tiff")) == 0
    print("PASS mixed-space composite matches 16-bit TIFF")

    # Opaque TIFF layer with high precision and an embedded display profile.
    # This also exercises codecs that report ICC in the IFD as UNDEFINED.
    q.write("tagged-layer.json", {
        "params": {"image_layers": [{"path": "display-p3-reopened.tiff", "scale": 100}]},
        "raw": {"working_space": "display-p3"},
    })
    q.run("process", "-i", "display-p3-src.png", "--project", "tagged-layer.json",
          "--color-space", "display-p3", "--tiff16", "-o", "tagged.tiff")
    assert delta(tiff16(q, "tagged.tiff"), tiff16(q, "display-p3-reopened.tiff")) == 0
    print("PASS tagged 16-bit TIFF image layer preserves all RGB codes")


def dual(q):
    template = json.loads((q.app.parent / "docs" / "calibration-example.json").read_text("utf8"))
    q.write("chart.json", template)
    q.run("calibrate", "--chart", "chart.json", "-o", "one.json")
    first = q.read("one.json")
    other = dict(first, name="冷光", matrix=[[1.02, 0, 0], [0, 1, 0], [0, 0, 0.93]])
    q.write("two.json", other)
    args = ["pair-calibration", "--warm", "one.json", "--cool", "two.json", "--warm-k", "3000",
            "--cool-k", "6000"]
    q.run(*args, "--light-k", "4000", "-o", "pair.json")
    q.run(*args, "--light-k", "7000", "-o", "invalid.json", reject=True)
    q.run(*args, "--light-k", "4000", "-o", "two.json", reject=True)
    assert q.read("two.json") == other
    base = ["process", "-i", "a.png", "--tiff16", "--color-space", first["space"]]
    for k, ref in [(3000, "one.json"), (6000, "two.json")]:
        q.run(*base, "--camera-profile", "pair.json", "--light-k", str(k), "-o", f"{k}.tiff")
        q.run(*base, "--camera-profile", ref, "-o", f"{k}-alone.tiff")
        assert delta(tiff16(q, f"{k}.tiff"), tiff16(q, f"{k}-alone.tiff")) == 0
    q.run(*base, "--camera-profile", "one.json", "--light-k", "4000", "-o", "no.tiff", reject=True)
    q.write("test-plan.json", [{"name": "adjust_photo", "arguments": {"params": {"exposure_c": 7}}}])
    q.run("ai", *base[1:], "--camera-profile", "pair.json", "--light-k", "4000", "--replay",
          "test-plan.json", "--out-project", "combined.json", "-o", "both.tiff")
    mid = (np.array(first["matrix"]) + np.array(other["matrix"])) / 2
    q.write("expected.json", dict(first, matrix=mid.tolist()))
    q.run(*base, "--camera-profile", "expected.json", "--set", "exposure_c=7", "-o", "expected.tiff")
    assert delta(tiff16(q, "expected.tiff"), tiff16(q, "both.tiff")) <= 1
    (q.root / "pair.json").unlink()
    q.run("process", "-i", "a.png", "--project", "combined.json", "-o", "restored.tiff")
    assert delta(tiff16(q, "restored.tiff"), tiff16(q, "both.tiff")) == 0
    print("PASS two calibration endpoints, reciprocal midpoint, invalid input, project restoration")


def displays(q, profiles):
    (q.root / "screen.icc").write_bytes(profiles["display-p3"])
    (q.root / "bad.icm").write_bytes(b"not a profile")
    results = []
    q.write("screen.json", {"source": "display-p3.png", "raw": {"working_space": "display-p3"},
                          "export": {"format": "tiff", "tiff_16_bit": True, "color_space": "display-p3"}})
    for key in ["srgb", "system", "screen.icc", "bad.icm"]:
        q.run("gui", "--params", "screen.json", "--monitor-profile", key, "--panel", "专业显影",
              "--screenshot", key + ".png", "--export", key + ".tiff", "--report", key + ".log", "--quit")
        report = (q.root / (key + ".log")).read_text("utf8")
        assert "显示预览" in report
        if key == "bad.icm":
            assert "回退 sRGB" in report
        if key == "screen.icc":
            assert "指定 ICC" in report and "回退" not in report
        results.append(tiff16(q, key + ".tiff", profiles["display-p3"]))
    assert all(delta(results[0], v) == 0 for v in results[1:])
    print("PASS GUI monitor choice, invalid profile fallback, invariant TIFF output")
    q.run("gui", "--params", "display-p3-layers.json", "--monitor-profile", "screen.icc",
          "--export", "gui-layers.psd", "--quit")
    for f in ("gui-layers.psd", "display-p3.psd"):
        merged, count = read_psd((q.root / f).read_bytes(), 192, 112, 16, profiles["display-p3"])
        assert count == 3
        assert delta(merged, tiff16(q, "display-p3-reopened.tiff")) == 0
    print("PASS GUI restores 16-bit PSD and matches CLI output")


if __name__ == "__main__":
    with Check(__doc__) as check:
        spaces = rgb_profiles(check)
        layers(check, spaces)
        dual(check)
        if check.gui:
            displays(check, spaces)
