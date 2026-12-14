"""ONNX Runtime backend for the OpenCV Zoo YOLOX model."""

import hashlib

import cv2
import numpy as np
import onnxruntime as ort

digest = "c5c2d13e59ae883e6af3b45daea64af4833a4951c92d116ec270d9ddbe998063"


def check(data):
    if hashlib.sha256(data).hexdigest() != digest:
        raise ValueError("Model digest mismatch")


class Detector:
    def __init__(self, path, provider="CPUExecutionProvider"):
        check(path.read_bytes())
        if provider not in ort.get_available_providers():
            raise RuntimeError(
                f"{provider} unavailable: {ort.get_available_providers()}"
            )
        opt = ort.SessionOptions()
        opt.intra_op_num_threads = 4
        providers = [provider]
        if provider != "CPUExecutionProvider":
            providers.append("CPUExecutionProvider")
        self.session = ort.InferenceSession(str(path), opt, providers=providers)
        if self.session.get_providers()[0] != provider:
            raise RuntimeError(
                f"{provider} failed to initialize: {self.session.get_providers()}"
            )
        self.session.disable_fallback()
        self.input = self.session.get_inputs()[0].name
        self.cells = np.concatenate(
            [
                np.array([(x, y, s) for y in range(640 // s) for x in range(640 // s)])
                for s in (8, 16, 32)
            ]
        )

    def __call__(self, bgr):
        h, w = bgr.shape[:2]
        scale = 640 / max(h, w)
        nh, nw = round(h * scale), round(w * scale)
        canvas = np.full((640, 640, 3), 114, np.float32)
        canvas[:nh, :nw] = cv2.resize(bgr, (nw, nh))[:, :, ::-1]
        batch = np.ascontiguousarray(canvas.transpose(2, 0, 1)[None])
        raw = self.session.run(None, {self.input: batch})[0][0]
        assert raw.shape == (8400, 85)
        labels = raw[:, 5:].argmax(axis=1)
        conf = raw[:, 4] * raw[:, 5:].max(axis=1)
        out = []
        for label in np.unique(labels[conf >= 0.4]):
            ids = np.flatnonzero((labels == label) & (conf >= 0.4))
            g = self.cells[ids]
            centers = (raw[ids, :2] + g[:, :2]) * g[:, 2:]
            dims = np.exp(raw[ids, 2:4]) * g[:, 2:]
            bounds = np.column_stack([centers - dims / 2, dims])
            for idx in cv2.dnn.NMSBoxes(bounds.tolist(), conf[ids].tolist(), 0.4, 0.5):
                x, y, bw, bh = bounds[idx]
                box = np.clip([x, y, x + bw, y + bh], 0, [nw, nh, nw, nh]) * [
                    w / nw,
                    h / nh,
                    w / nw,
                    h / nh,
                ]
                if np.any(box[2:] <= box[:2]):
                    continue
                out.append(
                    {
                        "coco_index": int(label),
                        "confidence": float(conf[ids[idx]]),
                        "xyxy": box.tolist(),
                        "xy": ((box[:2] + box[2:]) / 2).tolist(),
                    }
                )
        return out
