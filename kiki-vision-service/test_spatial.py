import hashlib
import socket
import threading
import unittest

import numpy as np

from spatial import ENTRY, FRAME, Objects, Session, disparity
from worker import serve


def fixture(seq=1):
    a = np.random.default_rng(42).integers(256, size=(384, 640), dtype=np.uint8)
    b = np.zeros_like(a)
    b[:, :-20] = a[:, 20:]
    lens = [0, 0, 0, 0, 0, 1, 400, 400, 320, 192]
    return (
        FRAME.pack(b"KSF1", 1, seq, 9000, 1000, -0.032, *lens, 0.032, *lens)
        + a.tobytes()
        + b.tobytes()
    )


def detect(image):
    return [
        {"coco_index": c, "confidence": 0.91, "xyxy": [x, 110, x + 80, 200]}
        for c, x in [(41, 180), (15, 410)]
    ]


class TestStereo(unittest.TestCase):
    def test_mac_fixture(self):
        payload = fixture()[120:]
        self.assertEqual(
            hashlib.sha256(payload).hexdigest(),
            "98de6915ccd1643304ea6340cc5a9ed074d78f5ddff16966a693cbaf0726acd8",
        )
        self.assertAlmostEqual(
            float(
                np.median(
                    disparity(*np.frombuffer(payload, np.uint8).reshape(2, 384, 640))[
                        :, 100:500
                    ]
                )
            ),
            20,
            delta=0.2,
        )

    def test_identity_and_loss(self):
        state = Session(detect)
        data = state.process(fixture())
        self.assertEqual(len(data), 288)
        self.assertEqual(data[24], 2)
        self.assertAlmostEqual(ENTRY.unpack_from(data, 32)[4], -1.28, places=2)
        state.detect = lambda _: []
        self.assertEqual(state.process(fixture(2))[24], 0)
        state.detect = detect
        self.assertEqual(state.process(fixture(3))[32:], data[32:])
        with self.assertRaises(ValueError):
            state.process(fixture(3))
        with self.assertRaises(ValueError):
            state.process(fixture(4)[:-1])

    def test_wide_sequence(self):
        response = Session(detect).process(fixture(1 << 29))
        self.assertEqual(len(response), 288)
        self.assertNotEqual(ENTRY.unpack_from(response, 32)[0], 0)

    def test_reset_forgets_identity(self):
        state = Session(detect)
        state.process(fixture())
        self.assertEqual(len(state.objects.tracks), 2)
        packet = bytearray(fixture())
        packet[4:8] = (2).to_bytes(4, "little")
        state.detect = lambda image: detect(image)[1:]
        self.assertEqual(ENTRY.unpack_from(state.process(packet), 32)[0], 1)
        self.assertEqual(len(state.objects.tracks), 1)

    def test_loopback(self):
        with socket.socket() as server:
            server.bind(("127.0.0.1", 0))
            server.listen(1)
            with (
                socket.create_connection(server.getsockname(), timeout=3) as client,
                server.accept()[0] as conn,
            ):
                thread = threading.Thread(target=serve, args=(conn, detect))
                thread.start()
                client.sendall(fixture())
                client.shutdown(socket.SHUT_WR)
                with client.makefile("rb") as f:
                    self.assertEqual(f.read(288)[24], 2)
                thread.join(2)
                self.assertFalse(thread.is_alive())

    def test_nearby_distinct_objects_remain_visible(self):
        state = Objects()
        first = (41, np.zeros(3), np.array([1.0, 0.0]), 0.9, 0.1, 12)
        second = (41, np.array([0.1, 0, 0]), np.array([0.0, 1.0]), 0.9, 0.1, 12)
        state.observe(1, [first])
        for t in (2, 3):
            self.assertEqual([o[0] for o in state.observe(t, [first, second])], [1, 2])

    def test_full_history_retains_current_matches_even_when_seen_last(self):
        state = Objects()

        def obs(x):
            return (41, np.array([x, 0, 0]), np.ones(1), 0.9, 0.1, 12)

        for frame in range(8):
            state.observe(frame, [obs(frame * 8 + i) for i in range(8)])
        current = state.observe(8, [obs(64), obs(0)])
        self.assertEqual([o[0] for o in current], [65, 1])
        self.assertEqual(len(state.tracks), 64)
        self.assertNotIn(2, state.tracks)
        self.assertIn(65, state.tracks)

    def test_ambiguity_motion_and_expiry(self):
        state = Objects()

        def obs(x):
            return (41, np.array([x, 0.0, -1.0]), np.ones(1), 0.9, 0.1, 12)

        state.observe(1, [obs(0)])
        self.assertEqual(state.observe(2, [obs(0.01), obs(0.02)]), [])
        self.assertNotEqual(state.observe(3, [obs(0.5)])[0][0], 1)
        self.assertNotEqual(state.observe(31000, [obs(0)])[0][0], 1)
