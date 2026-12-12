"""Run with an explicitly supplied local model. No remote endpoints."""

import argparse
import secrets
import socket
import struct
import subprocess
import sys
from pathlib import Path
from time import perf_counter

from test_spatial import fixture


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("model", type=Path)
    parser.add_argument("--provider", default="CPUExecutionProvider")
    args = parser.parse_args()
    with socket.socket() as server:
        server.bind(("127.0.0.1", 0))
        server.settimeout(30)
        server.listen(1)
        nonce = secrets.token_hex(16)
        start = perf_counter()
        child = subprocess.Popen(
            [
                sys.executable,
                str(Path(__file__).with_name("worker.py")),
                str(args.model),
                "--provider",
                args.provider,
            ],
            stdin=subprocess.PIPE,
        )
        try:
            with child.stdin as stdin:
                stdin.write(f"{server.getsockname()[1]} {nonce}\n".encode())
            with server.accept()[0] as conn, conn.makefile("rb") as f:
                conn.settimeout(6)
                if f.read(32) != nonce.encode():
                    raise ValueError("invalid worker")
                print("startup_ms", round(1000 * (perf_counter() - start), 2))
                for seq in range(1, 4):
                    pair = fixture(seq)
                    before = perf_counter()
                    conn.sendall(pair)
                    response = f.read(288)
                    if len(response) != 288 or struct.unpack_from(
                        "<4sIQQ", response
                    ) != (b"KSA1", 1, seq, 1000):
                        raise ValueError("invalid reply")
                    print("roundtrip_ms", round(1000 * (perf_counter() - before), 2))
            if child.wait(timeout=5) != 0:
                raise RuntimeError("worker failed")
        finally:
            if child.poll() is None:
                child.kill()
                child.wait()


if __name__ == "__main__":
    main()
