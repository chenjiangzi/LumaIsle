"""Export the two pinned idealo NIMA/MobileNet checkpoints for local inference.

Usage: python tools/convert_nima.py source_directory model_directory
Requires NumPy, h5py and ONNX. No TensorFlow or network access is required.
Source: https://github.com/idealo/image-quality-assessment/tree/dceaf7c2d218bc6e80b21d6e147e3b56a21b7f31/models/MobileNet
Weights copyright 2018 idealo internet GmbH, Apache License 2.0.
This converter preserves the symmetric zero padding of Keras 2.1.6.
"""

import argparse
import hashlib
from pathlib import Path

import h5py
import numpy as np
import onnx
from onnx import TensorProto, helper as h, numpy_helper


FILES = {
    "aesthetic": (
        "weights_mobilenet_aesthetic_0.07.hdf5",
        "e563ad91b3d47410e45f7238f07ab8f6abd1bd0c4b18a4b0af9c681a21a91cb2",
    ),
    "technical": (
        "weights_mobilenet_technical_0.11.hdf5",
        "78c8bb95098fd27695de4147465f4fd504d0ca5e11699a487534854b5aeb3036",
    ),
}


def export(kind, source, output):
    filename, expected = FILES[kind]
    src = source / filename
    if hashlib.sha256(src.read_bytes()).hexdigest() != expected:
        raise ValueError(f"Unexpected checkpoint digest for {filename}")
    nodes, constants = [], []

    def parameter(key, value):
        a = np.asarray(value, dtype=np.float32)
        if not np.isfinite(a).all():
            raise ValueError(f"Invalid values in {key}")
        constants.append(numpy_helper.from_array(a, name=key))
        return key

    def op(name, label, *args, **attrs):
        nodes.append(h.make_node(name, list(args), [label], name=label, **attrs))
        return label

    lo, hi = parameter("low", 0), parameter("high", 6)
    with h5py.File(src, "r") as model:
        def array(layer, key):
            return model[f"{layer}/{layer}/{key}:0"][()]

        def unit(previous, name, stride, depthwise=False):
            raw = array(name, "depthwise_kernel" if depthwise else "kernel")
            weight = raw.transpose((2, 3, 0, 1) if depthwise else (3, 2, 0, 1))
            kernel = parameter(name + "_weights", weight)
            y = op("Conv", name, previous, kernel,
                   group=weight.shape[0] if depthwise else 1,
                   pads=[weight.shape[2] // 2] * 4, strides=[stride] * 2)
            batch = name + "_bn"
            stats = [parameter(batch + "_" + k, array(batch, k))
                     for k in ("gamma", "beta", "moving_mean", "moving_variance")]
            y = op("BatchNormalization", batch, y, *stats, epsilon=0.001)
            return op("Clip", name + "_relu6", y, lo, hi)

        value = unit("input", "conv1", 2)
        for n in range(1, 14):
            value = unit(value, f"conv_dw_{n}", 2 if n in (2, 4, 6, 12) else 1, True)
            value = unit(value, f"conv_pw_{n}", 1)
        pooled = op("GlobalAveragePool", "pooled", value)
        flat = op("Flatten", "flat", pooled, axis=1)
        scores = op("Gemm", "logits", flat,
                    parameter("head", array("dense_1", "kernel")),
                    parameter("bias", array("dense_1", "bias")))
        op("Softmax", "probabilities", scores, axis=1)

    graph = h.make_graph(nodes, "LumaIsle-NIMA-" + kind, [
        h.make_tensor_value_info("input", TensorProto.FLOAT, ["batch", 3, 224, 224])
    ], [h.make_tensor_value_info("probabilities", TensorProto.FLOAT, ["batch", 10])], constants)
    network = h.make_model(graph, producer_name="LumaIsle", opset_imports=[h.make_opsetid("", 13)])
    network.ir_version = 8
    network.doc_string = "idealo NIMA " + kind + " | Apache-2.0 | RGB NCHW [-1,1]"
    onnx.checker.check_model(network)
    output.mkdir(exist_ok=True, parents=True)
    target = output / ("nima_" + kind + ".onnx")
    data = network.SerializeToString()
    if target.exists() and target.read_bytes() != data:
        raise FileExistsError(target)
    if not target.exists():
        target.write_bytes(data)
    print(target.name, len(data), hashlib.sha256(data).hexdigest(), flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("output", type=Path)
    options = parser.parse_args()
    for metric in FILES:
        export(metric, options.source, options.output)
