"""Offline, end-to-end checks. No external gateway or photos required."""
import argparse
import base64
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
import os
from pathlib import Path
from subprocess import run
import tempfile
import threading
import sys

# The portable Python distribution runs in isolated mode without a script directory.
sys.path.insert(0, str(Path(__file__).resolve().parent))
from charts import chart


def tool(name, **args):
    return {"type": "function", "id": "local-test", "function": {
        "name": name, "arguments": json.dumps(args)}}


class Mock(BaseHTTPRequestHandler):
    def do_POST(self):
        assert self.path == "/v1/chat/completions"
        req = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.server.requests.append(req)
        msg = self.server.responses.pop(0)
        result = json.dumps({"model": "offline", "choices": [{
            "finish_reason": msg.pop("reason", "stop"), "message": msg
        }]}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(result)))
        self.end_headers()
        self.wfile.write(result)

    def log_message(self, *_):
        pass


def images(msg):
    parts = msg["messages"][1]["content"]
    if isinstance(parts, str):
        return []
    return [base64.b64decode(v["image_url"]["url"].split(",")[1])
            for v in parts if v["type"] == "image_url"]


def check(exe, root, server):
    def invoke(*args, success=True):
        env = {k: v for k, v in os.environ.items() if not k.startswith("LUMAISLE_")}
        env.update(LUMAISLE_AI_CONFIG=str(root / "empty.json"),
                   LUMAISLE_AI_LOG="0", LUMAISLE_PACKS=str(root / "no-packs"),
                   LUMAISLE_AI_URL=f"http://127.0.0.1:{server.server_port}/v1")
        p = run([exe, *args], capture_output=True, timeout=120, env=env, cwd=root)
        assert (p.returncode == 0) == success, (args, p.stdout.decode("utf8", "replace")[-500:],
                                               p.stderr.decode("utf8", "replace")[-500:])
        return p.stdout.decode("utf8")

    def edit(*args, success=True):
        return invoke("ai", "-i", "local_input_do_not_share.png", "--prompt",
                      "调整色调并回看", *args, success=success)

    def load(name):
        return json.loads((root / name).read_text("utf8"))

    target = root / "local_input_do_not_share.png"
    chart(target, [(41, 29, 39), (44, 140, 98), (13, 17, 55)] * 2)
    original = target.read_bytes()
    manifest = json.loads(invoke("ai-tools"))
    controls = {s["key"] for s in manifest["controls"]}
    assert len(controls) == 221 and len(manifest["aliases"]) == 10
    assert len(manifest["regions"]) == 33 and manifest["face_controls"] == 31
    for skill in ["portrait", "retouch", "color", "makeup", "idphoto", "body","landscape"]:
        dry = edit("--dry-run", "--skill", skill)
        assert all(name in dry for name in controls)
        assert target.name not in dry and str(root) not in dry
    assert not server.requests
    print("PASS     seven skills, complete inventory, dry run has no network requests")

    server.responses[:] = [
        {"tool_calls": [tool("adjust_photo", params={"brightness_c": 9, "exposure_c": 15}),
                        tool("grade_region", shape="radial", x=20, y=25, radius=16, params={"saturation": -45})]},
        {"tool_calls": [tool("adjust_photo", params={"exposure_c": 11}),
                        tool("grade_region", index=1, params={"saturation": -25}),
                        tool("set_curve", channel="rgb", points=[[0, 0], [125, 129], [255, 255]])]}]
    edit("--review", "--trace", "run.json", "--out-params", "edit.json",
         "--out-project", "doc.json", "-o", "render.png")
    a, b = server.requests
    assert len(a["tools"]) == 5 and len(b["tools"]) == 4
    assert len(images(a)) == 1 and len(images(b)) == 2
    assert all(len(v["messages"])==3 and v["messages"][-1]["role"]=="user" and
               v["messages"][-1]["content"].startswith("调整色调并回看") for v in (a,b))
    assert "mean_y" in b["messages"][-1]["content"] and "首轮动作" in b["messages"][-1]["content"]
    assert images(a)[0] == images(b)[0] != images(b)[1]
    assert all(b"Exif\x00\x00" not in i for i in images(b))
    assert all(target.name not in str(q) and str(root) not in str(q) for q in server.requests)
    runlog, p = load("run.json"), load("edit.json")
    assert len(runlog["turns"]) == 2 and runlog["turns"][0]["stats"] != runlog["before"]
    assert p["exposure_c"] == 11 and p["brightness_c"] == 9
    assert len(p["local_layers"]) == 1 and p["local_layers"][0]["saturation"] == -25
    assert json.loads(p["curve_state"])["points"]["rgb"][1] == [125, 129]
    assert load("doc.json")["params"] == p
    edit("--replay", "run.json", "-o", "replay.png")
    assert (root / "render.png").read_bytes() == (root / "replay.png").read_bytes()
    assert len(server.requests) == 2
    print("PASS     two real renderer passes, actual preview transmitted to mock, byte-identical offline replay")

    server.responses[:] = [{"content": json.dumps({"summary": "OK", "params": {"contrast_c": 9}})},
                           {"tool_calls": [tool("finish_review", decision="keep")]}]
    edit("--review", "--no-image", "--reference", str(target), "--trace", "text.json")
    assert all(not images(q) and len(q["messages"])==2 for q in server.requests[2:])
    assert all(target.name not in str(q) for q in server.requests[2:])
    assert load("text.json")["turns"][0]["transport"] == "json"
    print("PASS     text-only mode omits original and reference images, keep decision")

    server.responses[:] = [{"content": '[{"name":"adjust_photo","arguments":{"params":{"contrast_c":15}}}]'}]
    edit("--json-only")
    assert "tools" not in server.requests[-1] and server.requests[-1]["response_format"]["type"] == "json_object" and server.requests[-1]["tool_choice"] == "none"
    print("PASS     explicit JSON-only compatibility")

    # A second pass must not apply a relative delta twice. The model can
    # only see the pinned layer, even if it tries to change the base instead.
    layer_path = root / "private-layer.png"
    chart(layer_path, [(72, 121, 23), (92, 88, 33), (174, 36, 52)] * 2)
    layers = [{"path": str(layer_path), "scale": 37, "grade": {"tint": 37}},
              {"path": str(layer_path), "scale": 61, "grade": {"exposure": 3}}]
    (root / "layer.json").write_text(json.dumps({"params": {
        "image_layers": layers, "exposure_c": 8}}), encoding="utf8")
    lock = ["--only-layer", "2", "--project", "layer.json"]
    count = len(server.requests)
    dry = edit(*lock, "--dry-run", "--json-only")
    assert "mix_layer" in dry and "adjust_photo" not in dry
    assert len(server.requests) == count
    server.responses[:] = [
        {"tool_calls": [tool("mix_layer", index=2, grade={"exposure": 11})]},
        {"tool_calls": [tool("mix_layer", index=2, grade={"exposure": 19})]},
    ]
    edit(*lock, "--review", "--out-project", "layer-result.json", "--trace", "layer-trace.json")
    saved = load("layer-result.json")["params"]
    assert saved["exposure_c"] == 8 and saved["image_layers"][0]["grade"]["tint"] == 37
    assert saved["image_layers"][1]["grade"]["exposure"] == 11
    assert "重复" in load("layer-trace.json")["warning"]
    for req in server.requests[count:]:
        functions = {f["function"]["name"]: f["function"] for f in req["tools"]}
        assert set(functions) <= {"mix_layer", "skip_edit", "finish_review"}
        assert functions["mix_layer"]["parameters"]["properties"]["index"]["enum"] == [2]
        assert layer_path.name not in str(req) and str(root) not in str(req)
        assert "exposure_c" not in str(req["messages"][0])
    for foreign in [tool("mix_layer", index=1, opacity=95),
                    tool("adjust_photo", params={"exposure_c": 18})]:
        server.responses[:] = [
            {"tool_calls": [tool("mix_layer", index=2, grade={"temperature": 5})]},
            {"tool_calls": [foreign]},
        ]
        edit(*lock, "--review", "--out-project", "wrong.json", success=False)
        assert not (root / "wrong.json").exists()
    print("PASS     scoped layer schema, review bounds, repeated relative changes and privacy")

    bad = [{"tool_calls": [tool("adjust_photo", params={"exposure_c": 10, "missing": 3})]},
           {"tool_calls": [tool("adjust_photo", params={"exposure_c": 120})]},
           {"tool_calls": [tool("adjust_photo", params={"lipstick_choice": 92})]},
           {"tool_calls": [tool("adjust_photo", params={"color_match_strength": 70})]},
           {"tool_calls": [tool("grade_region", shape="radial", path="no", params={"contrast": 20})]},
           {"tool_calls": [tool("set_curve", channel="blue", points=[[0, 0], [5, 20], [4, 20], [255, 255]])]},
           {"tool_calls": [tool("adjust_photo", params={"brightness_c": 5}), tool("mix_layer", index=1, opacity=50)]},
           {"tool_calls": [tool("finish_review", decision="keep")]},
           {"tool_calls": [tool("adjust_photo", params={"brightness_c": 0})]},
           {"reasoning_content": '{"params":{"exposure_c":10}}'},
           {"reason": "length", "content": '{"params":{"exposure_c":10}}'},
           {"content": '{"params":{"brightness_c":9}} trailing'}]
    for msg in bad:
        server.responses[:] = [msg]
        count = len(server.requests)
        edit("--out-params", "wrong.json", "-o", "wrong.png", success=False)
        assert len(server.requests) == count + 1
        assert not (root / "wrong.png").exists() and not (root / "wrong.json").exists()
    server.responses[:] = [{"tool_calls": [tool("adjust_photo", params={"exposure_c": 20})]},
                           {"tool_calls": [tool("finish_review", decision="discard")]}]
    edit("--review", "--out-project", "wrong.json", success=False)
    assert not (root / "wrong.json").exists()
    assert target.read_bytes() == original
    print(f"PASS     {len(bad)} invalid responses rejected atomically; discard leaves source untouched")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("executable", type=Path)
    args = parser.parse_args()
    with HTTPServer(("127.0.0.1", 0), Mock) as server, tempfile.TemporaryDirectory() as temp:
        server.requests = []
        server.responses = []
        t = threading.Thread(target=server.serve_forever, daemon=True)
        t.start()
        try:
            check(args.executable.resolve(), Path(temp), server)
        finally:
            server.shutdown()
            t.join()
