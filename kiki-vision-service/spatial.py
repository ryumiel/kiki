"""Stereo frames in OpenXR projection space. One bounded map per worker."""

import struct

import cv2
import numpy as np

FRAME = struct.Struct("<4sIQqQ22f")
ENTRY = struct.Struct("<II6f")
SIZE = FRAME.size + 2 * 640 * 384
F = 400.0
AXES = np.diag([1.0, -1.0, -1.0])
K = np.array([[F, 0, 319.5], [0, F, 191.5], [0, 0, 1.0]])


def camera(p):
    x, y, z, w = p[3:7]
    if (
        not np.all(np.isfinite(p))
        or abs(np.linalg.norm(p[3:7]) - 1) > 0.001
        or min(p[7:9]) < 10
        or max(p[7:9]) > 10000
    ):
        raise ValueError("invalid lens or quaternion")
    a = np.array([[0, -z, y], [z, 0, -x], [-y, x, 0]])
    rot = (np.eye(3) + 2 * w * a + 2 * a @ a) @ AXES
    fx, fy, cx, cy = p[7:]
    return p[:3], rot, np.array([[fx, 0, cx - 0.5], [0, fy, cy - 0.5], [0, 0, 1.0]])


def rectify(pair, eyes):
    (origin, l, kl), (rpos, r, kr) = map(camera, eyes)
    b = rpos - origin
    length = np.linalg.norm(b)
    if (
        not 0.025 < length < 0.12
        or l[:, 0] @ b < 0.95 * length
        or l[:, 2] @ r[:, 2] < 0.94
    ):
        raise ValueError("unsupported stereo rig")
    x = b / length
    y = np.cross(l[:, 2] + r[:, 2], x)
    y /= np.linalg.norm(y)
    basis = np.column_stack((x, y, np.cross(x, y)))
    images = [
        cv2.warpPerspective(im, K @ basis.T @ rot @ np.linalg.inv(lens), (640, 384))
        for im, rot, lens in zip(pair, (l, r), (kl, kr))
    ]
    return *images, origin, basis, length


def disparity(left, right):
    return (
        cv2.StereoSGBM_create(
            0, 64, 5, P1=200, P2=800, disp12MaxDiff=1, uniquenessRatio=6
        )
        .compute(left, right)
        .astype(np.float32)
        / 16
    )


def locate(det, disp, left, origin, basis, baseline):
    x, y, u, v = np.rint(det["xyxy"]).astype(int)
    if min(u - x, v - y) < 24 or x < 1 or y < 1 or u >= 640 or v >= 384:
        return None
    cx, cy = (x + u) / 2, (y + v) / 2
    sub = disp[y:v, x:u]
    yy, xx = np.indices(sub.shape)
    inner = ((xx + x - cx) / (0.38 * (u - x))) ** 2 + (
        (yy + y - cy) / (0.38 * (v - y))
    ) ** 2 < 1
    depths = sub[inner & (sub > 1)]
    if len(depths) < max(30, inner.sum() * 0.55):
        return None
    d = float(np.median(depths))
    mask = (inner & (abs(sub - d) < 1.75)).astype(np.uint8)
    if mask.sum() < 0.65 * inner.sum():
        return None
    patch = left[y:v, x:u]
    corners = cv2.goodFeaturesToTrack(patch, 60, 0.006, 3, mask=mask)
    if corners is None or len(corners) < 5:
        return None
    z = baseline * F / d
    if not 0.25 < z < 6:
        return None
    ray = np.array([(cx - 320) / F, (cy - 192) / F, 1.0])
    point = origin + basis @ (ray * z)
    thumb = cv2.resize(patch, (16, 16), interpolation=cv2.INTER_AREA).astype(float)
    thumb -= thumb.mean()
    norm = np.linalg.norm(thumb)
    if norm < 80:
        return None
    descriptor = thumb / norm
    return (
        det["coco_index"],
        point,
        descriptor,
        float(det["confidence"]),
        float(np.linalg.norm(ray[:2])),
        len(corners),
    )


class Objects:
    def __init__(self):
        self.tracks = {}
        self.next_id = 1

    def observe(self, t, candidates):
        self.tracks = {k: v for k, v in self.tracks.items() if t - v[3] <= 30000}
        proposals = []
        for label, p, desc, confidence, dist, support in candidates:
            matches = [
                i
                for i, (c, q, d, _) in self.tracks.items()
                if c == label and np.linalg.norm(p - q) < 0.16 and (desc * d).sum() > 0.5
            ]
            if len(matches) > 1:
                continue
            proposals.append(
                (
                    matches[0] if matches else None,
                    label,
                    p,
                    desc,
                    confidence,
                    dist,
                    support,
                )
            )
        result = []
        for i, label, p, desc, confidence, dist, support in proposals:
            if i is not None:
                if sum(j == i for j, *_ in proposals) > 1:
                    continue
                p = 0.7 * self.tracks[i][1] + 0.3 * p
            else:
                i = self.next_id
                self.next_id += 1
            self.tracks[i] = (label, p, desc, t)
            result.append((i, label, *p, confidence, dist, support))
        # Finish matching the whole frame before evicting unseen history.
        # At most eight current observations can arrive in one packet.
        if len(self.tracks) > 64:
            visible = {item[0] for item in result}
            unseen = (i for i in self.tracks if i not in visible)
            oldest = sorted(unseen, key=lambda i: self.tracks[i][3])
            for i in oldest[: len(self.tracks) - 64]:
                del self.tracks[i]
        return result


class Session:
    def __init__(self, detect):
        self.detect = detect
        self.epoch = self.seq = self.time = 0
        self.objects = Objects()

    def process(self, packet):
        if len(packet) != SIZE:
            raise ValueError("bad size")
        magic, epoch, seq, display, t, *lens = FRAME.unpack_from(packet)
        if (
            magic != b"KSF1"
            or not epoch
            or not seq
            or not t
            or display <= 0
            or epoch < self.epoch
            or (epoch == self.epoch and seq <= self.seq)
            or t < self.time
        ):
            raise ValueError("invalid or replayed frame")
        if epoch != self.epoch:
            self.objects = Objects()
        self.epoch, self.seq, self.time = epoch, seq, t
        pair = np.frombuffer(packet, np.uint8, offset=FRAME.size).reshape(2, 384, 640)
        left, right, o, basis, baseline = rectify(pair, np.array(lens).reshape(2, 11))
        detections = sorted(
            self.detect(cv2.cvtColor(left, cv2.COLOR_GRAY2BGR)),
            key=lambda d: -d["confidence"],
        )
        candidates = []
        if detections:
            disp = disparity(left, right)
            for d in detections[:8]:
                if d["confidence"] < 0.60:
                    continue
                obs = locate(d, disp, left, o, basis, baseline)
                if obs is not None:
                    candidates.append(obs)
        items = self.objects.observe(t, candidates)
        header = struct.pack("<4sIQQII", b"KSA1", epoch, seq, t, len(items), 0)
        return (header + b"".join(ENTRY.pack(*item) for item in items)).ljust(
            288, b"\0"
        )
