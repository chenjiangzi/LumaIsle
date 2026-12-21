"""Build a fresh Windows portable release from a binary and a verified asset directory."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import tomllib
import zipfile


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def main():
    args = argparse.ArgumentParser(description=__doc__)
    args.add_argument("assets", type=Path, help="folder containing runtime, models and licenses")
    args.add_argument("--binary", type=Path, default=Path("target/release/LumaIsle.exe"))
    args.add_argument("--out", type=Path, required=True, help="new release folder")
    opts = args.parse_args()
    version = tomllib.loads(Path("Cargo.toml").read_text("utf8"))["workspace"]["package"]["version"]
    manifest = json.loads(Path("tools/models.json").read_text("utf8"))
    sources = {}
    for entry in manifest["core"]:
        name = entry["file"]
        path = opts.assets / name
        if not path.is_file() or path.stat().st_size != entry["bytes"] or digest(path) != entry["sha256"].lower():
            raise SystemExit("Missing or incorrect model or runtime: " + name)
        sources[name] = path
    for path in (opts.assets / "licenses").iterdir():
        if path.is_file() and (path.suffix.lower() in (".txt", ".xml") or path.name == "Library-sources.zip"):
            sources["licenses/" + path.name] = path
    for name in ["licenses/Intel-OIDN-LICENSE.txt", "licenses/Library-sources.zip", "licenses/Rust-components.txt"]:
        if name not in sources:
            raise SystemExit("Missing notice: " + name)
    for name in ["runtime/ThirdPartyNotices.txt", "runtime/LICENSE"]:
        sources[name] = opts.assets / name
    files = subprocess.check_output(["git", "ls-files", "-z"]).decode().split("\0")
    for file in filter(None, files):
        if file == "tools/package.py":
            continue
        if file.startswith(("docs/", "tools/", "test-photos/", "crates/lumacore/licenses/")) or file in {
            "LICENSE", "README.md", "THIRD_PARTY.md", f"release-{version}.md",
            "crates/lumaisle/assets/lumaisle.png", "crates/lumaisle/gemini-app/README.md",
        }:
            sources[file] = Path(file)
        if file.startswith("crates/lumaisle/gemini-app/"):
            sources["LumaIsleChrome/" + Path(file).name] = Path(file)
    sources["LumaIsle.exe"] = opts.binary
    if f"release-{version}.md" not in sources or "LumaIsleChrome/launch.html" not in sources:
        raise SystemExit("Missing release notes or extension launch page")
    expected = subprocess.check_output([opts.binary.resolve(), "--version"]).decode().strip()
    if expected.split()[-1] != version:
        raise SystemExit("Binary version mismatch: " + expected)
    root = opts.out / "LumaIsle"
    root.mkdir(exist_ok=False, parents=True)
    rows = {}
    for name, src in sorted(sources.items()):
        if Path(name).name in ("pair.js", "ai.json", "user-presets.json", "session.json") or name.endswith((".pyc", ".framepick.json")):
            raise SystemExit("Unexpected private file: " + name)
        data = src.read_bytes()
        if src.suffix not in (".onnx", ".dll", ".zip"):
            for needle in [str(Path.home()).lower(), Path.home().as_posix().lower(), "wx" + "id_"]:
                if any(needle.encode(enc) in data.lower() for enc in ("utf-8", "utf-16le")):
                    raise SystemExit("Local data in " + name)
        path = root / name
        path.parent.mkdir(exist_ok=True, parents=True)
        path.write_bytes(data)
        rows[name] = hashlib.sha256(data).hexdigest()
    (root / "SHA256SUMS.txt").write_text("".join(f"{h}  {p}\n" for p, h in rows.items()), encoding="utf8", newline="\n")
    archive = opts.out / f"LumaIsle-{version}-Windows-x64.zip"
    with zipfile.ZipFile(archive, "x", zipfile.ZIP_DEFLATED, compresslevel=6) as out:
        for name in [*rows, "SHA256SUMS.txt"]:
            out.write(root / name, "LumaIsle/" + name)
    with zipfile.ZipFile(archive) as z:
        if z.testzip() is not None or any(hashlib.sha256(z.read("LumaIsle/" + k)).hexdigest() != v for k,v in rows.items()):
            raise SystemExit("Archive verification failed")
    sha = digest(archive)
    archive.with_suffix(".zip.sha256").write_text(f"{sha}  {archive.name}\n", encoding="ascii")
    print(json.dumps(dict(version=version, files=len(rows)+1, assets=len(manifest["core"]),
                          size=archive.stat().st_size, exe=rows["LumaIsle.exe"], sha256=sha)))


if __name__ == "__main__":
    main()
