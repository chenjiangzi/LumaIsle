r"""LumaIsle 单图交付回归。仅使用本地色卡与临时副本，不读取用户相册。

在解压后的 Windows 便携包根目录运行（把脚本放到该目录或给出完整路径）。
    .\lab\python.exe verify_delivery.py .\LumaIsle.exe
    .\lab\python.exe verify_delivery.py .\LumaIsle.exe --gui --strict

--gui 额外使用程序自带的 GUI 自动导出和截图功能，需要可用的 Windows 桌面。
--covers 可指定源码内的 crates/lumaisle/assets/preset-covers，追加 14 张内置封面的仿色对照。
--strict 任一验收条件不满足时返回 1。
默认只报告结果。环境错误或测试无法执行时返回 2。仅依赖 Python 3.10+ 与 Pillow。
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import statistics
import struct
import subprocess
import sys
from tempfile import TemporaryDirectory
import zlib

from PIL import Image, ImageChops


def checksum(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def dimensions(path: Path) -> tuple[int, int]:
    with Image.open(path) as image:
        return image.size


def changed(a: Path, b: Path) -> int:
    """计算任一 RGB 通道变化的像素数，忽略 PNG 的压缩方式和元数据。"""
    with Image.open(a) as x, Image.open(b) as y:
        if x.size != y.size:
            raise ValueError(f"比较图尺寸不一致 {x.size} 和 {y.size}")
        r, g, b_channel = ImageChops.difference(x.convert("RGB"), y.convert("RGB")).split()
        maximum = ImageChops.lighter(ImageChops.lighter(r, g), b_channel)
        return x.width * x.height - maximum.histogram()[0]


def chart(path: Path, width: int, height: int) -> None:
    """内存中构造一张 RGB 测试图，只写入新建的临时目录。"""
    def chunk(tag: bytes, payload: bytes) -> bytes:
        return (struct.pack(">I", len(payload)) + tag + payload
                + struct.pack(">I", zlib.crc32(tag + payload)))

    header = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    rows = [bytes([0]) + b"".join(bytes((24 + x * 199 // width, 55 + s * 12,
                                          30 + (width - x) * 160 // width))
                                  for x in range(width)) for s in range(10)]
    compressor = zlib.compressobj(2)
    body = b"".join(compressor.compress(rows[y * 10 // height]) for y in range(height))
    path.write_bytes(bytes.fromhex("89504e470d0a1a0a") + chunk(b"IHDR", header)
                     + chunk(b"IDAT", body + compressor.flush()) + chunk(b"IEND", b""))


def check(app: Path, cards: Path, root: Path, gui: bool, covers: Path | None) -> int:
    env = {k: v for k, v in os.environ.items() if not k.upper().startswith("LUMAISLE_")}
    env.update(APPDATA=str(root), LOCALAPPDATA=str(root), TEMP=str(root), TMP=str(root),
               LUMAISLE_AI_URL="http://127.0.0.1:1/v1", LUMAISLE_AI_LOG="0",
               LUMAISLE_AI_CONFIG=str(root / "empty.json"), LUMAISLE_PACKS=str(root / "none"),
               RAYON_NUM_THREADS="4")
    launch = {}
    if os.name == "nt":
        si = subprocess.STARTUPINFO()
        si.dwFlags |= subprocess.STARTF_USESHOWWINDOW
        si.wShowWindow = subprocess.SW_HIDE
        launch = dict(startupinfo=si, creationflags=subprocess.CREATE_NO_WINDOW)
    failures = []

    def test(ok: bool, note: str) -> None:
        print("通过" if ok else "待修", note)
        if not ok:
            failures.append(note)

    def run(*args, allow_refusal=False, cwd=root):
        p = subprocess.run([app, *args, "--cpu"], env=env, cwd=cwd, capture_output=True,
                           timeout=150, **launch)
        if p.returncode and (not allow_refusal or p.returncode != 1):
            msg = (p.stderr or p.stdout).decode("utf8", "replace")[-350:]
            raise RuntimeError(f"{args[0]} 退出码 {p.returncode}。{msg}")
        return p

    for name in ("a.png", "b.png"):
        shutil.copyfile(cards / name, root / name)
    a = root / "a.png"
    baseline = checksum(a)
    (root / "edit.json").write_text('{"exposure_c":30}', "utf8")
    (root / "tone.json").write_text(
        '[{"name":"adjust_photo","arguments":{"params":{"exposure_c":30}}}]', "utf8")
    (root / "match.json").write_text(json.dumps([{"name": "adjust_photo", "arguments": {
        "params": {"color_match_strength": 80, "color_match_tone": 85, "color_match_color": 85}
    }}]), "utf8")

    print("① 同路径写入保护（每次都用全新临时副本）")
    for mode in (["process", "ai", "gui"] if gui else ["process", "ai"]):
        sample = root / f"{mode}-copy.png"
        shutil.copyfile(a, sample)
        args = {
            "process": ["process", "-i", sample.name, "--set", "exposure_c=30", "-o", sample.name],
            "ai": ["ai", "-i", sample.name, "--replay", "tone.json", "-o", sample.name],
            "gui": ["gui", "--open", sample.name, "--params", "edit.json", "--export",
                    sample.name, "--quit", "--report", "guard.log"],
        }[mode]
        result = run(*args, allow_refusal=True)
        intact = sample.is_file() and checksum(sample) == baseline
        outcome = "未改写" if intact else "被改写" if sample.is_file() else "已不存在"
        test(intact and result.returncode == 1, f"{mode} · 返回 {result.returncode} · 输入文件{outcome}")

    # Only temporary copies are used, even when testing refusal through aliases.
    os.link(a, root / "alias.png")
    for label, command in [
        ("硬链接", ["process", "-i", a, "-o", "alias.png"]),
        ("AI 参数写入", ["ai", "-i", a, "--replay", "tone.json", "--out-params", a]),
        ("AI 工程写入", ["ai", "-i", a, "--replay", "tone.json", "--out-project", a]),
        ("AI 记录写入", ["ai", "-i", a, "--replay", "tone.json", "--trace", a]),
        ("参考图保护", ["process", "-i", "b.png", "--reference", a, "-o", a]),
    ]:
        refused = run(*command, allow_refusal=True)
        test(refused.returncode == 1 and checksum(a) == checksum(root / "alias.png") == baseline,
             f"{label} · 拒绝覆盖且内容不变")
    if os.name == "nt" and (root / "A.PNG").exists():
        refused = run("process", "-i", a, "-o", "A.PNG", allow_refusal=True)
        test(refused.returncode == 1 and checksum(a) == baseline, "Windows 大小写别名")
    if gui:
        refused = run("gui", "--open", a, "--report", a, "--quit", allow_refusal=True)
        test(refused.returncode == 1 and checksum(a) == baseline, "GUI 报告不能覆盖输入照片")
    out = root / "previous.png"
    out.write_bytes(b"previous export")
    run("process", "-i", a, "-o", out)
    test(dimensions(out) == dimensions(a) and checksum(a) == baseline, "可以显式覆盖其他成片")
    group = root / "batch"
    group.mkdir()
    shutil.copyfile(a, group / a.name)
    refused = run("batch", "-i", group, "-o", group, "--format", "png", "--set", "exposure_c=40",
                  "--overwrite", allow_refusal=True)
    test(refused.returncode == 1 and checksum(group / a.name) == baseline, "批处理覆盖模式仍保护原片")
    run("batch", "-i", group, "-o", group, "--format", "png", "--set", "exposure_c=40")
    test(checksum(group / a.name) == baseline and len(list(group.glob("*.png"))) == 2,
         "批处理默认同目录另起文件名")

    run("ai", "-i", a, "--replay", "tone.json", "-o", "collision.png",
        "--out-params", "collision.png", allow_refusal=True)
    test(not (root / "collision.png").exists(), "AI 多项输出同名时不产生部分结果")
    print("② 工作分辨率与交付尺寸（不启用超分）")
    large = root / "source.png"
    chart(large, 6000, 4000)
    signature = checksum(large)
    for key, flags, expected in (
        ("默认", [], (6000, 4000)),
        ("仅限制长边 6000", ["--long-edge", "6000"], (6000, 4000)),
        ("显式工作长边 3000", ["--working-px", "3000"], (3000, 2000)),
        ("指定工作长边 6000", ["--working-px", "6000"], (6000, 4000)),
        ("工作长边 6000，导出限制 2048", ["--working-px", "6000", "--long-edge", "2048"], (2048, 1365))
    ):
        out = root / (key + ".png")
        run("process", "-i", large.name, "-o", out.name, *flags)
        size = dimensions(out)
        message = f"{key} → {size[0]}×{size[1]}"
        test(size == expected, message)
    if gui:
        run("gui", "--open", large.name, "--export", "gui-size.png", "--quit", "--report", "size.log")
        w, h = dimensions(root / "gui-size.png")
        test((w, h) == (6000, 4000), f"GUI 自动导出默认尺寸 → {w}×{h}")
    test(signature == checksum(large), "另存后大图输入文件保持不变")

    print("③ 仿色工程重开（全程离线回放）")
    run("ai", "-i", "a.png", "--reference", "b.png", "--replay", "match.json",
        "--out-project", "project.json", "-o", "trial.png")
    doc = json.loads((root / "project.json").read_text("utf8"))
    trial = root / "trial.png"
    test(changed(trial, a) > 0, "正向对照 · 首次仿色确实改变像素")
    test(doc["export"]["format"] == "png", "AI 保存的工程导出格式与实际 PNG 一致")
    test(doc["source"] == "a.png" and doc.get("source_sha256") == baseline,
         "同目录工程保存相对路径和原图摘要")
    profile = doc["params"].get("color_profile", {})
    test(profile.get("version") == 1 and "all" in profile and "b.png" not in json.dumps(doc),
         "工程持久化仿色数据且不包含参考图路径")
    (root / "b.png").unlink()
    run("process", "-i", "a.png", "--project", "project.json", "-o", "reopened.png")
    shutil.copyfile(cards / "b.png", root / "b.png")
    run("process", "-i", "a.png", "--project", "project.json", "--reference", "b.png", "-o", "restored.png")
    run("process", "-i", "a.png", "--project", "project.json", "--reference", "a.png", "-o", "replaced.png")
    test(changed(trial, root / "replaced.png") > 0, "更换参考图后重算数据")
    del doc["params"]["color_profile"]
    (root / "legacy.json").write_text(json.dumps(doc), "utf8")
    old = run("process", "-i", "a.png", "--project", "legacy.json", "-o", "missing.png", allow_refusal=True)
    test(old.returncode == 1 and not (root / "missing.png").exists(), "旧工程缺参考图时拒绝静默丢色")
    run("process", "-i", "a.png", "--project", "legacy.json", "--reference", "b.png", "-o", "legacy-fixed.png")
    test(changed(trial, root / "legacy-fixed.png") == 0, "旧工程重新关联后与首次导出一致")
    (root / "b.png").unlink()
    pairs = [("重开工程", "reopened.png"), ("重新指定同一参考图", "restored.png")]
    if gui:
        run("gui", "--params", "project.json", "--export", "gui-reopen.png", "--quit",
            "--report", "reopen.log")
        pairs.append(("GUI 重开工程", "gui-reopen.png"))
    for label, name in pairs:
        delta = changed(trial, root / name)
        test(delta == 0, f"{label} · 与首次导出相差 {delta:,} 个像素")
    print(f"观察 重开与原始输入相差 {changed(root / 'reopened.png', a):,} 个像素")
    test(checksum(a) == baseline, "原始色卡副本保持不变")

    if gui:
        print("④ 单图工程随原片移动（目录迁移另测）")
        src = root / "album"
        dst = root / "moved"
        src.mkdir()
        shutil.copyfile(a, src / "in.png")
        run("ai", "-i", "in.png", "--replay", root / "tone.json", "-o", "first.png",
            "--out-project", "one.json", cwd=src)
        if (src.resolve().parent != root.resolve() or dst.resolve().parent != root.resolve()
                or dst.exists() or src.is_symlink()):
            raise RuntimeError("测试目录检查失败")
        src.rename(dst)
        p = run("gui", "--params", "one.json", "--export", "auto.png", "--quit",
                "--report", "open.log", cwd=dst, allow_refusal=True)
        test(p.returncode == 0 and changed(dst / "first.png", dst / "auto.png") == 0,
             "单图工程自动重开结果一致")
        run("gui", "--open", "in.png", "--params", "one.json", "--export", "manual.png",
            "--quit", "--report", "manual.log", cwd=dst)
        test(changed(dst / "first.png", dst / "manual.png") == 0, "手动重连同一张原片后结果一致")

        shutil.copyfile(cards / "b.png", dst / "in.png")
        refused = run("gui", "--params", "one.json", "--export", "wrong.png", "--quit",
                      "--report", "wrong.log", cwd=dst, allow_refusal=True)
        test(refused.returncode == 1 and not (dst / "wrong.png").exists(), "同名异图不能自动关联")

        print("⑤ 滤镜缩略图跟随调色")
        if (cards / "c.png").is_file():
            shutil.copyfile(cards / "c.png", root / "c.png")
            (root / "exposure.json").write_text('{"exposure_c":55,"sewen_c":35}', "utf8")
            for name, flags in (("lut0", []), ("lut1", ["--params", "exposure.json"])):
                run("gui", "--open", "c.png", "--screenshot", name + ".png", "--report", name + ".log",
                    "--panel", "富士胶片", "--window-width", "1180", "--window-height", "720", "--quit", *flags)
            with Image.open(root / "lut0.png") as left, Image.open(root / "lut1.png") as right:
                ratio = left.width / 1475
                if left.size == right.size and abs(left.height - 900 * ratio) < 2:
                    # 区域仅用于 1.17 的默认面板布局，避免把不同 DPI 的绝对坐标当成稳定接口。
                    diff = ImageChops.difference(left.convert("RGB"), right.convert("RGB"))
                    for title, rect in (("画布", (110, 66, 898, 593)), ("六张卡片", (1023, 418, 1388, 823))):
                        piece = diff.crop(tuple(round(v * ratio) for v in rect))
                        r, g, b = piece.split()
                        pixels = piece.width * piece.height - ImageChops.lighter(ImageChops.lighter(r, g), b).histogram()[0]
                        test(pixels > piece.width * piece.height * 0.03,
                             f"{left.width}×{left.height} 截图中{title}区域有 {pixels:,} 个像素变化")
                else:
                    test(False, "窗口比例与基准布局不符，无法可靠比对")
        else:
            test(False, "未找到 c.png 色卡")

        print("⑥ 试修面板不遮挡主画布，主画布显示当前候选")
        run("ai", "-i", "c.png", "--replay", cards / "teal.json", "-o", "candidate.png")
        with Image.open(root / "candidate.png") as candidate:
            chart_pixels = candidate.convert("RGB")
            expected = [chart_pixels.getpixel((int(x * candidate.width), int(y * candidate.height)))
                        for y in (0.21, 0.64) for x in (0.16, 0.50, 0.83)]
        for width, height in ((960, 640), (1280, 720)):
            name = f"review-{width}"
            run("gui", "--open", "c.png", "--review-plan", cards / "teal.json",
                "--window-width", str(width), "--window-height", str(height),
                "--screenshot", name + ".png", "--report", name + ".log", "--quit")
            # Sample the interior of all six swatches, away from the dock and its thumbnails.
            with Image.open(root / (name + ".png")) as shot:
                screen = shot.convert("RGB")
                actual = [screen.getpixel((int(x * shot.width), int(y * shot.height)))
                          for y in (0.34, 0.635) for x in (0.10, 0.30, 0.49)]
            error = max(abs(x - y) for a_pixel, b_pixel in zip(actual, expected)
                        for x, y in zip(a_pixel, b_pixel))
            test(error <= 3, f"{width}×{height} 试修主图六处取样 · 单通道最大误差 {error}/255")

    if covers:
        print("追加测试 · 14 张仓库人像封面，仿色强度 40，按编号循环配对")
        (root / "weak.json").write_text(
            '[{"name":"adjust_photo","arguments":{"params":{"color_match_strength":40}}}]', "utf8")
        photos = [covers / f"{n}-preset.jpg" for n in range(1, 15)]
        affected, restored, baseline_matches = 0, 0, 0
        ratios = []
        for original, ref in zip(photos, photos[1:] + photos[:1]):
            pair = root / original.stem
            pair.mkdir()
            shutil.copyfile(original, pair / "original.jpg")
            shutil.copyfile(ref, pair / "reference.jpg")
            run("ai", "-i", "original.jpg", "--reference", "reference.jpg", "--replay", root / "weak.json",
                "--out-project", "weak-project.json", "-o", "initial.png", cwd=pair)
            for output, flags in (
                ("neutral.png", []), ("opened.png", ["--project", "weak-project.json"]),
                ("reattached.png", ["--project", "weak-project.json", "--reference", "reference.jpg"])
            ):
                run("process", "-i", "original.jpg", "-o", output, *flags, cwd=pair)
            diff = changed(pair / "initial.png", pair / "opened.png")
            w, h = dimensions(pair / "initial.png")
            ratios.append(diff / (w * h))
            affected += int(diff > 0)
            restored += int(changed(pair / "initial.png", pair / "reattached.png") == 0)
            baseline_matches += int(changed(pair / "neutral.png", pair / "opened.png") == 0)
        test(affected == 0, f"重开后有差异的工程 {affected}/14 · 差异像素比例中位数 {statistics.median(ratios):.2%}")
        test(restored == 14, f"重新指定参考图后与首次导出一致 {restored}/14")
        test(baseline_matches == 0, f"重开结果与未仿色基准一致 {baseline_matches}/14")

    print(f"完成 · {len(failures)} 项待修。")
    return len(failures)


def main() -> int:
    parser = argparse.ArgumentParser(description="光屿修图单图交付回归。仅在临时目录中运行。")
    parser.add_argument("exe", type=Path, help="便携版 LumaIsle.exe")
    parser.add_argument("--cards", type=Path, help="含 a.png 和 b.png 的 docs/lab 文件夹")
    parser.add_argument("--covers", type=Path, help="可选。源码中的 preset-covers 文件夹")
    parser.add_argument("--gui", action="store_true", help="附加 GUI 自动导出与单图搬迁验证")
    parser.add_argument("--strict", action="store_true", help="有待修项时以退出码 1 结束，可用于持续集成")
    args = parser.parse_args()
    app = args.exe.resolve(strict=True)
    cards = (args.cards or app.parent / "docs" / "lab").resolve()
    if not app.is_file() or not all((cards / name).is_file() for name in ["a.png", "b.png"]):
        parser.error("找不到可执行文件或测试色卡。请确认便携版完整，或指定 --cards。")
    if args.gui and not all((cards / name).is_file() for name in ["c.png", "teal.json"]):
        parser.error("--gui 需要 docs/lab/c.png 和 teal.json。")
    if args.covers and not all((args.covers / f"{i}-preset.jpg").is_file() for i in range(1, 15)):
        parser.error("--covers 需要源码中的 1-preset.jpg 至 14-preset.jpg。")
    print("程序 SHA-256", checksum(app))
    with TemporaryDirectory(prefix="LumaIsle-check-") as folder:
        count = check(app, cards.resolve(), Path(folder).resolve(), args.gui,
                      args.covers.resolve() if args.covers else None)
    return int(bool(count) and args.strict)


if __name__ == "__main__":
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(encoding="utf-8")
    try:
        sys.exit(main())
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError, KeyError) as exc:
        print("无法完成测试。", exc, file=sys.stderr)
        sys.exit(2)
