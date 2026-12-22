"""Install optional local photo models. Only the explicitly named files are extracted."""
from pathlib import Path
import argparse
import hashlib
import io
import urllib.request
import zipfile

# Upstream archives are data, not plugins. No scripts from the archives are run.
MODELS = {
    "raw": ("rawdenoise-nind","model_bayer.onnx","rawnind-bayer.onnx",
        "d71b5f1e727c85a359e6f74dca9e2016c9d8fc3e2f7ac3e9b347d80ceca969af",
        "da27509dab6a2915da67e988acd86cf71f9d5bbc8d1aa0ed32933578a887b901"),
    "sr": ("upscale-realplksr","model_x2.onnx","realplksr_x2.onnx",
        "7f7b4942b2363691628f10c52bce66ff3ac67d07d4d55c3804d3f89fc9cd6ba7",
        "d7abb65092f3808d3aa255ffdab42b1d672883915d90adbdd321204168b9f293"),
}


def install(key,root,cache):
    asset,entry,name,archive_hash,model_hash=MODELS[key]
    if root.is_symlink() or (hasattr(root,"is_junction") and root.is_junction()):
        raise RuntimeError("Please select a normal model directory")
    root.mkdir(exist_ok=True,parents=True)
    path=root/name
    if path.exists():
        if path.is_symlink() or hashlib.sha256(path.read_bytes()).hexdigest()!=model_hash:
            raise ValueError(f"Existing file differs, kept untouched: {path.name}")
        print("OK",path.name)
        return
    if cache:
        archive=(cache/(asset+".dtmodel")).read_bytes()
    else:
        url=f"https://github.com/darktable-org/darktable-ai/releases/download/release-5.6.0/{asset}.dtmodel"
        print("Fetching",url,flush=True)
        with urllib.request.urlopen(url,timeout=180) as remote:
            archive=remote.read(96*1024*1024)
    if hashlib.sha256(archive).hexdigest()!=archive_hash:
        raise ValueError("Unexpected upstream archive. Check the release before proceeding.")
    with zipfile.ZipFile(io.BytesIO(archive))as zf:
        blob=zf.read(f"{asset}/{entry}")
    if hashlib.sha256(blob).hexdigest()!=model_hash:
        raise ValueError("Unexpected model hash")
    with path.open("xb")as stream:
        try:
            stream.write(blob)
            stream.flush()
        except BaseException:
            stream.close()
            path.unlink(missing_ok=True)
            raise
    print("Installed",name,model_hash)


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("model",choices=["raw","sr","all"])
    parser.add_argument("--root",type=Path,default=Path(__file__).resolve().parents[1]/"models")
    parser.add_argument("--cache",type=Path)
    args=parser.parse_args()
    for model in (MODELS if args.model=="all" else [args.model]):
        install(model,args.root,args.cache)
