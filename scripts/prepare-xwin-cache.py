"""Prepare cargo-xwin's MSVC sysroot on macOS. Publish only a verified download."""
import fcntl
import hashlib
from pathlib import Path
import subprocess
import sys
import tempfile


URL = "https://github.com/trcrsired/windows-msvc-sysroot/releases/download/2026-01-16/windows-msvc-sysroot.tar.xz"
SHA256 = "ba765d78c02fee46564ec1c4a8d711c828260ece21627721e4d95a0161ae0894"


def has_sdk(directory):
    return any((base / "include/windows.h").is_file() and (base / "lib").is_dir()
               for base in (directory, directory / "windows-msvc-sysroot"))


def prepare(cache):
    cache.mkdir(parents=True, exist_ok=True)
    target = cache / "windows-msvc-sysroot"
    with (cache / "unizip-sysroot.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        if (target / "DONE").is_file() and has_sdk(target):
            print(f"Using cached MSVC sysroot: {target}")
            return
        with tempfile.TemporaryDirectory(dir=cache) as scratch:
            archive = Path(scratch) / "sysroot.tar.xz"
            for source in ("https://gh-proxy.com/" + URL, URL):
                print(f"Downloading MSVC sysroot from {source}", flush=True)
                result = subprocess.run(["curl", "-fL", "--retry", "2", "--connect-timeout", "12",
                                         "--speed-limit", "1024", "--speed-time", "30",
                                         "-o", archive, source])
                if result.returncode == 0:
                    digest = hashlib.sha256()
                    with archive.open("rb") as stream:
                        for block in iter(lambda: stream.read(1024 * 1024), b""):
                            digest.update(block)
                    if digest.hexdigest() == SHA256:
                        break
                    print("MSVC sysroot SHA-256 mismatch", file=sys.stderr)
            else:
                raise SystemExit("Could not download a verified MSVC sysroot.")
            ready = Path(scratch) / "ready"
            ready.mkdir()
            subprocess.run(["tar", "-xJf", archive, "-C", ready], check=True)
            if not has_sdk(ready):
                raise SystemExit("MSVC sysroot is missing headers or libraries.")
            (ready / "DONE").write_text(URL + "\n")
            previous = Path(scratch) / "incomplete"
            if target.exists():
                target.rename(previous)
            try:
                ready.rename(target)
            except OSError:
                if previous.exists():
                    previous.rename(target)
                raise


if __name__ == "__main__":
    prepare(Path(sys.argv[1]))
