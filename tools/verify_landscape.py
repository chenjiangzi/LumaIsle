"""Offline CLI checks for LumaIsle's embedded LUTs, landscape trials and dehaze.
Run with Python 3.11+ and Pillow. All inputs, profiles and outputs are isolated.
"""
from pathlib import Path
import argparse
import hashlib
import json
import os
import subprocess
import tempfile
from PIL import Image, ImageChops, ImageStat


def sha(file):
    with file.open('rb') as stream:
        return hashlib.file_digest(stream, 'sha256').hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    args = parser.parse_args()
    exe = args.exe.resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="LumaIsle-scenic-") as folder:
        root = Path(folder)
        env = {k: v for k, v in os.environ.items() if not k.startswith('LUMA')}
        env.update(APPDATA=folder, LOCALAPPDATA=folder, LUMAISLE_PACKS=str(root / 'none'),
                   LUMAISLE_AI_LOG='0', LUMAISLE_AI_URL='http://127.0.0.1:1/v1', RAYON_NUM_THREADS="3")

        def run(*vals, fail=False):
            task = subprocess.run([exe, *map(str, vals)], cwd=root, env=env, capture_output=True, timeout=180)
            if (task.returncode == 0) == fail:
                raise RuntimeError((vals[0], task.returncode, task.stderr.decode('utf8', 'replace')[:280]))
            return task.stdout.decode('utf8')

        # An asymmetric colour chart reveals red/blue ordering errors. The white
        # strip and periodic dark patches make the atmospheric reference known.
        w, h = 320, 216
        clear = Image.new('RGB', (w, h))
        for y in range(h):
            for x in range(w):
                out = (x * 7 % 181, (x + y) % 183, y * 5 % 165)
                if y < h // 6:
                    out = (234,) * 3
                elif x % 13 == 0:
                    out = (9, 12, 11)
                clear.putpixel((x, y), out)
        hazy = Image.blend(clear, Image.new('RGB', (w, h), (234,) * 3), .4)
        photo = root / '风光 样片.png'
        hazy.save(photo)
        original = sha(photo), photo.stat().st_mtime_ns
        controls = json.loads(run('ai-tools'))
        assert any(s['key'] == 'light_defog' for s in controls['controls'])
        assert 'landscape' in run('ai', '--list-skills')
        lut_list = json.loads(run('luts', '--json'))
        assert len(lut_list) == 64 and len({v['id'] for v in lut_list}) == len(lut_list)
        assert len({v['sha256'] for v in lut_list}) == len(lut_list)
        assert {v["family"] for v in lut_list} == {"反转片", "负片", "黑白", "创意", "机内拟色", "电影"}
        assert controls['classic_luts'] == lut_list
        for name, count in [("富士", 25), ("柯达", 30), ("CC", 1), ("NC", 1), ("NN", 1),
                            ("Kodak NC", 2), ("Portra", 8), ("500T", 2), ("电影", 7), ("missing", 0)]:
            found = json.loads(run("luts", "--search", name, "--json"))
            if name == "电影":
                found = [row for row in found if row["family"] == "电影"]
            assert len(found) == count, (name, [row["id"] for row in found])
        base = root / 'base.png'
        run("process", "-i", photo, "-o", base, "--cpu")
        distinct = set()
        for look in lut_list:
            file = root / (look["id"] + '.png')
            run("process", "--cpu", "-i", photo, "--lut", look['id'], "-o", file)
            assert sha(file) != sha(base), look["id"]
            distinct.add(sha(file))
        assert len(distinct) == len(lut_list)
        run("process", "--cpu", "-i", photo, "--lut", "gold-200", "--set", "cube_intensity=0", "-o", "off.png")
        assert sha(base) == sha(root / "off.png")
        for alias, identity in [
            ("cc", "fuji-classic-chrome"), ("富士 NC", "fuji-classic-neg"),
            ("Nostalgic Neg.", "fuji-nostalgic-neg"), ("柯达 Portra 400 NC", "portra-400-nc"),
            ("Kodak 5219", "vision3-500t-2383"), ("250D / 2393", "vision3-250d-2393"),
        ]:
            result = root / (identity + "-alias.png")
            run("process", "--cpu", "-i", photo, "--lut", alias, "-o", result)
            assert sha(result) == sha(root / (identity + ".png")), identity
        for look in ("velvia-50", "open-teal-orange", "tri-x-400", "fuji-classic-chrome",
                     "fuji-classic-neg", "fuji-nostalgic-neg", "vision3-500t-2383",
                     "double-x-5222", "portra-800"):
            cube = root / (look + ".cube")
            run('luts', '--export', look, '-o', cube)
            header = cube.read_text(encoding='utf8')[:10000]
            if look == "double-x-5222":
                assert "GlassMeter by Glass Works" in header and "CC-BY-4.0" in header
            if look.startswith("vision3-"):
                assert "Jan Lohse" in header and "João Almeida" not in header
            run('process', '--cpu', '-i', photo, '--lut', cube, '-o', "external.png")
            run('process', '--cpu', '-i', photo, '--lut', look, '--set', 'cube_intensity=100', '-o', "internal.png")
            with Image.open(root / 'external.png') as a, Image.open(root / 'internal.png') as b:
                assert max(v[1] for v in ImageChops.difference(a, b).getextrema()) <= 1
        plan = root / 'tools.json'
        plan.write_text(json.dumps([{"name": "adjust_photo", "arguments":
                        {"use_lut": "portra-400", "lut_strength": 53.0}}]), encoding='utf8')
        run('ai', '--cpu', '-i', photo, '--replay', plan, '-o', 'look.png', '--out-project', 'project.json')
        doc = json.loads((root / 'project.json').read_text('utf8'))
        assert doc['cube'] == "lumaisle-lut:portra-400"
        run('process', '--cpu', '-i', photo, '--project', 'project.json', '-o', 'look-copy.png')
        assert sha(root / 'look.png') == sha(root / 'look-copy.png')
        run("luts", "--export", "../unknown", "-o", "bad.cube", fail=True)
        assert not (root / "bad.cube").exists()
        print("PASS: 64 embedded looks, multilingual search, film aliases, zero mix, CUBE roundtrips, AI selection and project portability", flush=True)
        for style in ["auto", "natural", "clear", "golden", "blue-hour", "teal-orange", "forest", "mono", "dehaze"]:
            opt = ["--dehaze", 65] if style == "dehaze" else ["--landscape-style", style, "--no-scene-masks"]
            run("ai", "--cpu", "-i", photo, *opt, "--trace", "trace.json",
                "--out-project", "trial.json", "-o", "trial.png")
            trace = json.loads((root / 'trace.json').read_text('utf8'))
            assert trace['landscape']['requested'] == style
            assert trace['turns'][0]['images'] == 0 and trace['turns'][0]['changed_pixels'] > 0
            assert trace['turns'][0]['actions']
            assert str(root).lower() not in json.dumps(trace, ensure_ascii=False).lower()
            doc = json.loads((root / 'trial.json').read_text('utf8'))
            assert not doc['params'].get('local_layers') and not doc.get('liquify', {}).get('faces')
            run('ai', '--cpu', '-i', photo, '--replay', 'trace.json', '-o', 'replay.png')
            run('process', '--cpu', '-i', photo, '--project', 'trial.json', '-o', 'project.png')
            assert sha(root/'trial.png') == sha(root/'replay.png') == sha(root/'project.png')
            if style == "dehaze":
                assert [v['key'] for v in trace['changes']] == ['light_defog']
                mae = lambda im: sum(ImageStat.Stat(ImageChops.difference(clear, im)).mean) / 3
                with Image.open(root / 'trial.png') as im:
                    assert mae(im) < mae(hazy)
                    print('Synthetic fog MAE', round(mae(hazy), 2), '->', round(mae(im), 2), flush=True)
            if style == 'teal-orange':
                assert doc['params']['cg_shadows_h'] == 193
        run("process", "--cpu", "-i", photo, "--set", "light_defog=0", "-o", "zero.png")
        assert sha(base) == sha(root / "zero.png")
        for case in [['--dehaze', 101], ['--dehaze', 0], ['--landscape-style', 'unknown'],
                     ['--landscape-style', 'auto', '--only-layer', '1'], ['--dehaze', '48', '--review']]:
            run('ai', '--cpu', '-i', photo, *case, '-o', 'bad.png', fail=True)
            assert not (root/'bad.png').exists()
        plan.write_text(json.dumps([{"name": "grade_region", "arguments":
                          {"shape": "radial", "x": 50, "y": 50, "radius": 17, "feather": 25,
                           "params": {"defog": 72}}}]), encoding='utf8')
        run('ai', '--cpu', '-i', photo, '--replay', plan, '-o', 'local.png')
        with Image.open(root / 'local.png') as after:
            change = ImageChops.difference(after, hazy).getbbox()
            assert change and change[0] > 40 and change[1] > 30 and change[2] < w - 40 and change[3] < h - 30
        assert (sha(photo), photo.stat().st_mtime_ns) == original
        print("PASS: automatic and seven manual styles, standalone/local dehaze, trace and project replays, rejected inputs")


if __name__ == '__main__':
    main()
