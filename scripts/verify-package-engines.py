"""Check the architecture, build markers, and engine bytes inside a local installer."""
from pathlib import Path
import hashlib
import os
import shutil
import struct
import subprocess
import sys


def assert_engine(data, filename, platform):
    if platform.startswith("windows-"):
        machine = {"windows-x64": 0x8664, "windows-arm64": 0xAA64}[platform]
        offset = struct.unpack_from("<I", data, 0x3c)[0]
        expected = data.startswith(b"MZ") and data[offset:offset + 6] == struct.pack("<4sH", b"PE\0\0", machine)
    else:
        cpu = {"macos-arm64": 0x0100000C, "macos-x86_64": 0x01000007}[platform]
        expected = struct.unpack_from("<II", data) == (0xfeedfacf, cpu)
    if not expected:
        raise SystemExit(f"Invalid {platform} engine: {filename}")

    marker = b"libarchive 3.8.11 unizip-policy/1" if "archive" in filename else b"unizip7/26.06"
    if marker not in data:
        raise SystemExit(f"Missing pinned version or security patch marker: {filename}")


def main():
    platform, artifact, expected = sys.argv[1:]
    package = Path(artifact)
    reference = Path(expected)
    tool = shutil.which("7zz") or shutil.which("7z")
    if not tool and os.name == "nt":
        installed = Path(os.environ.get("ProgramFiles", "C:/Program Files")) / "7-Zip/7z.exe"
        if installed.is_file():
            tool = str(installed)
    if not package.is_dir() and not tool:
        raise SystemExit("Install 7-Zip to verify the engines inside the release package.")

    libraries = ("archive.dll", "unizip7.dll") if platform.startswith("windows-") else (
        "libarchive.dylib", "unizip7.dylib")
    for filename in libraries:
        original = (reference / filename).read_bytes()
        assert_engine(original, filename, platform)
        if package.is_dir():
            actual = (package / filename).read_bytes()
        else:
            member = filename if platform.startswith("windows-") else (
                f"UniZip/UniZip.app/Contents/Resources/{filename}")
            actual = subprocess.check_output([tool, "x", "-so", str(package), member], timeout=60)
        if actual != original:
            raise SystemExit(f"Packaged engine differs from verified build: {filename}")
        print(f"{filename}  {hashlib.sha256(actual).hexdigest()}")

    if platform.startswith("windows-"):
        components = [reference / "UniZipExplorer.dll", reference / "explorer/UniZip.Explorer.msix"]
        certificate = reference / "explorer/UniZip.Explorer.cer"
        if certificate.is_file():
            components.append(certificate)
        for component in components:
            filename = component.name
            original = component.read_bytes()
            actual = (package / filename).read_bytes() if package.is_dir() else subprocess.check_output(
                [tool, "x", "-so", str(package), filename], timeout=60)
            if not original or original != actual:
                raise SystemExit(f"Packaged Explorer component differs from build: {filename}")


if __name__ == "__main__":
    main()
