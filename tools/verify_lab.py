"""Self-contained portable photo lab smoke tests. Run with Python 3.11+, no pip packages."""
import argparse
import binascii
import hashlib
import json
import os
from pathlib import Path
import random
import sqlite3
import struct
import subprocess
import tempfile
import xml.etree.ElementTree as ET
import zlib


def png(path, lines):
    def piece(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", binascii.crc32(kind + data))
    header = struct.pack(">2I5B", len(lines[0]) // 3, len(lines), 8, 2, 0, 0, 0)
    stream = zlib.compress(b"".join(b"\0" + line for line in lines))
    path.write_bytes(b"\x89PNG\r\n\x1a\n" + piece(b"IHDR", header) +
                     piece(b"IDAT", stream) + piece(b"IEND", b""))


def signature(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest(), path.stat().st_mtime_ns


def fixtures(root):
    rng = random.Random(1515)
    rows = []
    for y in range(384):
        line = bytearray()
        for x in range(840):
            level = rng.randrange(34, 152) + ((x // 28 + y // 40) % 2) * 33
            line.extend((level, level // 2 + 25, 195 - level // 2))
        rows.append(bytes(line))
    for i, offset in enumerate((0, 280)):
        png(root / f"tile{i}.png", [a[3 * offset:3 * (offset + 560)] for a in rows])
    for i, factor in enumerate((0.63, 1., 1.44)):
        lut = bytes(min(255, round(v * factor)) for v in range(256))
        png(root / f"ev{i}.png", [a[:1680].translate(lut) for a in rows])
    db = root / "示例 1.lrcat"
    with sqlite3.connect(db) as c:
        c.executescript("""
          CREATE TABLE AgLibraryRootFolder (id_local INTEGER,absolutePath TEXT);
          INSERT INTO AgLibraryRootFolder VALUES(1,'Z:/lost/');
          CREATE TABLE AgLibraryFolder (id_local INTEGER,rootFolder INTEGER,pathFromRoot TEXT);
          INSERT INTO AgLibraryFolder VALUES(1,1,'');
          CREATE TABLE AgLibraryFile (id_local INTEGER,folder INTEGER,idx_filename TEXT);
          INSERT INTO AgLibraryFile VALUES (1,1,'tile0.png'),(2,1,'gone.jpg');
          CREATE TABLE Adobe_images (id_local INTEGER,rootFile INTEGER,rating INTEGER);
          INSERT INTO Adobe_images VALUES (10,1,4),(20,2,1);
          CREATE TABLE AgLibraryKeyword (id_local INTEGER,name TEXT,parent INTEGER);
          INSERT INTO AgLibraryKeyword VALUES (1,'旅拍',NULL),(2,'夏天',1);
          CREATE TABLE AgLibraryKeywordImage (image INTEGER,tag INTEGER);
          INSERT INTO AgLibraryKeywordImage VALUES (10,2);
          CREATE TABLE Adobe_imageDevelopSettings (image INTEGER,text TEXT);
          INSERT INTO Adobe_imageDevelopSettings VALUES (10,'s = { Exposure2012 = 0.5, Masks={ Exposure2012 = 3 }, Highlights2012 = -15, }');
        """)
    c.close()
    (root / "edit.json").write_text(json.dumps({
        "metadata": {"title": "A & B", "client": "do not publish", "customer_note": "internal",
                     "captured": "2026-03-04T10:10:10+08:00", "coordinates": [25.5, -111.25]},
        "params": {"contrast_c": 30, "local_layers": [{"shape": "full", "exposure": 10}]},
        "rating": 3,
    }), encoding="utf8")
    return db


def check(exe, root):
    env = {k: v for k, v in os.environ.items() if not k.startswith("LUMA")}
    env.update(APPDATA=str(root), LOCALAPPDATA=str(root), RAYON_NUM_THREADS="2",
               LUMAISLE_AI_LOG="0", LUMAISLE_AI_URL="http://127.0.0.1:1/v1")

    def run(*args, fail=False):
        p = subprocess.run([exe, *args], cwd=root, env=env, capture_output=True, timeout=240)
        if (p.returncode == 0) == fail:
            raise RuntimeError(f"{args[0]} returned {p.returncode}: " + p.stderr.decode("utf8", "replace")[:400])
        return p.stdout.decode("utf8")

    catalog = fixtures(root)
    before = {p: signature(p) for p in root.iterdir() if p.is_file()}
    run("xmp-export", "-i", "tile0.png", "--project", "edit.json", "-o", "look.xmp")
    xmp = root / "look.xmp"
    ET.parse(xmp)
    assert "do not publish" not in xmp.read_text("utf8")
    assert "internal" not in xmp.read_text("utf8")
    old = signature(xmp)
    run("xmp-export", "-i", "tile0.png", "--project", "edit.json", "-o", "look.xmp")
    assert signature(xmp) == old
    run("xmp-import", "-i", "tile0.png", "--xmp", xmp, "--project", "edit.json", "-o", "read.json")
    edit = json.loads((root / "read.json").read_text("utf8"))
    assert edit["rating"] == 3 and edit["metadata"]["title"] == "A & B"
    assert edit["metadata"]["coordinates"] == [25.5, -111.25]
    assert len(edit["params"]["local_layers"]) == 1
    run("xmp-export", "-i", "tile0.png", "--project", "edit.json", "--preset-name", "旅行", "-o", "preset.xmp")
    assert "GPSLatitude" not in (root / "preset.xmp").read_text("utf8")
    assert "DateTimeOriginal" not in (root / "preset.xmp").read_text("utf8")
    run("xmp-import", "-i", "tile0.png", "--xmp", xmp, "-o", "保留.framepick.json", fail=True)
    assert not (root / "保留.framepick.json").exists()
    print("XMP, metadata and privacy OK", flush=True)
    doc = json.loads(run("catalog-import", "-i", catalog, "--root", root))
    item = doc["projects"][0]
    assert doc["total"] == 2 and doc["missing"] == 1
    assert item["rating"] == 4 and item["metadata"]["hierarchical"] == ["旅拍|夏天"]
    assert item["params"]["exposure_c"] == 25
    assert not list(root.glob("*.lrcat-*"))
    print("Read-only catalog and keyword hierarchy OK", flush=True)
    store = root / "旅拍.lumalib"
    collection = json.loads(run("catalog-save", "-o", store, "read.json", "read.json"))
    assert collection["photos"] == 2
    before[store] = signature(store)
    moved = root / "新相册"
    moved.mkdir()
    (moved / "tile0.png").write_bytes((root / "tile0.png").read_bytes())
    doc = json.loads(run("catalog-import", "-i", store, "--limit", "1", "--offset", "1", "--root", moved))
    assert doc["total"] == 2 and len(doc["projects"]) == 1
    recovered = doc["projects"][0]
    assert Path(recovered["source"]) == moved / "tile0.png"
    assert recovered["params"] == edit["params"] and recovered["metadata"] == edit["metadata"]
    assert recovered["rating"] == edit["rating"]
    assert signature(store) == before[store]
    print("LumaIsle collection, duplicate source, paging and relocation OK", flush=True)
    result = json.loads(run("hdr-merge", "-o", "合成.hdr", "--ev=-1,0,1", "--deghost",
                            "ev0.png", "ev1.png", "ev2.png"))["result"]
    assert result["radiance"] and (root / "合成.hdr").read_bytes().startswith(b"#?")
    run("hdr-merge", "-o", "single.png", "ev0.png", fail=True)
    assert not (root / "single.png").exists()
    pano = json.loads(run("panorama", "-o", "panorama.tif", "tile0.png", "tile1.png"))["result"]
    assert pano["size"][0] > 800
    sheet = json.loads(run("print-sheet", "--dpi", "150", "--columns", "1", "--rows", "1",
                           "-o", "proof.pdf", "tile0.png", "tile1.png"))["result"]
    assert sheet["pages"] == 2 and (root / "proof.pdf").read_bytes().startswith(b"%PDF")
    print("HDR, panorama and two PDF pages OK", flush=True)
    outputs = set()
    for name in ["off", "screen", "matte", "glossy"]:
        path = root / (name + ".png")
        run("process", "--cpu", "-i", "tile0.png", "--output-sharpen", name, "-o", path)
        outputs.add(signature(path)[0])
    assert len(outputs) == 4
    assert all(signature(p) == state for p, state in before.items())
    print("Output sharpening and unchanged source data OK", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="LumaIsle-") as tmp:
        check(args.exe.resolve(strict=True), Path(tmp))
