"""Private loopback child owned by Integration."""

import argparse
import socket
import sys
from pathlib import Path

import cv2

from spatial import SIZE, Session


def serve(conn, detect):
    session = Session(detect)
    with conn.makefile("rb") as stream:
        while True:
            frame = stream.read(SIZE)
            if not frame:
                return
            conn.sendall(session.process(frame))


if __name__ == "__main__":
    from detector import Detector

    parser = argparse.ArgumentParser()
    parser.add_argument("model", type=Path)
    parser.add_argument(
        "--provider",
        default="CPUExecutionProvider",
        choices=[
            "CPUExecutionProvider",
            "CUDAExecutionProvider",
            "CoreMLExecutionProvider",
        ],
    )
    args = parser.parse_args()
    port, nonce = sys.stdin.buffer.readline(80).split()
    if len(nonce) != 32:
        raise ValueError("handshake")
    cv2.setNumThreads(1)
    detector = Detector(args.model, args.provider)
    with socket.create_connection(("127.0.0.1", int(port)), timeout=5) as conn:
        conn.settimeout(None)
        conn.sendall(nonce)
        serve(conn, detector)
