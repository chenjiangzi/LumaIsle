"""Exercise actual smart renders, protection, project replay and local preference updates."""
import json
from pathlib import Path
import sys
import struct

sys.path.insert(0, str(Path(__file__).resolve().parent))
from feature_qa import Check


def main():
    with Check(__doc__) as q:
        layer = {"shape": "radial", "radius": 32, "feather": 26, "style_lock": True}
        q.write("锁定.json", {"params": {"local_layers": [layer]}})
        call = ["looks", "-i", "c.png", "--project", "锁定.json"]
        result = json.loads(q.run(*call, "--style", "cool", "--out-project", "edit.json",
                                  "-o", "selected.png"))
        assert len({c["grade"]["style"] for c in result["options"]}) == 6
        assert 0 < result["protected"] < 1 and result["choices"] == 0
        saved = q.read("edit.json")["params"]["smart_grade"]
        chosen = result["selected"]
        assert saved["style"] == chosen["style"] == "cool"
        assert saved["strength"] == chosen["strength"]
        # The CLI expands f32 through a generic JSON number; compare the engine's exact precision.
        assert struct.pack("6f", *saved["controls"]) == struct.pack("6f", *chosen["controls"])
        q.run("process", "-i", "c.png", "--project", "edit.json", "-o", "replay.png")
        before, after = q.image("c.png"), q.image("selected.png")
        x, y = before.width // 2, before.height // 2
        center = (x - 9, y - 9, x + 9, y + 9)
        assert after.crop(center).tobytes() == before.crop(center).tobytes()
        assert after.tobytes() != before.tobytes()
        assert after.tobytes() == q.image("replay.png").tobytes()
        q.run(*call, "--strength", "0", "-o", "neutral.png")
        assert q.image("neutral.png").tobytes() == before.tobytes()
        ballot = [*call, "--taste-file", "votes.json", "--prefer", "warm", "--over", "cool"]
        first = json.loads(q.run(*ballot))
        assert first["choices"] == 1
        weights = {c["grade"]["style"]: c["personal"] for c in first["options"]}
        assert weights["warm"] > weights["cool"]
        assert set(q.read("votes.json")) == {"votes", "weights", "by_light"}
        signed = q.sha("votes.json")
        q.run(*call, "--taste-file", "votes.json", "--prefer", "cool", "--over", "cool", reject=True)
        assert signed == q.sha("votes.json")
        q.run(*call, "-o", "c.png", reject=True)
        q.write("full.json", {"local_layers": [{"style_lock": True, "shape": "full"}]})
        q.run("looks", "-i", "c.png", "--project", "full.json", "-o", "locked.png", reject=True)
        assert not q.exists("locked.png")
        if q.gui:
            q.run("gui", "--params", "edit.json", "--panel", "智能候选",
                  "--screenshot", "候选.png", "--report", "gui.log", "--quit")
            assert q.image("候选.png").width >= 900
        print("PASS six adaptive looks, protected center, full lock, zero strength, ranking, private votes, project replay")


if __name__ == "__main__":
    main()
