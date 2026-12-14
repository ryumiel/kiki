# Kiki Vision Service

Integration starts one Python process on demand. It reads synchronized grayscale
pairs from a local socket and returns current observations. See the
[wire format](../docs/ipc/spatial.md) and [Windows setup](../crates/kiki-spatial/README.md).
There is no public listener, frame recorder or automatic model download.

Worker setup requires #1207. Cross-frame tracking requires #1209.

Use Python 3.11 or 3.12 in an isolated environment. Install requirements.txt and
supply a local copy of the
[OpenCV Zoo YOLOX model](https://huggingface.co/opencv/object_detection_yolox/tree/78c368f74ce73ee28fc7a1be418a598c71b58b52).
The filename is object_detection_yolox_2022nov.onnx. The loader checks the
digest in detector.py. Model weights are excluded from the repository.
Review redistribution terms before packaging them.

~~~sh
python -m pip install -r requirements.txt
python -m unittest -v
python smoke.py /absolute/path/object_detection_yolox_2022nov.onnx
~~~

The default provider is CPUExecutionProvider. On Apple Silicon, repeat smoke.py
with `--provider CoreMLExecutionProvider` when available. For CUDA use a
compatible GPU build of ONNX Runtime in a separate environment. An unavailable
explicit provider fails startup. CPU can handle unsupported operators for an
available accelerator.

The common fixture uses seed 42 and a 20-pixel horizontal shift. The unit test
injects detections while the smoke test runs real weights on synthetic texture.
No particular detection is expected from noise.

## Limits

Each pair is rectified using the supplied transforms. StereoSGBM estimates
depth inside detected objects. The worker checks disparity consistency and
texture, then associates up to eight observations using class, position and
appearance. Up to 64 in-memory tracks can match again within 30 seconds. Expired
patches are discarded on the next valid frame or at process exit. A new space clears tracks. Fast motion
may create a new ID. Ambiguous matches are suppressed. This is a bounded
object map without global loop closure or a persistent landmark database.
