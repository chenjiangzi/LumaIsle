"""Offline colour, calibration, native RAW and non-destructive workflow checks."""
from pathlib import Path
import struct
import sys

import cv2
import numpy as np
from PIL import Image

sys.path.insert(0, str(Path(__file__).resolve().parent))
from feature_qa import Check


def png(q, name, rgb, profile=None):
    Image.fromarray(np.asarray(rgb, dtype=np.uint8)).save(q.root / name, icc_profile=profile)
    q.signatures[name] = q.sha(name)


def tiff16(q, name, profile=None):
    with Image.open(q.root / name) as im:
        assert im.format == "TIFF" and im.tag_v2[258] == (16, 16, 16)
        if profile:
            # ICC header bytes 24–35 record creation time, independent of colour.
            embedded = im.tag_v2[34675]
            assert embedded[:24] + embedded[36:] == profile[:24] + profile[36:]
    data = np.frombuffer((q.root / name).read_bytes(), np.uint8)
    frame = cv2.imdecode(data, cv2.IMREAD_UNCHANGED)
    assert frame.dtype == np.uint16 and frame.shape[2] == 3
    return frame[:, :, ::-1]


def gutter_free_chart(values):
    return np.repeat(np.repeat(values.reshape(4, 6, 3), 32, 0), 32, 1)


def delta(a, b):
    return int(np.max(np.abs(np.asarray(a, dtype=np.int32) - np.asarray(b, dtype=np.int32))))


def linear(x):
    return np.where(x <= 0.04045, x / 12.92, ((x + 0.055) / 1.055) ** 2.4)


def encoded(x):
    return np.where(x <= 0.0031308, x * 12.92, 1.055 * x ** (1 / 2.4) - 0.055)


def rgb_profiles(q):
    profiles = {}
    x = np.arange(256, dtype=np.uint8)
    ramp = np.stack([x, x[::-1], np.roll(x, 80)], axis=-1)
    frame = np.broadcast_to(ramp, (160, 256, 3)).copy()
    for i, c in enumerate([[255, 0, 0], [0, 255, 0], [0, 0, 255], [250, 4, 180]]):
        frame[32*i:32*(i+1), :128] = c
    for space in ("display-p3", "adobe-rgb", "prophoto-rgb"):
        tag = space + "-tag.png"
        q.run("process", "-i", "a.png", "-o", tag, "--color-space", space)
        with Image.open(q.root / tag) as im:
            profile = im.info["icc_profile"]
        assert profile[16:20] == b"RGB " and profile[36:40] == b"acsp"
        # Files from old sessions must survive a distinct ICC creation date.
        profile = profile[:24] + struct.pack(">H", 2010) + profile[26:]
        profiles[space] = profile
        source = space + ".png"
        png(q, source, frame, profile)
        output = space + ".tiff"
        args = ("process", "-i", source, "--color-space", space)
        q.run(*args, "--working-space", space, "--tiff16", "-o", output)
        preserved = tiff16(q, output, profile)
        assert delta(preserved, frame.astype(np.uint16) * 257) == 0, space
        q.run(*args, "-o", "via-srgb-" + source)
        loss = delta(q.image("via-srgb-" + source), frame)
        assert loss > 10, (space, loss)
        q.run("process", "-i", output, "--working-space", space, "--color-space", space,
              "--tiff16", "-o", "again-" + output)
        assert delta(tiff16(q, "again-" + output, profile), preserved) == 0
        print(f"PASS {space} native TIFF16 max error 0, via sRGB peak change {loss}/255")
    assert len(set(profiles.values())) == 3
    mid = np.tile(np.array([[41, 104, 132], [90, 110, 138]], dtype=np.uint8), (96, 80, 1))
    png(q, "mid.png", mid, profiles["display-p3"])
    q.run("process", "-i", "mid.png", "--working-space", "p3", "--color-space", "p3",
          "--linear-ev", "-0.75", "--linear-chroma", "15", "--tiff16", "-o", "linear.tiff")
    values = linear(mid / 255.0)
    y = (values @ [0.228975, 0.691739, 0.079286])[:, :, None]
    expected = encoded((y + (values - y) * 1.15) * 2**-0.75)
    degree = delta(tiff16(q, "linear.tiff", profiles["display-p3"]), np.rint(expected * 65535))
    assert degree <= 2, degree
    print(f"PASS linear exposure and chroma max error {degree}/65535")
    return profiles


