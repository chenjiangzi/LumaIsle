"""Create a reproducible multi-scene delivery with good, held and blocked frames."""
from pathlib import Path
import json
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from feature_qa import Check
from verify_delivery import chart


def main():
    with Check(__doc__) as q:
        chart(q.root / "灯光 甲.png", 640, 426)
        chart(q.root / "小样.png", 190, 140)
        q.run("process", "-i", "灯光 甲.png", "--set", "exposure_c=-24", "-o", "暗一档.png")
        q.run("process", "-i", "灯光 甲.png", "--set", "exposure_c=-100",
              "--set", "brightness_c=-100", "--set", "contrast_c=100", "-o", "暗部.png")
        q.write("曲线.json", {"params": {"sewen_c": 7}, "source": "灯光 甲.png"})
        plan = {
            "policy": {"inherit_wb": True, "min_long_edge": 450, "web": True, "proof": True},
            "export": {"format": "png"},
            "items": [
                {"source": "暗一档.png", "group": 1},
                {"project": "曲线.json", "group": 1, "standard": True},
                {"source": "小样.png", "group": 1},
                {"source": "灯光 甲.png", "group": 2, "standard": True},
                {"source": "暗部.png", "group": 2},
                {"source": "已移走.png", "group": 2},
                {"source": "灯光 甲.png", "group": 2, "exclude": True},
            ],
        }
        q.write("plan.json", plan)
        originals = {p.name: q.sha(p) for p in q.root.glob("*.png")}
        cmd = ["deliver", "--plan", "plan.json"]
        rows = json.loads(q.run(*cmd))
        assert len(rows) == 7 and rows[0]["changed"]
        r = rows[0]["row"]
        target = r["standard_light"]
        assert abs(r["after"]["light"] - target) < abs(r["before"]["light"] - target)
        assert [row["selected"] for row in rows] == [True, True, False, True, False, False, False]
        assert "size" in [i["code"] for i in rows[2]["row"]["issues"]]
        assert any(i["point"] for i in rows[4]["row"]["issues"])
        assert rows[5]["row"]["blocked"]
        assert not q.exists("group")
        res = json.loads(q.run(*cmd, "-o", "group"))
        assert res == q.read("group/manifest.json")
        assert (res["delivered"], res["skipped"], res["failed"]) == (3, 4, 0)
        assert [r["status"] for r in res["rows"]] == [
            "delivered", "delivered", "review", "delivered", "review", "blocked", "skipped"
        ]
        assert q.exists("group/index.html") and q.exists("group/SHA256SUMS.txt")
        outputs = [x for row in res["rows"] for x in row["products"]]
        assert len(outputs) == 9
        for product in outputs:
            name = Path("group") / product["file"]
            assert q.sha(name) == product["sha256"]
            assert q.image(name).size == (product["width"], product["height"])
        sig = q.sha("group/manifest.json")
        q.run(*cmd, "-o", "group", reject=True)
        assert q.sha("group/manifest.json") == sig
        q.run(*cmd, "--approve", "6", "-o", "blocked", reject=True)
        assert not q.exists("blocked")
        approved = json.loads(q.run(*cmd, "--approve", "3", "-o", "second"))
        assert approved["rows"][2]["status"] == "approved"
        assert approved["delivered"] == 4 and approved["skipped"] == 3
        assert all(q.sha(p) == h for p, h in originals.items())
        if q.gui:
            q.run("gui", "--open", "灯光 甲.png", "--panel", "组照交付", "--screenshot", "复核.png",
                  "--report", "gui.log", "--quit")
            assert q.image("复核.png").width >= 900
        print("PASS two groups, exposure recheck, size and shadow holds, missing file block, opt-in, nine verified outputs")


if __name__ == "__main__":
    main()
