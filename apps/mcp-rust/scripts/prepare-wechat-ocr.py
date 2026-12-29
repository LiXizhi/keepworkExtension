"""Reproduce the bundled Windows ML model. This is not a runtime or build step.

Use Python 3.11 in a disposable environment:
    python -m pip install onnx==1.17.0 numpy==1.26.4 protobuf==5.29.6
    python -m pip download --no-deps --only-binary=:all: rapidocr-onnxruntime==1.4.4
    python prepare-wechat-ocr.py rapidocr_onnxruntime-1.4.4-py3-none-any.whl model.onnx

The output must match ch_PP-OCRv4_rec_winml.onnx under
crates/keepwork-mcp/src/personas/ocr. See LICENSE.txt and NOTICE.txt there.
"""
from hashlib import sha256
from pathlib import Path
import sys
from zipfile import ZipFile

import onnx
from onnx import helper, numpy_helper


def verify(content, expected):
    if sha256(content).hexdigest() != expected:
        raise ValueError("SHA-256 mismatch. Check the pinned wheel and tooling versions.")


def convert(wheel):
    verify(wheel.read_bytes(), "971d7d5f223a7a808662229df1ef69893809d8457d834e6373d3854bc1782cbf")
    with ZipFile(wheel) as archive:
        source = archive.read("rapidocr_onnxruntime/models/ch_PP-OCRv4_rec_infer.onnx")
    verify(source, "48fc40f24f6d2a207a2b1091d3437eb3cc3eb6b676dc3ef9c37384005483683b")
    model = onnx.load_model_from_string(source)
    # The Windows 10 ML runtime uses Clip's pre-opset-11 signature. In this
    # pinned graph its bounds are scalar constants, never learned or dynamic.
    constants = {
        node.output[0]: numpy_helper.to_array(node.attribute[0].t)
        for node in model.graph.node
        if node.op_type == "Constant"
    }
    for node in model.graph.node:
        if node.op_type == "Clip":
            for attr, key in zip(("min", "max"), node.input[1:]):
                node.attribute.append(helper.make_attribute(attr, float(constants[key].item())))
            del node.input[1:]
    needed = {name for node in model.graph.node for name in node.input}
    for node in list(model.graph.node):
        if node.op_type == "Constant" and node.output[0] not in needed:
            model.graph.node.remove(node)
    model.ir_version = 5
    model.opset_import[0].version = 10
    onnx.checker.check_model(model, full_check=True)
    output = model.SerializeToString()
    verify(output, "81f1d266b266b64f31462a62a975f611fa1d1c9332c24344f8e50cfe39cef188")
    return output


if __name__ == "__main__":
    if len(sys.argv) != 3:
        raise SystemExit(__doc__)
    Path(sys.argv[2]).write_bytes(convert(Path(sys.argv[1])))