def calibration(q, profile):
    rng = np.random.default_rng(73571)
    rgb = rng.integers(50, 221, (24, 3))
    correction = np.array([[0.85, 0.055, 0.01], [0.05, 0.98, 0.01], [0.035, 0.04, 1.13]])
    target = encoded(linear(rgb / 255.0) @ correction.T)
    chart = dict(name="室内闪光", space="display-p3", patches=[
        dict(measured=a.tolist(), target=b.tolist()) for a, b in zip(rgb / 255.0, target)])
    q.write("samples.json", chart)
    q.signatures["samples.json"] = q.sha("samples.json")
    q.run("calibrate", "--chart", "samples.json", "-o", "camera.json")
    fitted = q.read("camera.json")
    assert fitted["samples"] == 24 and fitted["rms_after"] < fitted["rms_before"] / 100
    assert np.allclose(fitted["matrix"], correction, atol=0.0001)
    png(q, "实拍.png", gutter_free_chart(rgb), profile)
    png(q, "标准.png", gutter_free_chart(np.rint(target * 255)), profile)
    q.run("calibrate", "-i", "实拍.png", "--reference", "标准.png", "--working-space", "p3",
          "--name", "实拍校色", "-o", "fit.json")
    grid = q.read("fit.json")
    assert np.allclose(grid["matrix"], correction, atol=0.009)
    assert grid["rms_after"] < grid["rms_before"] * 0.12
    q.signatures["fit.json"] = q.sha("fit.json")
    q.run("calibrate", "--chart", "samples.json", "-o", "fit.json")
    assert q.read("fit.json") == grid
    assert any(q.read(p.name) == fitted for p in q.root.glob("fit*.json") if p.name != "fit.json")
    q.write("flat.json", dict(chart, patches=[chart["patches"][0]] * 12))
    q.run("calibrate", "--chart", "flat.json", "-o", "bad.json", reject=True)
    q.run("calibrate", "--chart", "samples.json", "-o", "samples.json", reject=True)
    assert not q.exists("bad.json")
    q.write("bad-matrix.json", dict(fitted, matrix=[[0]*3]*3))
    q.write("other-camera.json", dict(fitted, camera="Other camera"))
    for flags in (["--working-space", "srgb", "--camera-profile", "camera.json"],
                  ["--camera-profile", "bad-matrix.json"], ["--camera-profile", "other-camera.json"],
                  ["--linear-ev", "6"], ["--linear-chroma", "101"], ["--calibration-strength", "50"]):
        q.run("process", "-i", "mid.png", *flags, "-o", "bad.png", reject=True)
        assert not q.exists("bad.png")
    rgb = rng.integers(35, 206, (73, 81, 3))
    png(q, "留出样本.png", rgb, profile)
    for strength in (0, 40, 100):
        name = f"calibrated-{strength}.tiff"
        q.run("process", "-i", "留出样本.png", "--camera-profile", "camera.json",
              "--calibration-strength", str(strength), "--color-space", "p3", "--tiff16", "-o", name)
        expected = encoded(linear(rgb / 255.0) @ (np.eye(3) + (correction - np.eye(3)) * strength/100).T)
        diff = delta(tiff16(q, name, profile), np.rint(expected * 65535))
        assert diff <= 2, (strength, diff)
    print("PASS JSON and 6x4 image chart, 3 strengths, 5913 unseen colours, rejection and overwrite guards")
    print(f"Grid linear RGB RMSE {grid['rms_before']:.6f} -> {grid['rms_after']:.6f}")
    return fitted


