#!/usr/bin/env python3
"""Verify the published source and, optionally, a release executable."""

import argparse
import hashlib
import json
from pathlib import Path


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, help="Built or downloaded vault_nft.so")
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[1]
    release = json.loads((root / "programs/vault-nft/release.json").read_text())
    sources = release["sourceSha256"]
    if not sources:
        raise ValueError("Release manifest contains no source hashes")
    for name, expected in sources.items():
        path = (root / name).resolve()
        if not path.is_relative_to(root):
            raise ValueError("Release source path is outside the repository")
        if hashlib.sha256(path.read_bytes()).hexdigest() != expected:
            raise ValueError(f"Source checksum mismatch: {name}")
    print(f"Verified {len(sources)} release source checksums.")
    if args.binary:
        binary = args.binary.read_bytes()
        expected = release["artifact"]
        if len(binary) != expected["bytes"]:
            raise ValueError("Executable size does not match release.json")
        if hashlib.sha256(binary).hexdigest() != expected["sha256"]:
            raise ValueError("Executable checksum does not match release.json")
        print("Verified release executable size and SHA-256.")


if __name__ == "__main__":
    main()
