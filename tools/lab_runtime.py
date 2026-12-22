"""Assemble a private, isolated Windows photo-processing runtime from locked upstream archives."""
import argparse
import hashlib
import json
from pathlib import Path, PurePosixPath
import shutil
import subprocess
import tempfile
import urllib.request
import zipfile

LOCK = Path(__file__).with_name("lab-runtime.json")
APP = Path(__file__).resolve().parents[1] / "crates" / "lumaisle" / "lab"


def digest(file):
    with file.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def fetch(cache, item):
    cache.mkdir(parents=True, exist_ok=True)
    dest = cache / item["file"]
    if not dest.exists():
        with tempfile.NamedTemporaryFile(dir=cache, delete=False) as tmp:
            tmp_path = Path(tmp.name)
            try:
                with urllib.request.urlopen(item["url"], timeout=120) as src:
                    shutil.copyfileobj(src, tmp)
                tmp.close()
                if digest(tmp_path) != item["sha256"]:
                    raise ValueError("Download checksum mismatch")
                tmp_path.rename(dest)
            finally:
                tmp.close()
                tmp_path.unlink(missing_ok=True)
    if digest(dest) != item["sha256"] or dest.stat().st_size != item["bytes"]:
        raise ValueError(f"Invalid cached archive {dest.name}")
    return dest


def build(cache, output):
    output.mkdir(exist_ok=False, parents=True)
    for group, entry in json.loads(LOCK.read_text("utf8")).items():
        path = fetch(cache, entry)
        with zipfile.ZipFile(path) as archive:
            for info in archive.infolist():
                name = PurePosixPath(info.filename)
                if name.is_absolute() or ".." in name.parts or "\\" in info.filename or ":" in info.filename:
                    raise ValueError("Invalid archive path")
                if info.is_dir():
                    continue
                if group == "python":
                    if name.name in {"pythonw.exe","python.cat","python313._pth"}:
                        continue
                elif (name.parts[0] in ("numpy", "PIL", "cv2") and
                      ("tests" in name.parts or name.parts[:2] == ("numpy","testing") or name.suffix in (".pyi",".h",".hpp",".a",".lib") or
                       name.name.startswith("opencv_videoio_ffmpeg") or name.parts[:2]==("cv2","data") and name.suffix==".xml")):
                    continue
                target = output / name
                target.parent.mkdir(parents=True,exist_ok=True)
                target.write_bytes(archive.read(info))
    (output/"python313._pth").write_text("python313.zip\n.\n",encoding="ascii")
    for script in sorted(APP.glob("*.py")):
        shutil.copyfile(script, output/script.name)
    subprocess.run([str((output/"python.exe").resolve()),"-I","-B","-c",
                    "import cv2,numpy,sqlite3;from PIL import ImageCms;print(cv2.__version__,numpy.__version__,sqlite3.sqlite_version,ImageCms.core.littlecms_version)"],
                   cwd=output,check=True)
    sums={p.relative_to(output).as_posix():digest(p) for p in sorted(output.rglob("*")) if p.is_file()}
    (output/"manifest.json").write_text(json.dumps(sums,sort_keys=True,indent=1)+"\n",encoding="ascii")
    print("Runtime files",len(sums))


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cache",type=Path,default=Path("target/lab-cache"))
    parser.add_argument("--out",type=Path,required=True)
    args=parser.parse_args()
    build(args.cache,args.out)