def synthetic_raw(q, profiles, fitted):
    """One strip, uncompressed RGGB, synthetic Adobe-like sensor, D65."""
    w, h = 192, 128
    sample = np.random.default_rng(373).integers(900, 50000, (24, 3), dtype=np.uint16)
    sample[:4] = [[50000, 700, 900], [0, 50800, 800], [1000, 600, 54600], [17412]*3]
    planes = gutter_free_chart(sample)
    yy, xx = np.indices((h, w))
    mosaic = planes[yy, xx, (yy % 2) + (xx % 2)].astype("<u2").tobytes()
    tags = {}

    def field(tag, kind, *values):
        if kind in (1, 2):
            payload = values[0]
            n = len(payload)
        else:
            code = {3: "H", 4: "I", 5: "I", 10: "i"}[kind]
            payload = struct.pack("<" + code*len(values), *values)
            n = len(values) // (2 if kind in (5, 10) else 1)
        tags[tag] = (kind, n, payload)

    for tag, val in [(254, 0), (256, w), (257, h), (273, 4096), (278, h), (279, len(mosaic)),
                     (50717, 65535)]:
        field(tag, 4, val)
    for tag, val in [(258, 16), (259, 1), (262, 32803), (274, 1), (277, 1), (284, 1),
                     (50711, 1), (50714, 0), (50778, 21)]:
        field(tag, 3, val)
    field(271, 2, b"LumaIsle\0")
    field(272, 2, b"RGB test sensor\0")
    field(33421, 3, 2, 2)
    field(33422, 1, bytes([0, 1, 1, 2]))
    field(50706, 1, bytes([1, 4, 0, 0]))
    field(50707, 1, bytes([1, 1, 0, 0]))
    field(50708, 2, b"LumaIsle RGB test sensor\0")
    field(50710, 1, bytes([0, 1, 2]))
    field(50713, 3, 1, 1)
    field(50728, 5, 1, 1, 1, 1, 1, 1)
    matrix = [20414, -5650, -3447, -9693, 18760, 416, 134, -1184, 10154]
    field(50721, 10, *(a for v in matrix for a in (v, 10000)))
    field(50829, 4, 0, 0, h, w)
    directory = bytearray(struct.pack("<2sHIH", b"II", 42, 8, len(tags)))
    records = bytearray()
    offset = len(directory) + 12 * len(tags) + 4
    for tag, (kind, n, data) in sorted(tags.items()):
        if len(data) > 4:
            loc = offset + len(records)
            records += data
            records += bytes(len(records) % 2)
            data = struct.pack("<I", loc)
        directory += struct.pack("<HHI4s", tag, kind, n, data)
    header = directory + bytes(4) + records
    assert len(header) <= 4096
    (q.root / "sensor.dng").write_bytes(header.ljust(4096, b"\0") + mosaic)
    q.signatures["sensor.dng"] = q.sha("sensor.dng")
    q.run("raw-master", "-i", "sensor.dng", "-o", "sensor-master.tiff")
    args = ["process", "-i", "sensor.dng", "--color-space", "prophoto-rgb", "--tiff16"]
    q.run(*args, "--working-space", "prophoto-rgb", "-o", "wide.tiff")
    master = tiff16(q, "sensor-master.tiff", profiles["prophoto-rgb"])
    assert master.shape == (h, w, 3) and np.ptp(master) > 20000
    assert delta(master, tiff16(q, "wide.tiff", profiles["prophoto-rgb"])) == 0
    q.run(*args, "-o", "srgb.tiff")
    assert delta(master, tiff16(q, "srgb.tiff")) > 1024
    q.write("sensor.json", dict(fitted, camera="RGB test sensor"))
    q.run(*args, "--camera-profile", "sensor.json", "--linear-ev", "-0.75", "-o", "retouched.tiff")
    assert delta(master, tiff16(q, "retouched.tiff", profiles["prophoto-rgb"])) > 1024
    q.run(*args, "--camera-profile", "other-camera.json", "-o", "wrong.tiff", reject=True)
    assert not q.exists("wrong.tiff")
    print("PASS native Bayer DNG matches 16-bit ProPhoto master, edits and camera binding verified")


def portable_history(q, fitted, profile):
    q.write("plan.json", [{"name": "adjust_photo", "arguments": {"params": {"exposure_c": 7}}}])
    q.run("ai", "-i", "实拍.png", "--replay", "plan.json", "--out-project", "工程.json",
          "--camera-profile", "camera.json", "--color-space", "p3", "--linear-ev", "-0.25",
          "--linear-chroma", "12", "--tiff16", "-o", "first.tiff")
    doc = q.read("工程.json")
    recipe = doc["raw"]
    assert recipe["working_space"] == "display-p3" and recipe["camera_profile"] == fitted
    assert recipe["linear_ev"] == -0.25 and recipe["linear_chroma"] == 12
    (q.root / "camera.json").rename(q.root / "moved.json")
    first = tiff16(q, "first.tiff", profile)
    q.run("process", "-i", "实拍.png", "--project", "工程.json", "-o", "reopened.tiff")
    assert delta(first, tiff16(q, "reopened.tiff", profile)) == 0
    edit = {k: doc.get(k) for k in ("params", "raw", "crop", "liquify", "anchors", "cube")}
    q.write("history.json", dict(doc, raw={}, edit_versions=[dict(edit, name="标定版本")]))
    q.run("process", "-i", "实拍.png", "--project", "history.json", "--edit-version", "标定版本",
          "-o", "restored.tiff")
    assert delta(first, tiff16(q, "restored.tiff", profile)) == 0
    q.run("process", "-i", "实拍.png", "--project", "工程.json",
          "--clear-camera-profile", "-o", "cleared.tiff")
    assert delta(first, tiff16(q, "cleared.tiff", profile)) > 150
    if q.gui:
        q.run("gui", "--params", "工程.json", "--panel", "专业显影", "--report", "capture.log",
              "--screenshot", "panel.png", "--export", "gui.tiff", "--quit")
        assert (q.root / "panel.png").stat().st_size > 1000
        assert delta(first, tiff16(q, "gui.tiff", profile)) == 0
        print("PASS desktop and CLI render identical 16-bit samples")
    print("PASS saved project, moved calibration, named history, clear calibration")


if __name__ == "__main__":
    with Check(__doc__) as q:
        profiles = rgb_profiles(q)
        fitted = calibration(q, profiles["display-p3"])
        synthetic_raw(q, profiles, fitted)
        portable_history(q, fitted, profiles["display-p3"])
    print("PASS professional engine and source signatures")
