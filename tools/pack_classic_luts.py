"""Reproduce and verify the embedded LUTs using checked-out upstream files.

Run from the source root with Python 3.11+, NumPy and Pillow. Place t3mujinpack,
glassmeter-film-looks, openluts and gtg-color-grading below the upstream directory.
For the seven negative/print simulations, put the pinned spectral_film_lut package
on PYTHONPATH with its numerical dependencies (see docs/film-117.md).
No network or writes to the source tables are required. Optionally save copies
to a new directory.
"""
import argparse
import hashlib
import io
import json
from pathlib import Path
from urllib.parse import unquote, urlparse

import numpy as np
import film_looks
from PIL import Image, ImageCms


def resample(table, size):
    """Trilinear BGR-axis grid with the red coordinate varying fastest."""
    n = len(table)
    positions = np.linspace(0, n - 1, size)
    index = np.minimum(np.floor(positions).astype(int), n - 2)
    weight = (positions - index).astype("float32")
    for axis in range(3):
        lo = table.take(index, axis)
        hi = table.take(index + 1, axis)
        dims = [1] * 4
        dims[axis] = size
        table = lo + (hi - lo) * weight.reshape(dims)
    return np.rint(np.clip(table, 0, 1) * 65535).astype("<u2").tobytes()


def convert(row, upstream):
    if row["id"] in film_looks.CAMERA or row["id"] in film_looks.CINEMA:
        recipe = Path(film_looks.__file__).read_text("utf8").encode()
        if hashlib.sha256(recipe).hexdigest() != row["source_sha256"]:
            raise ValueError("Film recipe was modified")
        raw = film_looks.make(row["id"], row["size"])
        packed = resample(raw, row["size"])
        if hashlib.sha256(packed).hexdigest() != row["sha256"]:
            raise ValueError(f"Recalculated table differs for {row['id']}")
        return packed
    url = urlparse(row["source"])
    _, _, repository, kind, _, name = unquote(url.path).split("/", 5)
    source = (upstream / repository / name).resolve(strict=True)
    if url.hostname != "github.com" or kind != "blob" or not source.is_relative_to(upstream):
        raise ValueError("Unexpected source URL")
    data = source.read_bytes()
    if hashlib.sha256(data).hexdigest() != row["source_sha256"]:
        raise ValueError(f"Wrong upstream file for {row['id']}")
    if source.suffix == ".cube":
        # Pinned .cube inputs are sRGB tables with unit domains.
        size = row["size"]
        header = 8 if repository == "glassmeter-film-looks" else 3
        if f"LUT_3D_SIZE {size}".encode() not in data[:640]:
            raise ValueError(f"Wrong cube size for {row['id']}")
        raw = np.loadtxt(io.BytesIO(data), skiprows=header, dtype="float32").reshape(size, size, size, 3)
    else:
        with Image.open(io.BytesIO(data)) as img:
            profile = ImageCms.ImageCmsProfile(io.BytesIO(img.info["icc_profile"]))
            if img.size != (1728, 1728) or img.mode != "RGB" or "srgb" not in ImageCms.getProfileName(profile).lower():
                raise ValueError(f"Unexpected Hald CLUT for {row['id']}")
            raw = np.asarray(img).reshape(144, 144, 144, 3).astype("float32") / 255
    if not np.isfinite(raw).all() or raw.min() < 0 or raw.max() > 1:
        raise ValueError("Unexpected values outside the unit range")
    packed = resample(raw, row["size"])
    if hashlib.sha256(packed).hexdigest() != row["sha256"]:
        raise ValueError(f"Checksum mismatch for {row['id']}")
    return packed


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("upstream", type=Path)
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    home = Path("crates/lumacore/assets/luts")
    rows = json.loads((home / "catalog.json").read_text(encoding="utf8"))
    if args.out:
        args.out.mkdir(exist_ok=False, parents=True)
    for row in rows:
        table = convert(row, args.upstream.resolve(strict=True))
        name = row["id"] + ".lut16"
        if not name.isascii() or not row["id"].replace("-", "").isalnum():
            raise ValueError("Invalid ID")
        if args.out:
            (args.out / name).write_bytes(table)
        elif (home / name).read_bytes() != table:
            raise ValueError(f"Local file differs for {name}")
    print(f"Verified {len(rows)} film sources, recipes and packed tables")


if __name__ == "__main__":
    main()
