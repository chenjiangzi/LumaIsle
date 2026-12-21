"""Offline v1 handoff smoke test. The optional sender is the user's own Framepick build."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


def fingerprint(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest(), path.stat().st_mtime_ns


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("lumaisle", type=Path)
    parser.add_argument("--sender", type=Path)
    parser.add_argument("--raw", type=Path, help="Optional read-only original. A temporary copy will be used.")
    args = parser.parse_args()
    app = args.lumaisle.resolve(strict=True)
    photo = Path(__file__).resolve().parents[1] / "test-photos" / "chart.png"
    with tempfile.TemporaryDirectory(prefix="LumaIsle handoff ") as folder:
        home = Path(folder)
        env = {k:v for k,v in os.environ.items() if not k.startswith(("LUMAISLE_", "YIXUANTU_"))}
        env.update(APPDATA=folder, LOCALAPPDATA=folder, LUMAISLE_AI_LOG="0",
                   LUMAISLE_AI_URL="http://127.0.0.1:1/v1", LUMAISLE_PACKS=str(home/"empty"))
        album = home / "旅行 01"
        album.mkdir()
        primary = album / "一.png"
        second = album / "二.png"
        shutil.copyfile(photo, primary)
        shutil.copyfile(photo, second)
        master = primary
        if args.raw:
            if args.raw.suffix.lower() not in (".rw2", ".nef", ".arw", ".cr2", ".cr3", ".dng"):
                parser.error("Please provide a supported RAW file.")
            master = primary.with_suffix(args.raw.suffix)
            shutil.copyfile(args.raw,master)
        manifest = home / "精选.framepick.json"
        if args.sender:
            subprocess.run([args.sender.resolve(strict=True), "export", album, "--manifest", manifest],
                           env=env, cwd=home, capture_output=True, timeout=120, check=True)
            source = json.loads(manifest.read_text("utf8"))
            assert source["schema_version"] == 1 and source["count"] == 2
            assert {Path(p["edit_path"]).name for p in source["items"]} == {master.name,second.name}
        else:
            source = {"source_app":"framepick","schema_version":1,"count":2,"items":[
                {"edit_path":str(master),"preview_path":str(primary),"best":True,"group":1,
                 "pick_reason":"表情自然","ai":{"category":"portrait","exposure":"under","quality":87}},
                {"edit_path":str(second),"group":1}]}
            manifest.write_text(json.dumps(source,ensure_ascii=False),encoding="utf8")
        fallback = home / "移动.FRAMEPICK.JSON"
        source["items"].extend([{"edit_path":"gone.RW2","preview_path":str(second)},{"edit_path":"gone.png"}])
        source["count"] = len(source["items"])
        fallback.write_text(json.dumps(source),encoding="utf8")
        unchanged = {p:fingerprint(p) for p in [*album.glob("*"),manifest,fallback]}
        for n, path in enumerate((manifest, fallback),2):
            report, screen = home / f"{n}.txt", home / f"{n}.png"
            subprocess.run([app,"gui","--cpu","--import-manifest",path,"--report",report,
                            "--screenshot",screen,"--quit"], cwd=home, env=env, capture_output=True, check=True, timeout=240)
            body = report.read_text("utf8")
            assert screen.stat().st_size>100 and f"已导入 {n} 张" in body and master.name in body, body
            if n==3:
                assert "跳过 1 张" in body and "预览图 1 张" in body,body
        assert all(fingerprint(p)==sig for p,sig in unchanged.items())
    print("Framepick handoff, read-only sources and missing-file fallback passed")


if __name__ == "__main__":
    main()
