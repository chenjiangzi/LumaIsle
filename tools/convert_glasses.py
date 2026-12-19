"""Convert the published TinySegNet full-glasses checkpoint to fixed-size ONNX.

Usage: python tools/convert_glasses.py segmentation_full_tinysegnet_v1.pth glasses_full.onnx
Requires PyTorch 2.11 CPU and ONNX. No online access or custom operators.
Topology adapted from Mantas Birškus, MIT (crates/lumacore/licenses/Glasses-MIT.txt).
https://github.com/mantasu/glasses-detector/blob/246ce6ade849f740f8f1bd4fb197ea2e89fc3d23/src/glasses_detector/architectures/tiny_binary_segmenter.py
"""

import argparse
import hashlib
from io import BytesIO
from pathlib import Path

import onnx
import torch
from torch import nn

CHECKSUM = "da025fa4218dbc99877a9c99439a6b3a23c86d62dc5b4581a48842abcced0b6d"


def conv(inputs, outputs):
    return nn.Sequential(
        nn.Conv2d(inputs, outputs, 3, padding=1, bias=False),
        nn.BatchNorm2d(outputs), nn.ReLU(),
    )


class Block(nn.Module):
    """At 256x256, skip tensor sizes always match without padding."""

    def __init__(self, inputs, outputs, up=False):
        super().__init__()
        if up:
            self.conv0 = nn.ConvTranspose2d(inputs, inputs, 2, stride=2)
        self.conv1 = conv(inputs * (2 if up else 1), outputs)
        self.conv2 = conv(outputs, outputs)

    def forward(self, x, skip=None):
        if skip is None:
            x = nn.functional.max_pool2d(x, 2)
        else:
            x = torch.cat([skip, self.conv0(x)], dim=1)
        return self.conv2(self.conv1(x))


class FullGlasses(nn.Module):
    def __init__(self):
        super().__init__()
        self.first = nn.Sequential(conv(3, 16), conv(16, 16))
        self.down1, self.down2, self.down3 = Block(16, 32), Block(32, 64), Block(64, 64)
        self.up1, self.up2, self.up3 = Block(64, 32, True), Block(32, 16, True), Block(16, 16, True)
        self.last = nn.Conv2d(16, 1, 1)

    def forward(self, x):
        a = self.first(x)
        b = self.down1(a)
        c = self.down2(b)
        x = self.up1(self.down3(c), c)
        return self.last(self.up3(self.up2(x, b), a))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("checkpoint", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    data = args.checkpoint.read_bytes()
    if hashlib.sha256(data).hexdigest() != CHECKSUM:
        raise SystemExit("Expected the full TinySegNet checkpoint from release v1.0.0")
    model = FullGlasses()
    model.load_state_dict(torch.load(BytesIO(data), map_location="cpu", weights_only=True))
    model.eval()
    stream = BytesIO()
    with torch.no_grad():
        torch.onnx.export(
            model, torch.zeros((1, 3, 256, 256)), stream,
            input_names=["image"], output_names=["logits"], opset_version=17, dynamo=False,
        )
    exported = stream.getvalue()
    onnx.checker.check_model(onnx.load_model_from_string(exported))
    with args.output.open("xb") as fp:
        fp.write(exported)
    print(hashlib.sha256(exported).hexdigest(), args.output.name)


if __name__ == "__main__":
    main()
