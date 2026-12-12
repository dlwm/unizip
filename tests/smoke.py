"""Exercise the installed UniZip binary and its worker process."""
import binascii
from concurrent.futures import ThreadPoolExecutor
import gzip
import hashlib
import io
import json
import os
from pathlib import Path
import random
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unicodedata
import zipfile
from zipfile import ZipFile, ZIP_DEFLATED

BINARY = Path(sys.argv[1]).resolve()
ROOT = Path(__file__).resolve().parent.parent
CONTENTS = b"UniZip archive round trip\n" * 100


def cli(*args, password=None, error=None):
    process = subprocess.run(
        [str(BINARY), "--cli", *(str(x) for x in args)],
        input=(password + "\n").encode() if password else b"",
        capture_output=True, check=False, timeout=30,
    )
    if error:
        assert process.returncode != 0, process.stdout
        data = json.loads(process.stderr)
        assert data["code"] == error, data
        return data
    assert process.returncode == 0, process.stderr.decode(errors="replace")
    return json.loads(process.stdout)


def invoke(request, passwords=(), error=None, expected_input=None):
    process = subprocess.run(
        [str(BINARY), "--cli", "request"],
        input=json.dumps({"request": request, "passwords": passwords, "expected_input": expected_input}).encode(),
        capture_output=True, check=False, timeout=30,
    )
    if error:
        assert process.returncode != 0, process.stdout
        data = json.loads(process.stderr)
        assert data["code"] == error, data
        return data
    assert process.returncode == 0, process.stderr.decode(errors="replace")
    return json.loads(process.stdout)


def assert_source_mark(path):
    if sys.platform == "darwin":
        assert subprocess.check_output(["/usr/bin/xattr", "-p", "com.apple.quarantine", path])
    elif sys.platform == "win32":
        assert b"ZoneId=3" in Path(str(path) + ":Zone.Identifier").read_bytes()


def test_source_delivery(base):
    project = base / "demo-project"
    keep = ["src/main.rs", ".gitignore", "docs/target", "node_modules_notes/readme"]
    omit = [".git/objects/pack/blob", "app/node_modules/pkg/index.js", "target/debug/demo"]
    for name in keep + omit:
        path = project / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(name, encoding="utf-8")
    request = {"mode": "create", "sources": [str(project)], "parent": str(base),
               "format": "zip", "level": 5}

    def members(result):
        with ZipFile(result["path"]) as archive:
            assert archive.testzip() is None
            return {item.filename for item in archive.infolist() if not item.is_dir()}

    assert members(invoke(dict(request, name="delivery.zip", source_delivery=True))) == {
        "demo-project/" + name for name in keep
    }
    assert members(invoke(dict(request, name="full.zip"))) == {
        "demo-project/" + name for name in keep + omit
    }
    assert members(invoke(dict(request, name="explicit.zip", source_delivery=True,
                               sources=[str(project / "target")]))) == {"target/debug/demo"}
    if os.name != "nt":
        (project / "target" / "link").symlink_to(project / "src")
        assert invoke(dict(request, name="pruned.zip", source_delivery=True))["files"] == len(keep)
        assert members(invoke(dict(request, name="full-with-link.zip"))) == {
            "demo-project/" + name for name in keep + omit
        }


def test_skip_special_sources(base):
    source = base / "source-links"
    source.mkdir()
    (source / "keep.txt").write_bytes(CONTENTS)
    (source / "empty").mkdir()
    outside = base / "outside-source"
    outside.mkdir()
    (outside / "secret.txt").write_text("outside selection")
    if os.name == "nt":
        # Windows can create a directory junction without developer mode.
        junction = source / "directory-junction"
        subprocess.run(["cmd.exe", "/c", "mklink", "/J", str(junction), str(outside)],
                       capture_output=True, check=True)
        special = [junction]
        equivalent = [str(junction) + os.sep]
    else:
        special = [source / name for name in ("codex-sessions", "missing", "loop", "pipe", "bad\\link")]
        special[0].symlink_to(outside / "secret.txt")
        special[1].symlink_to(source / "missing-target")
        special[2].symlink_to(source, target_is_directory=True)
        os.mkfifo(special[3])
        special[4].symlink_to(outside / "secret.txt")
        equivalent = [str(special[2]) + "/.", str(special[2]) + "/"]
    request = {"mode": "create", "parent": str(base), "format": "zip", "level": 5,
               "sources": [str(source), *(str(path) for path in special), *equivalent]}
    try:
        result = invoke(dict(request, name="links.zip"))
        assert result["files"] == 1, result
        with ZipFile(result["path"]) as archive:
            assert archive.namelist() == ["source-links/", "source-links/empty/", "source-links/keep.txt"]
            assert archive.read("source-links/keep.txt") == CONTENTS

        encrypted = invoke(dict(request, name="links.7z", format="seven_zip", encrypt_names=True),
                           ["fixture-password"])
        assert cli("test", encrypted["path"], password="fixture-password")["files"] == 1
        split = invoke(dict(request, name="links-split.zip", volume_mib=1))
        assert cli("test", split["first_volume"])["files"] == 1

        original = base / "original-links.zip"
        with ZipFile(original, "w") as archive:
            archive.writestr("original.txt", CONTENTS)
        stamp = cli("list", original)["listing"]["editable_zip"]
        revision = {"mode": "revise", "source": str(original), "encoding": "auto", "parent": str(base),
                    "name": "revised-links.zip", "stamp": stamp,
                    "edit": {"operation": "add", "sources": request["sources"], "directory": ""}}
        revised = invoke(revision)
        with ZipFile(revised["path"]) as archive:
            assert sorted(archive.namelist()) == ["original.txt", "source-links/", "source-links/empty/",
                                                 "source-links/keep.txt"]

        only_special = [*(str(path) for path in special), *equivalent]
        invoke(dict(request, name="only-links.zip", sources=only_special), error="options")
        invoke(dict(revision, name="only-links-revision.zip",
                    edit=dict(revision["edit"], sources=only_special)), error="options")
        assert not (base / "only-links.zip").exists()
        assert not (base / "only-links-revision.zip").exists()
        assert not list(base.glob(".unizip-*"))
    finally:
        if os.name == "nt":
            junction.rmdir()


def test_source_snapshot(base):
    original = base / "snapshot.zip"
    replacement = base / "replacement.zip"
    for path in [original, replacement]:
        with ZipFile(path, "w") as archive:
            archive.writestr("notes.txt", CONTENTS)
    now = original.stat()
    os.utime(replacement, ns=(now.st_atime_ns, now.st_mtime_ns))
    snapshot = cli("list", original)["listing"]["input_identity"]
    request = {"mode": "test", "source": str(original), "encoding": "auto"}
    assert invoke(request, expected_input=snapshot)["files"] == 1
    os.replace(replacement, original)
    invoke(request, expected_input=snapshot, error="changed")
    assert invoke(request)["files"] == 1

    with original.open("ab") as output:
        output.write(b"independent trailing data")
    assert cli("test", original)["files"] == 1
    assert cli("list", original)["listing"]["archive_bytes"] == original.stat().st_size


def archive_preview(archive, filename, passwords=(), error=None):
    listing = invoke({"mode": "list", "source": str(archive), "encoding": "auto"}, passwords)["listing"]
    entry = next(e for e in listing["entries"] if e["path"] == filename)
    return invoke({"mode": "preview", "source": str(archive), "encoding": "auto", "entry": entry},
                  passwords, error)


def test_revision(base, input_file):
    archive = base / "workspace.zip"
    legacy_comment = b"Original comment: \x82"
    with ZipFile(archive, "w", compression=ZIP_DEFLATED) as output:
        output.writestr("project/report.txt", CONTENTS)
        output.writestr("project/discard.txt", b"discard")
        output.writestr("unrelated.txt", b"keep")
        output.writestr("empty/", b"")
        output.comment = legacy_comment
    original = archive.read_bytes()
    listing = cli("list", archive)["listing"]
    assert listing["editable_zip"]
    entries = {entry["path"]: entry for entry in listing["entries"]}
    base_request = {
        "mode": "revise", "source": str(archive), "encoding": "auto",
        "parent": str(base), "stamp": listing["editable_zip"],
    }

    def revise(name, edit, error=None):
        return invoke(dict(base_request, name=name, edit=edit), error=error)

    added = revise("added.zip", {"operation": "add", "sources": [str(input_file)], "directory": "project"})
    with ZipFile(added["path"]) as result:
        assert result.comment == legacy_comment
        assert result.read("project/资料.txt") == input_file.read_bytes()
        assert result.read("unrelated.txt") == b"keep"
        assert result.testzip() is None

    renamed = revise("renamed.zip", {"operation": "rename", "entry": entries["project/report.txt"], "name": "更新.txt"})
    with ZipFile(renamed["path"]) as result:
        assert result.comment == legacy_comment
        assert result.read("project/更新.txt") == CONTENTS
        assert "project/report.txt" not in result.namelist()
        assert "empty/" in result.namelist()

    removed = revise("removed.zip", {"operation": "remove", "entries": [entries["project/discard.txt"]]})
    with ZipFile(removed["path"]) as result:
        assert result.comment == legacy_comment
        assert set(result.namelist()) == {"project/report.txt", "unrelated.txt", "empty/"}
    empty = revise("empty.zip", {"operation": "remove", "entries": list(entries.values())})
    with ZipFile(empty["path"]) as result:
        assert result.comment == legacy_comment
        assert not result.namelist()
    assert not cli("list", empty["path"])["listing"]["entries"]

    revise("collision-edit.zip", {"operation": "rename", "entry": entries["project/report.txt"], "name": "DISCARD.txt"},
           "collision")
    assert not (base / "collision-edit.zip").exists()
    revise("workspace.zip", {"operation": "remove", "entries": [entries["project/discard.txt"]]}, "exists")
    assert archive.read_bytes() == original
    archive.write_bytes(original + b"changed")
    revise("stale-edit.zip", {"operation": "remove", "entries": [entries["project/discard.txt"]]}, "changed")
    assert not (base / "stale-edit.zip").exists()


def test_zip_folder_edits(folder):
    folder.mkdir()
    source = folder / "original.zip"
    comment = b"folder edit fixture"
    with ZipFile(source, "w", compression=ZIP_DEFLATED) as output:
        output.writestr("tree/sub/资料.txt", CONTENTS)
        output.writestr("tree/empty/", b"")
        output.writestr("tree-extra/other.txt", b"unrelated")
        output.writestr("目的地/marker.txt", b"destination")
        output.writestr("空目录/", b"")
        output.comment = comment
    original = source.read_bytes()
    listing = cli("list", source)["listing"]
    entries = {entry["path"]: entry for entry in listing["entries"]}
    selected = entries["tree/sub/资料.txt"]
    request = {
        "mode": "revise", "source": str(source), "encoding": "auto",
        "stamp": listing["editable_zip"], "parent": str(folder),
    }

    def edit(output_name, operation, error=None, **options):
        return invoke(dict(request, name=output_name, edit={"operation": operation, **options}), error=error)

    renamed = edit("rename.zip", "rename_folder", directory="tree", name="已改名")
    with ZipFile(renamed["path"]) as output:
        assert output.comment == comment
        assert output.read("已改名/sub/资料.txt") == CONTENTS
        assert "已改名/empty/" in output.namelist()
        assert output.read("tree-extra/other.txt") == b"unrelated"
        assert not any(name.startswith("tree/") for name in output.namelist())
    renamed_empty = edit("rename-empty.zip", "rename_folder", directory="空目录", name="仍为空")
    with ZipFile(renamed_empty["path"]) as output:
        assert "仍为空/" in output.namelist()
        assert "空目录/" not in output.namelist()
    moved = edit("move.zip", "move", target={"kind": "directory", "path": "tree"}, directory="目的地")
    with ZipFile(moved["path"]) as output:
        assert output.read("目的地/tree/sub/资料.txt") == CONTENTS
        assert output.read("目的地/marker.txt") == b"destination"
        assert output.comment == comment and output.testzip() is None
    file_move = edit("move-file.zip", "move", target={"kind": "file", "entry": selected}, directory="")
    with ZipFile(file_move["path"]) as output:
        assert output.read("资料.txt") == CONTENTS
        assert selected["path"] not in output.namelist()
    created = edit("mkdir.zip", "create_folder", directory="目的地", name="新建空目录")
    with ZipFile(created["path"]) as output:
        assert output.getinfo("目的地/新建空目录/").is_dir()
        assert output.comment == comment

    local = folder / "replacement.bin"
    local.write_bytes(b"new data")
    replaced = edit("replace.zip", "replace", entry=selected, source=str(local))
    with ZipFile(replaced["path"]) as output:
        assert output.read(selected["path"]) == b"new data"
        assert "replacement.bin" not in output.namelist()
        assert output.read("tree-extra/other.txt") == b"unrelated"
        assert output.comment == comment

    edit("blocked.zip", "rename_folder", directory="tree", name="tree-extra", error="collision")
    edit("blocked.zip", "rename_folder", directory="missing", name="rename", error="changed")
    edit("blocked.zip", "create_folder", directory="", name="tree", error="collision")
    edit("blocked.zip", "create_folder", directory="", name="TREE", error="collision")
    edit("blocked.zip", "create_folder", directory="", name="bad/name", error="unsafe_path")
    for target in ("tree", "tree/sub", "does-not-exist"):
        edit("blocked.zip", "move", target={"kind": "directory", "path": "tree"},
             directory=target, error="options")
    edit("blocked.zip", "replace", entry=dict(selected, path="wrong.txt"), source=str(local), error="changed")
    edit("blocked.zip", "replace", entry=selected, source=str(folder), error="options")
    assert not (folder / "blocked.zip").exists()
    assert source.read_bytes() == original
    assert not list(folder.glob(".unizip-*"))


def test_zip_comment_workflows(base, item):
    create = {
        "mode": "create", "format": "zip", "level": 5, "name": "with-note.zip",
        "parent": str(base), "sources": [str(item)], "zip_comment": "初始注释\n第二行",
    }
    original = Path(invoke(create)["path"])
    with ZipFile(original) as archive:
        assert archive.comment == create["zip_comment"].encode()
        assert archive.read(item.name) == item.read_bytes()
    at_limit = "中" * 21845
    largest = Path(invoke(dict(create, name="maximum-note.zip", zip_comment=at_limit))["path"])
    assert invoke({"mode": "inspect", "source": str(largest), "comment": True})["zip_comment"] == at_limit
    invoke(dict(create, name="oversize.zip", zip_comment="中" * 21846), error="options")
    invoke(dict(create, name="non-zip.tar", format="tar"), error="options")
    split = invoke(dict(create, name="noted-split.zip", volume_mib=1))
    with ZipFile(split["first_volume"]) as archive:
        assert archive.comment == create["zip_comment"].encode()

    protected = Path(invoke(dict(create, name="noted-secret.zip"), ["sample-password"])["path"])
    with ZipFile(protected) as archive:
        assert archive.comment == create["zip_comment"].encode()
    zip64 = base / "comment-zip64.zip"
    limit = zipfile.ZIP64_LIMIT
    try:
        zipfile.ZIP64_LIMIT = 1
        with ZipFile(zip64, "w") as output:
            output.writestr("zip64.txt", b"ZIP64 fixture")
    finally:
        zipfile.ZIP64_LIMIT = limit
    assert b"PK\x06\x06" in zip64.read_bytes()

    for source in (original, protected, zip64):
        initial = source.read_bytes()
        properties = invoke({"mode": "inspect", "source": str(source), "comment": True})
        assert properties["can_edit_comment"]
        request = {
            "mode": "rewrite_comment", "source": str(source), "stamp": properties["stamp"],
            "parent": str(base), "name": "rewritten-" + source.name, "comment": "更新后的注释",
        }
        revised = Path(invoke(request)["path"])
        updated = revised.read_bytes()
        footer = initial.rindex(b"PK\x05\x06")
        assert updated[:footer + 20] == initial[:footer + 20]
        assert updated[footer + 22:] == request["comment"].encode()
        assert source.read_bytes() == initial
        invoke(request, error="exists")
        if source == protected:
            assert cli("test", revised, password="sample-password")["files"] == 1
        else:
            assert cli("test", revised)["files"] == 1
    properties = invoke({"mode": "inspect", "source": str(original), "comment": True})
    remove = {
        "mode": "rewrite_comment", "source": str(original), "stamp": properties["stamp"],
        "parent": str(base), "name": "without-note.zip", "comment": "",
    }
    with ZipFile(invoke(remove)["path"]) as archive:
        assert archive.comment == b""
        assert archive.testzip() is None
    stat = original.stat()
    replacement = base / "replacement-note.zip"
    replacement.write_bytes(original.read_bytes())
    os.utime(replacement, ns=(stat.st_atime_ns, stat.st_mtime_ns))
    replacement.replace(original)
    invoke(dict(remove, name="stale-comment.zip"), error="changed")
    assert not (base / "oversize.zip").exists()
    assert not (base / "non-zip.tar").exists()
    assert not (base / "stale-comment.zip").exists()
    assert not list(base.glob(".unizip-*"))


def test_encrypted_creation(folder, base):
    source = folder / "7z-source"
    source.mkdir()
    (source / "资料🗂.txt").write_bytes(CONTENTS)
    (source / "空目录").mkdir()
    (source / "空文件.txt").touch()
    request = {
        "mode": "create", "format": "seven_zip", "sources": [str(source)],
        "parent": str(base), "level": 5,
    }
    password = "demo-7zip-interop"
    extra = bytes(range(256)) * 8192
    (source / "流式样本.bin").write_bytes(extra)
    seven = shutil.which("7zz") or shutil.which("7z")
    for hide_names in (False, True):
        name = f"unizip-encrypted-{int(hide_names)}.7z"
        archive = base / name
        summary = invoke(dict(request, name=name, encrypt_names=hide_names), [password])
        expected_size = len(CONTENTS) + len(extra)
        assert summary["files"] == 3 and summary["bytes"] == expected_size
        if hide_names:
            cli("list", archive, error="password")
        else:
            public = cli("list", archive)["listing"]
            assert any(entry["encrypted"] for entry in public["entries"])
        cli("test", archive, password="wrong-password", error="password")
        assert cli("test", archive, password=password)["bytes"] == expected_size
        check = {"mode": "test", "source": str(archive), "encoding": "auto"}
        assert invoke(check, ["wrong-password", password])["bytes"] == expected_size
        entries = cli("list", archive, password=password)["listing"]["entries"]
        entry = next(item for item in entries if item["path"].endswith("资料🗂.txt"))
        selected = invoke(dict(check, selection=[entry]), [password])
        assert (selected["files"], selected["bytes"], selected["path"]) == (1, len(CONTENTS), None)
        if seven:
            method = subprocess.run([seven, "l", "-slt", "-p" + password, archive],
                                    capture_output=True, check=True, timeout=30).stdout
            assert b"7zAES" in method
            target = folder / ("external-" + str(int(hide_names)))
            subprocess.run([seven, "x", "-bd", "-y", "-p" + password, "-o" + str(target), archive],
                           capture_output=True, check=True, timeout=30)
            assert (target / source.name / "资料🗂.txt").read_bytes() == CONTENTS
            assert (target / source.name / "流式样本.bin").read_bytes() == extra
            assert (target / source.name / "空目录").is_dir()
            assert (target / source.name / "空文件.txt").stat().st_size == 0

    invoke(dict(request, name="no-password.7z", encrypt_names=True), error="options")
    assert not (base / "no-password.7z").exists()
    invoke(dict(request, name="names-hidden.7z", encrypt_names=True, level=9,
                sources=[str(source / "空目录")]), ["密码测试🔐"])
    cli("list", base / "names-hidden.7z", error="password")
    entries = cli("list", base / "names-hidden.7z", password="密码测试🔐")["listing"]["entries"]
    assert entries[0]["path"] == "空目录"


def uu_fixture(fixture, folder):
    source = ROOT / ".engine/source/libarchive/test" / f"{fixture}.uu"
    lines = source.read_bytes().splitlines()
    target = folder / fixture
    target.write_bytes(b"".join(binascii.a2b_uu(line) for line in lines[1:] if line not in {b"", b"end", b"`"}))
    return target


def test_content_detection(base):
    for original, disguise in [
        ("x.zip", "plain.mp4"),
        ("x.7z", "seven.mov"),
        ("x.tar", "tar.7z"),
        ("x.tar.gz", "compressed"),
    ]:
        archive = base / disguise
        shutil.copyfile(base / original, archive)
        listing = cli("list", archive)["listing"]
        assert any(entry["path"] == "项目/资料.txt" for entry in listing["entries"]), listing
        assert "embedded_zip" not in listing
        cli("extract", archive, base, "opened-" + original)
        assert (base / ("opened-" + original) / "项目/资料.txt").read_bytes() == CONTENTS

    # A video-style prefix and enough trailing data to cross the scan-block boundary.
    prefix = b"\x00\x00\x00\x18ftypisom\x00\x00\x02\x00isommp42"
    comment = b"long archive comment " * 1200
    tail = b"T" * (1024 * 1024 + 2 - 22 - len(comment))
    cases = [
        ("inside.mp4", prefix, tail, False, False),
        ("inside64.mkv", prefix, b"trailing data", True, False),
        ("setup.exe", b"MZ" + b"\0" * 512, b"trailing data", False, True),
    ]
    for filename, prefix, tail, zip64, absolute in cases:
        archive = base / filename
        data = io.BytesIO(prefix if absolute else b"")
        data.seek(0, io.SEEK_END)
        previous = zipfile.ZIP64_LIMIT
        try:
            if zip64:
                zipfile.ZIP64_LIMIT = 1
            with ZipFile(data, "w", compression=ZIP_DEFLATED) as output:
                output.writestr("文本.txt", CONTENTS)
                output.comment = comment if filename == "inside.mp4" else b""
        finally:
            zipfile.ZIP64_LIMIT = previous
        original = (b"" if absolute else prefix) + data.getvalue() + tail
        archive.write_bytes(original)
        listing = cli("list", archive)["listing"]
        assert listing["embedded_zip"] == {
            "offset": 0 if absolute else len(prefix),
            "end": len(original) - len(tail),
            "zip64": zip64,
            "standalone": not absolute,
        }, listing
        assert not listing["editable_zip"]
        assert listing["entries"][0]["path"] == "文本.txt"
        assert archive_preview(archive, "文本.txt")["text"] == CONTENTS.decode()
        assert cli("test", archive)["bytes"] == len(CONTENTS)
        cli("extract", archive, base, "opened-" + filename)
        assert (base / ("opened-" + filename) / "文本.txt").read_bytes() == CONTENTS
        destination = "saved-" + filename + ".zip"
        save = {
            "mode": "save_embedded", "source": str(archive), "embedded": listing["embedded_target"],
            "parent": str(base), "name": destination,
        }
        if absolute:
            invoke(save, error="options")
            assert not (base / destination).exists()
        else:
            saved = invoke(save)
            assert saved["bytes"] == len(data.getvalue())
            assert Path(saved["path"]).read_bytes() == data.getvalue()
            assert cli("test", base / destination)["bytes"] == len(CONTENTS)
            invoke(save, error="exists")
        assert archive.read_bytes() == original

    outer = base / "outer.zip"
    stored = (base / "x.zip").read_bytes()
    with tarfile.open(outer, "w") as tar:
        member = tarfile.TarInfo("stored.zip")
        member.size = len(stored)
        tar.addfile(member, io.BytesIO(stored))
    listing = cli("list", outer)["listing"]
    assert [entry["path"] for entry in listing["entries"]] == ["stored.zip"]
    assert "embedded_zip" not in listing

    empty = io.BytesIO()
    with ZipFile(empty, "w"):
        pass
    carrier = base / "empty.mp4"
    carrier.write_bytes(prefix + empty.getvalue() + b"trailer")
    listing = cli("list", carrier)["listing"]
    assert listing["entries"] == []
    result = invoke({
        "mode": "save_embedded", "source": str(carrier), "embedded": listing["embedded_target"],
        "parent": str(base), "name": "saved-empty.zip",
    })
    assert Path(result["path"]).read_bytes() == empty.getvalue()

    broken = base / "invalid.mp4"
    broken.write_bytes(prefix + stored.replace(b"PK\x01\x02", b"XY\x01\x02") + b"trailer")
    cli("list", broken, error="archive")
    cli("extract", broken, base, "invalid-embedded", error="archive")
    assert not (base / "invalid-embedded").exists()
    broken.write_bytes(prefix + bytes(256))
    cli("list", broken, error="archive")


def test_embedded_creation(base):
    carrier = base / "载体.mp4"
    prefix = b"\x00\x00\x00\x18ftypisom\x00\x00\x02\x00isommp42" + b"\x00" * (1024 * 1024)
    carrier.write_bytes(prefix)
    for label, zip64, empty in [("normal", False, False), ("zip64", True, False), ("empty", False, True)]:
        archive = base / f"payload-{label}.data"
        previous = zipfile.ZIP64_LIMIT
        try:
            if zip64:
                zipfile.ZIP64_LIMIT = 1
            with ZipFile(archive, "w", compression=ZIP_DEFLATED) as output:
                if not empty:
                    output.writestr("资料.txt", CONTENTS)
                output.comment = "原注释".encode()
        finally:
            zipfile.ZIP64_LIMIT = previous
        original = archive.read_bytes()
        name = f"组合-{label}.mp4"
        request = {
            "mode": "create_embedded", "carrier": str(carrier),
            "archive": str(archive), "parent": str(base), "name": name,
        }
        result = cli("embed", carrier, archive, base, name) if zip64 else invoke(request)
        combined = Path(result["path"])
        assert combined.read_bytes() == prefix + original
        assert result["bytes"] == len(prefix) + len(original)
        assert result["files"] == int(not empty)
        listing = cli("list", combined)["listing"]
        assert listing["embedded_zip"] == {
            "offset": len(prefix), "end": result["bytes"], "zip64": zip64, "standalone": True,
        }
        saved = invoke({
            "mode": "save_embedded", "source": str(combined), "embedded": listing["embedded_target"],
            "parent": str(base), "name": f"payload-saved-{label}.zip",
        })
        assert Path(saved["path"]).read_bytes() == original
        assert cli("test", combined)["files"] == int(not empty)
        if not empty:
            cli("extract", combined, base, f"extracted-{label}")
            assert (base / f"extracted-{label}" / "资料.txt").read_bytes() == CONTENTS
        invoke(request, error="exists")
        assert carrier.read_bytes() == prefix
        assert archive.read_bytes() == original
        assert combined.read_bytes() == prefix + original

    broken = base / "broken-payload.zip"
    original = (base / "payload-normal.data").read_bytes()
    broken.write_bytes(original.replace(b"PK\x01\x02", b"XY\x01\x02"))
    request.update(name="should-not-publish.mp4")
    invoke(dict(request, archive=str(broken)), error="options")
    invoke(dict(request, carrier=str(base / "x.tar")), error="options")
    invoke(dict(request, carrier=request["archive"]), error="options")
    assert not (base / request["name"]).exists()
    assert not list(base.glob(".unizip-*"))


def test_embedded_choices(base):
    def archive(text, extra=None):
        data = io.BytesIO()
        with ZipFile(data, "w") as zip_file:
            zip_file.writestr("shared.txt", text)
            if extra is not None:
                zip_file.writestr("stored.zip", extra)
        return data.getvalue()

    first = archive("first")
    last = archive("second", archive("nested"))
    carrier = base / "choices.mp4"
    prefix = b"media prefix bytes"
    gap = b"x" * (1024 * 1024)
    original = prefix + first + gap + last + b"trailing bytes"
    carrier.write_bytes(original)
    listing = cli("list", carrier)["listing"]
    scanned = cli("scan", carrier)
    assert not scanned["more"]
    latest, earlier = scanned["candidates"]
    assert latest["target"] == listing["embedded_target"]
    assert latest["zip"]["offset"] == len(prefix) + len(first) + len(gap)
    assert latest["entries"] == 2
    assert earlier["zip"]["offset"] == len(prefix)
    assert earlier["entries"] == 1

    request = {"source": str(carrier), "encoding": "auto", "embedded": earlier["target"]}
    chosen = invoke(dict(request, mode="list"))["listing"]
    assert [entry["path"] for entry in chosen["entries"]] == ["shared.txt"]
    assert invoke(dict(request, mode="preview", entry=chosen["entries"][0]))["text"] == "first"
    assert invoke(dict(request, mode="test"))["bytes"] == len("first")
    extracted = invoke(dict(request, mode="extract", parent=str(base), name="chosen-first"))
    assert (Path(extracted["path"]) / "shared.txt").read_text() == "first"
    assert carrier.read_bytes() == original
    save = dict(request, mode="save_embedded", parent=str(base), name="chosen-first.zip")
    assert Path(invoke(save)["path"]).read_bytes() == first

    forged = dict(request, embedded=dict(earlier["target"], footer=str(earlier["zip"]["offset"])))
    invoke(dict(forged, mode="list"), error="changed")
    stamp = carrier.stat()
    replacement = base / "replacement.bin"
    replacement.write_bytes(original)
    os.utime(replacement, ns=(stamp.st_atime_ns, stamp.st_mtime_ns))
    replacement.replace(carrier)
    invoke(dict(request, mode="extract", parent=str(base), name="stale-embedded"), error="changed")
    assert not (base / "stale-embedded").exists()
    invoke(dict(save, name="stale-embedded.zip"), error="changed")
    assert not (base / "stale-embedded.zip").exists()
    assert not list(base.glob(".unizip-*"))

    carrier.write_bytes(prefix + b"split".join(archive(str(i)) for i in range(17)))
    limited = cli("scan", carrier)
    assert limited["more"] and len(limited["candidates"]) == 16


def test_batch(folder):
    source = folder / "batch-input"
    source.mkdir()
    destination = folder / "batch-output"
    destination.mkdir()

    def make_zip(name):
        archive = source / name
        with ZipFile(archive, "w", compression=ZIP_DEFLATED) as output:
            output.writestr("batch.txt", CONTENTS)
        return archive

    first = make_zip("first.mp4")
    collision = make_zip("occupied.zip")
    corrupt = source / "invalid.zip"
    corrupt.write_bytes(b"invalid archive")
    (destination / "occupied").mkdir()
    sentinel = destination / "occupied/existing.txt"
    sentinel.write_bytes(b"original output")
    plain = source / "plain.txt"
    plain.write_bytes(CONTENTS)
    cli("create", "zip", source, "protected.zip", plain, password="batch-password")
    protected = source / "protected.zip"
    result = cli("batch-extract", destination, first, collision, corrupt, protected, password="batch-password")
    items = result["items"]
    assert [item["source"] for item in items] == [str(path) for path in (first, collision, corrupt, protected)]
    assert [item["result"]["status"] for item in items] == ["completed", "skipped", "failed", "completed"]
    assert sentinel.read_bytes() == b"original output"
    assert (destination / "first/batch.txt").read_bytes() == CONTENTS
    assert (destination / "protected/plain.txt").read_bytes() == CONTENTS
    assert not (destination / "invalid").exists()
    assert not list(destination.glob(".unizip-*"))

    alongside = cli("batch-extract", "-", first, protected)
    assert (source / "first/batch.txt").read_bytes() == CONTENTS
    assert alongside["items"][0]["result"]["status"] == "completed"
    assert alongside["items"][1]["result"]["error"]["code"] == "password"
    assert not (source / "protected").exists()
    invoke({"mode": "batch_extract", "sources": [str(first)] * 65}, error="limit")


def test_keep_both(folder):
    folder.mkdir()
    source = folder / "归档.zip"
    with ZipFile(source, "w") as output:
        output.writestr("验证.txt", CONTENTS)
    occupied = folder / "归档"
    occupied.mkdir()
    sentinel = occupied / "原文件.txt"
    sentinel.write_text("preserve")
    request = {
        "mode": "extract", "source": str(source), "encoding": "auto",
        "parent": str(folder), "name": "归档", "keep_both": True,
    }
    with ThreadPoolExecutor(max_workers=2) as pool:
        first = pool.submit(invoke, request)
        second = pool.submit(invoke, request)
        paths = {Path(result.result()["path"]) for result in (first, second)}
    assert paths == {folder / "归档 (2)", folder / "归档 (3)"}
    batch = invoke({
        "mode": "batch_extract", "sources": [str(source)], "parent": str(folder),
        "keep_both": True,
    })["items"][0]["result"]
    assert batch["status"] == "completed"
    assert Path(batch["path"]) == folder / "归档 (4)"
    assert sentinel.read_text() == "preserve"
    assert all((path / "验证.txt").read_bytes() == CONTENTS for path in paths | {Path(batch["path"])})
    assert not list(folder.glob(".unizip-*"))


def test_extraction_layouts(folder):
    folder.mkdir()
    source = folder / "nested.zip"
    with ZipFile(source, "w") as output:
        output.writestr("outer/sub/资料.txt", CONTENTS)
        output.writestr("outer/keep.txt", b"keep")
        output.writestr("outer/empty/", b"")
    request = {
        "mode": "extract", "source": str(source), "encoding": "auto",
        "parent": str(folder),
    }
    preserved = Path(invoke(dict(request, name="preserved"))["path"])
    assert (preserved / "outer/sub/资料.txt").read_bytes() == CONTENTS
    assert (preserved / "outer/empty").is_dir()

    stripped = Path(invoke(dict(request, name="stripped", layout="strip_outer"))["path"])
    assert sorted(p.name for p in stripped.iterdir()) == ["empty", "keep.txt", "sub"]
    assert (stripped / "sub/资料.txt").read_bytes() == CONTENTS
    assert (stripped / "empty").is_dir()

    flattened = Path(invoke(dict(request, name="flattened", layout="flat"))["path"])
    assert {p.name for p in flattened.iterdir()} == {"资料.txt", "keep.txt"}
    assert (flattened / "资料.txt").read_bytes() == CONTENTS
    assert (flattened / "keep.txt").read_bytes() == b"keep"
    assert (flattened / "资料.txt").stat().st_mtime == (preserved / "outer/sub/资料.txt").stat().st_mtime

    mixed = folder / "mixed.tar"
    with tarfile.open(mixed, "w") as output:
        for name in ["first/notes.txt", "root.txt"]:
            item = tarfile.TarInfo(name)
            item.size = len(CONTENTS)
            output.addfile(item, io.BytesIO(CONTENTS))
    mixed_output = Path(invoke(dict(request, source=str(mixed), name="mixed-roots", layout="strip_outer"))["path"])
    assert (mixed_output / "first/notes.txt").read_bytes() == CONTENTS
    assert (mixed_output / "root.txt").read_bytes() == CONTENTS

    collisions = []
    for index, pair in enumerate([("notes.txt", "notes.txt"), ("Case.txt", "case.txt"), ("é.txt", "e\u0301.txt")]):
        collision = folder / f"collision-{index}.zip"
        with ZipFile(collision, "w") as output:
            output.writestr("a/" + pair[0], CONTENTS)
            output.writestr("b/" + pair[1], b"second")
        invoke(dict(request, source=str(collision), name="conflict", layout="flat"), error="collision")
        assert not (folder / "conflict").exists()
        collisions.append(collision)

    batch = invoke({
        "mode": "batch_extract", "sources": [str(collision) for collision in collisions] + [str(source), str(mixed)],
        "parent": str(folder), "layout": "flat",
    })["items"]
    for item, collision in zip(batch[:3], collisions):
        assert item["result"]["status"] == "failed"
        assert item["result"]["error"]["code"] == "collision"
        assert not (folder / collision.stem).exists()
    assert [item["result"]["status"] for item in batch[3:]] == ["completed", "completed"]
    assert (folder / "nested/资料.txt").read_bytes() == CONTENTS
    assert (folder / "mixed/notes.txt").read_bytes() == CONTENTS
    assert not list(folder.glob(".unizip-*"))


def test_smart_extraction(folder):
    folder.mkdir()
    source = folder / "download.zip"
    with ZipFile(source, "w", compression=ZIP_DEFLATED) as archive:
        archive.writestr("项目/sub/资料.txt", CONTENTS)
        archive.writestr("项目/empty/", b"")
    destination = folder / "exports"
    destination.mkdir()
    fallback = destination / "download"
    fallback.mkdir()
    (fallback / "已有.txt").write_bytes(b"existing fallback")
    request = {
        "mode": "extract", "source": str(source), "encoding": "auto",
        "parent": str(destination), "name": "download", "placement": "smart",
    }
    result = Path(invoke(request)["path"])
    assert result == destination / "项目"
    assert (result / "sub/资料.txt").read_bytes() == CONTENTS
    assert (result / "empty").is_dir()
    assert (fallback / "已有.txt").read_bytes() == b"existing fallback"
    assert "同名输出" in invoke(request, error="exists")["message"]
    sibling = Path(invoke(dict(request, keep_both=True))["path"])
    assert sibling == destination / "项目 (2)"
    assert (sibling / "sub/资料.txt").read_bytes() == CONTENTS

    single = folder / "single.zip"
    with ZipFile(single, "w") as archive:
        archive.writestr("file.txt", CONTENTS)
    (destination / "file.txt").write_bytes(b"existing file")
    file_request = dict(request, source=str(single), keep_both=True)
    with ThreadPoolExecutor(max_workers=2) as pool:
        first = pool.submit(invoke, file_request)
        second = pool.submit(invoke, file_request)
        paths = {Path(future.result()["path"]) for future in (first, second)}
    assert paths == {destination / "file (2).txt", destination / "file (3).txt"}
    assert (destination / "file.txt").read_bytes() == b"existing file"
    for path in paths:
        assert path.is_file() and path.read_bytes() == CONTENTS
        assert_source_mark(path)

    multiple = folder / "multiple.zip"
    with ZipFile(multiple, "w") as archive:
        archive.writestr("one.txt", CONTENTS)
        archive.writestr("sub/two.txt", b"other")
    root = Path(invoke(dict(request, source=str(multiple), name="multi"))["path"])
    assert root == destination / "multi"
    assert (root / "sub/two.txt").read_bytes() == b"other"
    entries = cli("list", multiple)["listing"]["entries"]
    selected = next(entry for entry in entries if entry["path"] == "sub/two.txt")
    flat = Path(invoke(dict(request, source=str(multiple), layout="flat", selection=[selected]))["path"])
    assert flat == destination / "two.txt" and flat.read_bytes() == b"other"

    empty = folder / "empty.zip"
    with ZipFile(empty, "w"):
        pass
    empty_output = Path(invoke(dict(request, source=str(empty), name="empty"))["path"])
    assert empty_output == destination / "empty" and not list(empty_output.iterdir())

    overlaps_input = folder / "overlap.zip"
    with ZipFile(overlaps_input, "w") as archive:
        archive.writestr("overlap.zip", b"same name as input")
    untouched = overlaps_input.read_bytes()
    invoke(dict(request, source=str(overlaps_input), parent=str(folder)), error="exists")
    assert overlaps_input.read_bytes() == untouched

    queued = invoke({
        "mode": "batch_extract", "sources": [str(single), str(multiple)],
        "parent": str(destination), "placement": "smart",
    })["items"]
    assert queued[0]["result"]["status"] == "skipped"
    completed = queued[1]["result"]
    assert completed["status"] == "completed"
    assert Path(completed["path"]) == destination / "multiple"
    assert (destination / "multiple/one.txt").read_bytes() == CONTENTS
    assert not list(destination.glob(".unizip-*"))
    assert not list(folder.glob(".unizip-*"))


def test_merge_extraction(folder):
    folder.mkdir()
    source = folder / "fixture.zip"
    destination = folder / "exports"
    (destination / "docs").mkdir(parents=True)
    existing = destination / "docs/old.txt"
    existing.write_bytes(b"original")
    (destination / "docs/untouched.txt").write_bytes(b"keep")
    with ZipFile(source, "w", compression=ZIP_DEFLATED) as archive:
        archive.writestr("docs/new.txt", b"new")
        archive.writestr("docs/old.txt", b"replace")
        archive.writestr("root.txt", b"root")
        archive.writestr("fresh/subdir/file.txt", b"fresh")
        archive.writestr("empty/", b"")
    request = {
        "mode": "extract", "source": str(source), "encoding": "auto",
        "parent": str(destination), "name": "", "placement": "merge",
    }
    invoke(request, error="exists")
    assert set(p.name for p in destination.iterdir()) == {"docs"}
    assert set(p.name for p in (destination / "docs").iterdir()) == {"old.txt", "untouched.txt"}

    skipped = invoke(dict(request, merge_conflict="skip"))
    assert skipped["type"] == "merged"
    assert skipped["files"] == 3 and skipped["skipped"] == 1 and skipped["overwritten"] == 0
    assert skipped["error"] is None and Path(skipped["path"]) == destination
    assert existing.read_bytes() == b"original"
    assert (destination / "docs/new.txt").read_bytes() == b"new"
    assert (destination / "fresh/subdir/file.txt").read_bytes() == b"fresh"
    assert (destination / "empty").is_dir()

    overwritten = invoke(dict(request, merge_conflict="overwrite"))
    assert overwritten["files"] == 4 and overwritten["overwritten"] == 4
    assert overwritten["error"] is None and existing.read_bytes() == b"replace"
    assert (destination / "docs/untouched.txt").read_bytes() == b"keep"
    assert_source_mark(existing)

    numbered = folder / "numbered.zip"
    with ZipFile(numbered, "w") as archive:
        archive.writestr("docs/old.txt", b"copy")
        archive.writestr("docs/old (2).txt", b"named by archive")
        archive.writestr("docs/.env", b"new settings")
    (destination / "docs/.env").write_bytes(b"settings")
    keep = dict(request, source=str(numbered), merge_conflict="keep_both")
    copied = invoke(keep)
    assert (copied["files"], copied["renamed"], copied["overwritten"], copied["skipped"]) == (3, 2, 0, 0)
    assert existing.read_bytes() == b"replace"
    assert (destination / "docs/old (2).txt").read_bytes() == b"named by archive"
    assert (destination / "docs/old (3).txt").read_bytes() == b"copy"
    assert (destination / "docs/.env").read_bytes() == b"settings"
    assert (destination / "docs/.env (2)").read_bytes() == b"new settings"
    assert_source_mark(destination / "docs/old (3).txt")
    assert invoke(keep)["renamed"] == 3
    assert (destination / "docs/old (4).txt").read_bytes() == b"copy"

    concurrent_sources = []
    for number in range(2):
        archive_path = folder / f"concurrent-{number}.zip"
        with ZipFile(archive_path, "w") as archive:
            archive.writestr("docs/shared.txt", str(number))
        concurrent_sources.append(archive_path)
    (destination / "docs/shared.txt").write_bytes(b"original")
    with ThreadPoolExecutor(max_workers=2) as pool:
        copies = list(pool.map(lambda source: invoke(dict(keep, source=str(source))), concurrent_sources))
    assert all(result["renamed"] == 1 and not result["error"] for result in copies)
    assert (destination / "docs/shared.txt").read_bytes() == b"original"
    assert {(destination / f"docs/shared ({n}).txt").read_bytes() for n in (2, 3)} == {b"0", b"1"}


    (destination / "type.txt").mkdir()
    conflicting = folder / "conflict.zip"
    with ZipFile(conflicting, "w") as archive:
        archive.writestr("allowed.txt", b"allowed")
        archive.writestr("type.txt", b"collision")
    for policy in ("overwrite", "keep_both"):
        invoke(dict(request, source=str(conflicting), merge_conflict=policy), error="collision")
    assert not (destination / "allowed.txt").exists()
    assert invoke(dict(request, source=str(conflicting), merge_conflict="skip"))["skipped"] == 1
    assert (destination / "type.txt").is_dir()

    protected = folder / "protected.zip"
    with ZipFile(protected, "w") as archive:
        archive.writestr("protected.zip", b"same name")
        archive.writestr("innocent.txt", b"innocent")
    before = protected.read_bytes()
    invoke(dict(request, parent=str(folder), source=str(protected), merge_conflict="overwrite"), error="collision")
    assert protected.read_bytes() == before and not (folder / "innocent.txt").exists()

    if sys.platform != "win32":
        outside = folder / "outside"
        outside.mkdir()
        (outside / "keep.txt").write_bytes(b"safe")
        (destination / "linked").symlink_to(outside, target_is_directory=True)
        linked = folder / "linked.zip"
        with ZipFile(linked, "w") as archive:
            archive.writestr("a.txt", b"write")
            archive.writestr("linked/keep.txt", b"guarded")
        invoke(dict(request, source=str(linked), merge_conflict="overwrite"), error="collision")
        assert not (destination / "a.txt").exists()
        result = invoke(dict(request, source=str(linked), merge_conflict="skip"))
        assert result["skipped"] >= 1 and result["files"] == 1
        assert (outside / "keep.txt").read_bytes() == b"safe"
        assert (destination / "linked").is_symlink()

    outside_file = folder / "linked-original.txt"
    outside_file.write_bytes(b"unchanged")
    os.link(outside_file, destination / "hard-linked.txt")
    preferred = folder / "candidate.zip"
    with ZipFile(preferred, "w") as archive:
        archive.writestr("hard-linked.txt", b"new content")
    invoke(dict(request, source=str(preferred), merge_conflict="overwrite"), error="collision")
    assert outside_file.read_bytes() == (destination / "hard-linked.txt").read_bytes() == b"unchanged"

    one = folder / "one.zip"
    two = folder / "two.zip"
    shared = folder / "shared"
    shared.mkdir()
    with ZipFile(one, "w") as archive:
        archive.writestr("sub/common.txt", b"first")
    with ZipFile(two, "w") as archive:
        archive.writestr("sub/common.txt", b"second")
        archive.writestr("sub/extra.txt", b"extra")
    queue = {
        "mode": "batch_extract", "sources": [str(one), str(two)], "parent": str(shared),
        "placement": "merge", "merge_conflict": "skip",
    }
    first, second = [item["result"] for item in invoke(queue)["items"]]
    assert first["status"] == "merged" and first["files"] == 1
    assert second["status"] == "merged" and second["files"] == 1 and second["skipped"] == 1
    assert (shared / "sub/common.txt").read_bytes() == b"first"
    assert (shared / "sub/extra.txt").read_bytes() == b"extra"
    with ZipFile(one, "w") as archive:
        archive.writestr("two.zip", b"another archive's name")
    before = two.read_bytes()
    protected = invoke(dict(queue, parent=str(folder), merge_conflict="overwrite"))["items"]
    assert protected[0]["result"]["error"]["code"] == "collision"
    assert protected[1]["result"]["status"] == "merged"
    assert two.read_bytes() == before

    assert not list(folder.rglob(".unizip-*"))


def test_selected_verification(folder):
    folder.mkdir()
    source = folder / "selection.zip"
    with ZipFile(source, "w", compression=ZIP_DEFLATED) as output:
        output.writestr("root/", b"")
        output.writestr("root/要校验.txt", CONTENTS)
        output.writestr("另一项.txt", b"other")
    entries = cli("list", source)["listing"]["entries"]
    file = next(entry for entry in entries if entry["path"] == "root/要校验.txt")
    directory = next(entry for entry in entries if entry["kind"] == "directory")
    request = dict(mode="test", source=str(source), encoding="auto")
    assert invoke(request)["files"] == 2
    checked = invoke(dict(request, selection=[file]))
    assert (checked["files"], checked["bytes"], checked["skipped"], checked["path"]) == (
        1, len(CONTENTS), 0, None,
    )
    for selection in ([], [directory], [file, file]):
        invoke(dict(request, selection=selection), error="options")
    invoke(dict(request, selection=[dict(file, path="root/已改名.txt")]), error="changed")
    assert list(folder.iterdir()) == [source]


def test_archive_properties(folder):
    folder.mkdir()
    source = folder / "commented.zip"
    comment = "验收备注\n<b>按文本显示</b>"
    with ZipFile(source, "w") as output:
        output.writestr("sample.txt", CONTENTS)
        output.comment = comment.encode()
    data = source.read_bytes()
    digest = hashlib.sha256(data).hexdigest()
    report = cli("hash", source)
    assert report["type"] == "archive_details"
    assert report["sha256"] == digest
    assert report["bytes"] == len(data)
    properties = invoke({"mode": "inspect", "source": str(source), "comment": True})
    assert properties["zip_comment"] == comment
    assert properties["sha256"] is None

    wrapped = folder / "container.mp4"
    wrapped.write_bytes(b"prefix" + data + b"postfix")
    target = cli("list", wrapped)["listing"]["embedded_target"]
    report = invoke({
        "mode": "inspect", "source": str(wrapped), "embedded": target, "comment": True, "digest": True,
    })
    assert (report["zip_comment"], report["sha256"], report["bytes"]) == (comment, digest, len(data))
    source.write_bytes(data + b"edited")
    invoke({"mode": "inspect", "source": str(source), "stamp": properties["stamp"], "digest": True}, error="changed")


def test_batch_verification(folder):
    source = folder / "verify-input"
    source.mkdir()
    good = source / "verified.mp4"
    with ZipFile(good, "w") as output:
        output.writestr("data.txt", CONTENTS)
    damaged = source / "damaged.zip"
    damaged.write_bytes(good.read_bytes().replace(CONTENTS, b"X" + CONTENTS[1:], 1))

    plain = source / "secret.txt"
    plain.write_bytes(CONTENTS)
    encrypted = source / "encrypted.zip"
    cli("create", "zip", source, encrypted.name, plain, password="verification-password")

    partial = source / "partial.tar"
    with tarfile.open(partial, "w") as output:
        output.add(plain, arcname="data.txt")
        link = tarfile.TarInfo("link")
        link.type = tarfile.SYMTYPE
        link.linkname = "data.txt"
        output.addfile(link)

    original = {path.name: path.read_bytes() for path in source.iterdir()}
    archives = (good, damaged, encrypted, partial)
    items = cli("batch-test", *archives)["items"]
    assert [item["source"] for item in items] == [str(path) for path in archives]
    results = [item["result"] for item in items]
    verified = {"status": "verified", "files": 1, "bytes": len(CONTENTS), "skipped": 0}
    assert results[0] == verified, results
    assert results[1]["status"] == "failed" and "CRC" in results[1]["error"]["message"], results
    assert results[2]["status"] == "failed" and results[2]["error"]["code"] == "password", results
    assert results[3] == dict(verified, skipped=1), results
    assert cli("batch-test", encrypted, password="verification-password")["items"][0]["result"] == verified
    assert {path.name: path.read_bytes() for path in source.iterdir()} == original
    invoke({"mode": "batch_test", "sources": []}, error="limit")


def test_save_entry(base):
    folder = base / "save-entry"
    folder.mkdir()
    archive = folder / "selection.zip"
    content = CONTENTS * 128
    with ZipFile(archive, "w", compression=ZIP_DEFLATED) as zip:
        zip.writestr("项目/资料.txt", content)
        zip.writestr("备份/资料.txt", b"separate entry")
        zip.writestr("空白.txt", b"")
    entries = {entry["path"]: entry for entry in cli("list", archive)["listing"]["entries"]}
    request = {
        "mode": "save_entry", "source": str(archive), "encoding": "auto", "entry": entries["项目/资料.txt"],
        "parent": str(folder), "name": "另存资料.txt",
    }
    result = invoke(request)
    assert (result["files"], result["bytes"], result["skipped"]) == (1, len(content), 0)
    assert Path(result["path"]).read_bytes() == content
    assert not (folder / "项目").exists() and not (folder / "备份").exists()
    assert_source_mark(result["path"])

    bounded = dict(request, name="bounded.txt", max_bytes=len(content))
    invoke(dict(bounded, max_bytes=len(content) - 1), error="limit")
    assert not (folder / "bounded.txt").exists()
    assert Path(invoke(bounded)["path"]).read_bytes() == content
    invoke(request, error="exists")
    assert Path(result["path"]).read_bytes() == content
    invoke(dict(request, name="changed.txt", entry=dict(entries["项目/资料.txt"], path="备份/资料.txt")), error="changed")
    assert not (folder / "changed.txt").exists()
    empty = invoke(dict(request, name="另存空白.txt", entry=entries["空白.txt"]))
    assert Path(empty["path"]).stat().st_size == 0

    source = folder / "输入.txt"
    source.write_bytes(content)
    protected = invoke({
        "mode": "create", "format": "seven_zip", "level": 5, "encrypt_names": True,
        "sources": [str(source)], "parent": str(folder), "name": "加密.7z",
    }, ["fixture-password"])["path"]
    entry = cli("list", protected, password="fixture-password")["listing"]["entries"][0]
    protected_request = dict(request, source=protected, entry=entry, name="另存加密文件.txt")
    invoke(protected_request, ["wrong"], error="password")
    assert not (folder / "另存加密文件.txt").exists()
    invoke(dict(protected_request, max_bytes=len(content) - 1), ["fixture-password"], error="limit")
    assert not (folder / "另存加密文件.txt").exists()
    result = invoke(protected_request, ["fixture-password"])
    assert Path(result["path"]).read_bytes() == content
    assert not list(folder.glob(".unizip-*"))


def test_batch_conversion(base, item):
    folder = base / "batch-conversion"
    folder.mkdir()
    target = folder / "exports"
    target.mkdir()
    first = folder / "same.zip"
    second = folder / "same.tar.gz"
    secret = folder / "secret.zip"
    cli("create", "zip", folder, first.name, item)
    cli("create", "tar_gz", folder, second.name, item)
    cli("create", "zip", folder, secret.name, item, password="input-fixture")
    original = {source: source.read_bytes() for source in [first, second, secret]}
    request = {
        "mode": "batch_convert", "sources": [str(path) for path in original],
        "parent": str(target), "conversion": {"format": "tar_gz", "level": 5, "protection": {"mode": "plain"}},
    }
    first_round = [item["result"] for item in invoke(request)["items"]]
    assert [result["status"] for result in first_round] == ["completed", "skipped", "failed"]
    assert first_round[1]["error"]["code"] == "exists"
    assert first_round[2]["error"]["code"] == "password"
    assert [path.name for path in target.iterdir()] == ["same-转换.tar.gz"]

    retry = dict(request, sources=[str(second), str(secret)], keep_both=True)
    retries = [item["result"] for item in invoke(retry, ["input-fixture"])["items"]]
    assert [result["status"] for result in retries] == ["completed", "completed"]
    assert [Path(result["path"]).name for result in retries] == ["same-转换 (2).tar.gz", "secret-转换.tar.gz"]
    for result in [first_round[0], *retries]:
        with tarfile.open(result["path"]) as archive:
            assert archive.extractfile(item.name).read() == item.read_bytes()
    assert all(source.read_bytes() == contents for source, contents in original.items())

    conversion = {"format": "seven_zip", "level": 5,
                  "protection": {"mode": "password", "password": "output-fixture", "encrypt_names": True}}
    result = invoke(dict(request, sources=[str(first)], parent=None, conversion=conversion))["items"][0]["result"]
    assert Path(result["path"]) == folder / "same-转换.7z"
    cli("list", result["path"], error="password")
    assert cli("test", result["path"], password="output-fixture")["bytes"] == item.stat().st_size
    assert not list(target.glob(".unizip-*"))
    assert not list(folder.glob(".unizip-*"))


def test_conversion(base, item):
    folder = base / "conversion"
    folder.mkdir()
    source = folder / "source.zip"
    with ZipFile(source, "w", compression=ZIP_DEFLATED) as archive:
        archive.writestr("项目/资料.txt", CONTENTS)
        archive.writestr("空目录/", b"")
    original = source.read_bytes()
    request = {"mode": "convert", "source": str(source), "encoding": "auto", "parent": str(folder)}
    plain = {"mode": "plain"}

    def convert(name, format_name, protection=plain, passwords=(), error=None, **args):
        conversion = {"format": format_name, "level": 5, "protection": protection}
        return invoke(dict(request, name=name, conversion=conversion, **args), passwords, error)

    for kind, suffix in (("zip", "zip"), ("seven_zip", "7z"), ("tar", "tar"), ("tar_gz", "tar.gz")):
        result = convert("output." + suffix, kind)
        archive = Path(result["path"])
        output = Path(cli("extract", archive, folder, kind)["path"])
        assert (output / "项目/资料.txt").read_bytes() == CONTENTS
        assert (output / "空目录").is_dir()
        assert result["bytes"] == len(CONTENTS)
    convert("source.zip", "zip", error="exists")
    convert("wrong.out", "tar", error="options")
    assert source.read_bytes() == original

    cli("create", "zip", folder, "secret-input.zip", item, password="fixture-input")
    encrypted = folder / "secret-input.zip"
    key = {"mode": "password", "password": "fixture-output", "encrypt_names": True}
    protected = "protected.7z"
    convert(protected, "seven_zip", key, ["incorrect"], "password", source=str(encrypted))
    assert not (folder / protected).exists()
    convert(protected, "seven_zip", key, ["fixture-input"], source=str(encrypted))
    cli("list", folder / protected, error="password")
    assert cli("test", folder / protected, password="fixture-output")["bytes"] == len(CONTENTS)
    output = cli("extract", folder / protected, folder, "unlocked", password="fixture-output")["path"]
    assert Path(output, item.name).read_bytes() == CONTENTS

    wrapper = folder / "wrapped.dat"
    wrapper.write_bytes(b"normal wrapper" + original + b"trailer")
    embedded = invoke({"mode": "list", "source": str(wrapper), "encoding": "auto"})["listing"]["embedded_target"]
    assert convert("embedded.tar", "tar", source=str(wrapper), embedded=embedded)["bytes"] == len(CONTENTS)

    empty = folder / "empty-source.zip"
    with ZipFile(empty, "w"):
        pass
    assert convert("empty-target.zip", "zip", source=str(empty))["files"] == 0
    assert not cli("list", folder / "empty-target.zip")["listing"]["entries"]

    links = folder / "with-link.tar"
    with tarfile.open(links, "w") as archive:
        archive.add(item, arcname="file.txt")
        link = tarfile.TarInfo("alias")
        link.type = tarfile.SYMTYPE
        link.linkname = "file.txt"
        archive.addfile(link)
    convert("from-link.zip", "zip", error="unsafe_path", source=str(links))
    assert not (folder / "from-link.zip").exists()
    assert not list(folder.glob(".unizip-*"))


def test_password_retry_with_legacy_name(folder, base):
    source = folder / "file.txt"
    source.write_bytes(CONTENTS)
    secret = "demo-password"
    archive = base / "legacy-encrypted.zip"
    cli("create", "zip", base, archive.name, source, password=secret)
    expected = "資料.txt"
    raw_name = expected.encode("cp932")
    with ZipFile(archive) as actual:
        entry = actual.getinfo(source.name)
        local, central = entry.header_offset, actual.start_dir
    # Install a legacy name of the same length in both ZIP headers.
    data = bytearray(archive.read_bytes())
    for offset, flags in [(local + 30, local + 6), (central + 46, central + 8)]:
        assert data[offset:offset + len(raw_name)] == source.name.encode()
        data[offset:offset + len(raw_name)] = raw_name
        data[flags + 1] &= 0xf7
    archive.write_bytes(data)
    request = {"source": str(archive), "encoding": "cp932"}
    listing = invoke(dict(request, mode="list"))["listing"]
    entry, = listing["entries"]
    assert entry["encrypted"] and entry["path"] == expected, entry
    extract = dict(request, mode="extract", selection=[entry], parent=str(base), name="legacy-result")
    invoke(extract, ["wrong"], error="password")
    assert not (base / "legacy-result").exists()
    result = invoke(extract, [secret])
    assert (Path(result["path"]) / expected).read_bytes() == CONTENTS


def test_extraction_progress(base):
    folder = base / "progress"
    folder.mkdir()
    archive = folder / "sample.zip"
    with ZipFile(archive, "w") as writer:
        writer.writestr("notes/", b"")
        writer.writestr("notes/one.txt", CONTENTS)
        writer.writestr("two.txt", CONTENTS)
    stream = folder / "sample.tar.gz"
    with tarfile.open(stream, "w:gz") as writer:
        entry = tarfile.TarInfo("one.txt")
        entry.size = len(CONTENTS)
        writer.addfile(entry, io.BytesIO(CONTENTS))
    for source, file_count in [(archive, 2), (stream, 1)]:
        stage = folder / (source.name + "-output")
        stage.mkdir()
        request = {"task": {"action": "extract", "source": str(source), "stage": str(stage),
                            "passwords": [], "encoding": "auto"}, "data_limit": 2**30}
        result = subprocess.run([BINARY, "--worker"], input=json.dumps(request).encode(),
                                capture_output=True, check=True, timeout=30)
        events = [json.loads(line) for line in result.stdout.splitlines()]
        assert events[-1]["event"] == "finished", events[-1]
        updates = [e["data"] for e in events if e["event"] == "progress"]
        if source == archive:
            assert updates[0]["total_bytes"] == 2 * len(CONTENTS)
            assert updates[0]["total_items"] == 3  # two files and a directory
        else:
            assert "total_bytes" not in updates[0] and "total_items" not in updates[0]
        assert updates[-1]["files"] == updates[-1]["total_items"] == file_count
        assert updates[-1]["bytes"] == updates[-1]["total_bytes"] == file_count * len(CONTENTS)


def test_created_volumes(folder, base):
    payload = folder / "分卷测试.bin"
    data = random.Random(42).randbytes(2 * 1024 * 1024 + 8_192)
    payload.write_bytes(data)
    password = "volume-fixture-password"
    for format, extension in [("zip", "zip"), ("seven_zip", "7z")]:
        name = f"示例.{extension}"
        parent = base / (name + ".volumes")
        if format == "zip":
            outcome = cli("create-split", format, base, name, 1, payload, password=password)
        else:
            outcome = invoke({
                "mode": "create", "format": format, "level": 5, "encrypt_names": True,
                "parent": str(base), "sources": [str(payload)], "name": name, "volume_mib": 1,
            }, [password])
        parts = [parent / f"{name}.{index:03d}" for index in range(1, 4)]
        assert outcome == {
            "type": "split_archive", "files": 1, "bytes": len(data), "path": str(parent),
            "first_volume": str(parts[0]), "volumes": 3,
            "archive_bytes": sum(part.stat().st_size for part in parts),
        }, outcome
        assert sorted(parent.iterdir()) == parts
        assert parts[0].stat().st_size == parts[1].stat().st_size == 1024 * 1024
        assert 0 < parts[-1].stat().st_size < 1024 * 1024
        if format == "seven_zip":
            cli("list", parts[0], error="password")
        listing = cli("list", parts[1], password=password)["listing"]
        assert listing["first_volume"] == str(parts[0]), listing
        assert listing["entries"][0]["path"] == payload.name
        assert cli("test", parts[0], password=password)["bytes"] == len(data)
        assert cli("test", parts[2], password=password)["bytes"] == len(data)
        target = cli("extract", parts[1], base, f"recovered-{extension}", password=password)["path"]
        assert (Path(target) / payload.name).read_bytes() == data
        cli("create-split", format, base, name, 1, payload, error="exists")
        assert sorted(parent.iterdir()) == parts
        # Raw numbered streams are also distributed without the original format suffix.
        raw = [parent / f"backup.{i:03}" for i in (1, 2, 3)]
        for part, renamed in zip(parts, raw):
            shutil.copyfile(part, renamed)
        for group in (parts, raw):
            result = cli("batch-test", group[2], group[0], group[1], password=password)["items"]
            assert len(result) == 1 and result[0]["result"]["bytes"] == len(data), result
            assert cli("test", group[2], password=password)["bytes"] == len(data)
        for renamed in raw:
            renamed.unlink()
        parked = parts[1].with_suffix(".away")
        parts[1].rename(parked)
        for path in (parts[0], parts[2]):
            error = cli("test", path, password=password, error="archive")
            assert parts[1].name in error["message"], error
        parts[0].rename(parts[0].with_suffix(".away-first"))
        error = cli("test", parts[2], password=password, error="archive")
        assert parts[0].name in error["message"], error
        parts[0].with_suffix(".away-first").rename(parts[0])
        parked.rename(parts[1])
        assert cli("test", parts[2], password=password)["bytes"] == len(data)
        with ZipFile(parts[1], "w") as independent:
            independent.writestr("独立归档.txt", b"independent archive")
        listing = cli("list", parts[1])["listing"]
        assert "first_volume" not in listing
        assert listing["entries"][0]["path"] == "独立归档.txt"
        parts[1].unlink()
        assert cli("test", parts[0], password=password, error="archive")
    cli("create-split", "zip", base, "zero.zip", 0, payload, error="options")
    cli("create-split", "tar", base, "sample.tar", 1, payload, error="options")
    assert not (base / "zero.zip.volumes").exists()
    assert not (base / "sample.tar.volumes").exists()
    assert not list(base.glob(".unizip-*"))

    archive = io.BytesIO()
    with ZipFile(archive, "w") as zip_file:
        zip_file.writestr("first.txt", CONTENTS)
        zip_file.writestr("second.txt", CONTENTS)
        boundary = zip_file.getinfo("second.txt").header_offset
    first = base / "header-boundary.zip.001"
    second = base / "header-boundary.zip.002"
    first.write_bytes(archive.getvalue()[:boundary])
    second.write_bytes(archive.getvalue()[boundary:])
    assert cli("list", second)["listing"]["first_volume"] == str(first)
    assert cli("test", second)["files"] == 2


def test_zip_with_spanning_marker(base):
    for name, marker in [("retained", b"PK\x07\x08"), ("temporary", b"PK00")]:
        archive = base / f"{name}-marker.zip"
        with archive.open("wb") as stream:
            stream.write(marker)
            with ZipFile(stream, "w") as zip_file:
                zip_file.writestr("payload.txt", CONTENTS)
        assert cli("list", archive)["listing"]["entries"][0]["path"] == "payload.txt"
        assert cli("test", archive)["bytes"] == len(CONTENTS)
        output = Path(cli("extract", archive, base, f"marker-{name}")["path"])
        assert (output / "payload.txt").read_bytes() == CONTENTS


def test_disk_zip(base):
    zip_tool = shutil.which("zip")
    if not zip_tool:
        return
    work = base / "zip-disks"
    work.mkdir()
    data = random.Random(251).randbytes(150_000)
    (work / "payload.bin").write_bytes(data)
    subprocess.run([zip_tool, "-q", "-0", "-s", "64k", "disk.zip", "payload.bin"], cwd=work, check=True)
    first, middle, last = [work / name for name in ("disk.z01", "disk.z02", "disk.zip")]
    last = last.rename(work / "disk.ZIP")
    for source in (first, middle, last):
        assert cli("test", source)["bytes"] == len(data)
    items = cli("batch-extract", work, middle, first, last)["items"]
    assert len(items) == 1 and items[0]["result"]["status"] == "completed", items
    assert (work / "disk/payload.bin").read_bytes() == data
    parked = middle.rename(work / "parked")
    error = cli("extract", first, work, "incomplete", error="archive")
    assert middle.name in error["message"] and not (work / "incomplete").exists()
    parked.rename(middle)
    last.rename(work / "without-directory")
    assert last.name.lower() in cli("test", first, error="archive")["message"].lower()
    assert last.name.lower() in cli("test", middle, error="archive")["message"].lower()
    (work / "without-directory").rename(last)
    # A complete ordinary ZIP renamed .z02 must still open independently.
    with ZipFile(middle, "w") as archive:
        archive.writestr("separate.txt", b"separate")
    assert cli("test", middle)["bytes"] == 8


def test_finder_extract_here(folder):
    left = folder / "first & space"
    right = folder / "second"
    left.mkdir(parents=True)
    right.mkdir()
    first = left / "one archive.zip"
    second = right / "第二个.zip"
    (left / "existing.txt").write_text("keep")
    for archive in (first, second):
        with ZipFile(archive, "w") as output:
            output.writestr("existing.txt", b"archive content")
            output.writestr("docs/new.txt", CONTENTS)

    command = [str(BINARY), "--extract-here"]
    completed = subprocess.run([*command, str(first), str(second), str(first)],
                               capture_output=True, check=True, timeout=30)
    assert completed.stdout == completed.stderr == b""
    assert (left / "existing.txt").read_text() == "keep"
    assert not (right / "existing.txt").exists()
    assert (right / second.stem / "existing.txt").read_bytes() == b"archive content"
    assert (left / first.stem / "docs/new.txt").read_bytes() == CONTENTS
    assert (right / second.stem / "docs/new.txt").read_bytes() == CONTENTS
    assert_source_mark(right / second.stem / "docs/new.txt")
    subprocess.run([*command, str(first)], check=True, timeout=30)
    assert (left / (first.stem + " (2)") / "docs/new.txt").read_bytes() == CONTENTS
    assert not list(left.glob(".unizip-*")) and not list(right.glob(".unizip-*"))

    invalid = right / "invalid.zip"
    invalid.write_text("plain text")
    failed = subprocess.run([*command, str(invalid)], capture_output=True, timeout=30)
    assert failed.returncode == 1
    assert b"invalid.zip" in failed.stderr


def main():
    with tempfile.TemporaryDirectory(prefix="unizip-tests-") as temp:
        folder = Path(temp).resolve()
        base = folder / "destinations"
        base.mkdir()
        source = folder / "项目"
        source.mkdir()
        item = source / "资料.txt"
        item.write_bytes(CONTENTS)
        literal_replacement = source / "原名�.txt"
        literal_replacement.write_bytes(CONTENTS)

        for archive_kind in ["zip", "seven_zip", "tar", "tar_gz"]:
            archive = base / ({"zip": "x.zip", "seven_zip": "x.7z", "tar": "x.tar", "tar_gz": "x.tar.gz"}[archive_kind])
            cli("create", archive_kind, base, archive.name, source)
            listing = cli("list", archive)["listing"]
            assert any(entry["path"] == "项目/资料.txt" for entry in listing["entries"])
            assert any(entry["path"] == "项目/原名�.txt" for entry in listing["entries"])
            if archive_kind == "zip":
                with ZipFile(archive) as zip_file:
                    assert zip_file.getinfo("项目/原名�.txt").flag_bits & 0x800
            assert cli("test", archive)["bytes"] == 2 * len(CONTENTS)
            output = cli("extract", archive, base, archive_kind)
            file = Path(output["path"]) / "项目/资料.txt"
            assert file.read_bytes() == CONTENTS
            assert (file.parent / literal_replacement.name).read_bytes() == CONTENTS
            assert_source_mark(file)
            cli("extract", archive, base, archive_kind, error="exists")
            assert file.read_bytes() == CONTENTS
        literal_replacement.unlink()

        if sys.platform == "darwin":
            test_finder_extract_here(folder / "finder")
        test_source_delivery(base)
        test_skip_special_sources(base)
        test_source_snapshot(base)
        test_save_entry(base)
        test_batch_conversion(base, item)
        test_conversion(base, item)
        test_revision(base, item)
        test_zip_folder_edits(folder / "zip-folder-edits")
        test_zip_comment_workflows(base, item)
        test_encrypted_creation(folder, base)
        test_password_retry_with_legacy_name(folder, base)
        test_extraction_progress(base)
        test_created_volumes(folder, base)
        test_zip_with_spanning_marker(base)
        test_disk_zip(base)
        test_content_detection(base)
        test_embedded_creation(base)
        test_embedded_choices(base)
        test_batch(folder)
        test_batch_verification(folder)
        test_keep_both(folder / "keep-both")
        test_extraction_layouts(folder / "extraction-layouts")
        test_smart_extraction(folder / "smart-extraction")
        test_merge_extraction(folder / "merge-extraction")
        test_archive_properties(folder / "properties")
        test_selected_verification(folder / "selected-verification")
        archive = base / "preview.zip"
        with ZipFile(archive, "w", compression=ZIP_DEFLATED) as output:
            output.writestr("message.html", "<p>纯文本</p>\n")
            output.writestr("utf16.txt", "你好\n".encode("utf-16"))
            output.writestr("binary.dat", b"\x00\xff\xff")
            output.writestr("large.txt", b"A" * (256 * 1024 + 1))
        assert archive_preview(archive, "message.html")["text"] == "<p>纯文本</p>\n"
        assert archive_preview(archive, "utf16.txt")["encoding"].startswith("UTF-16")
        archive_preview(archive, "binary.dat", error="preview_encoding")
        archive_preview(archive, "large.txt", error="preview")

        for encoding, label, filename in [
            ("cp932", "cp932", "日本語.txt"), ("gbk", "gb18030", "简体中文.txt"),
            ("big5", "big5", "繁體中文.txt"), ("cp949", "cp949", "한글.txt"),
            ("cp1251", "windows1251", "привет.txt"), ("cp1252", "windows1252", "français.txt"),
            ("cp437", "cp437", "café.txt"), ("cp850", "cp850", "café.txt"),
            ("cp866", "cp866", "привет.txt"), ("koi8_r", "koi8r", "привет.txt"),
        ]:
            archive = base / (encoding + ".zip")
            encoded = filename.encode(encoding)
            placeholder = b"X" * len(encoded)
            with ZipFile(archive, "w", compression=ZIP_DEFLATED) as zip_file:
                zip_file.writestr(placeholder.decode(), CONTENTS)
            archive.write_bytes(archive.read_bytes().replace(placeholder, encoded))
            shown = cli("list", archive, label)["listing"]["entries"][0]["path"]
            assert unicodedata.normalize("NFC", shown) == filename, (encoding, shown, filename)
            cli("extract", archive, base, encoding, label)
            assert (base / encoding / filename).read_bytes() == CONTENTS

        cli("create", "zip", base, "secret.zip", item, password="demo-password")
        encrypted = base / "secret.zip"
        assert cli("list", encrypted)["listing"]["entries"][0]["encrypted"]
        cli("extract", encrypted, base, "incomplete", password="wrong", error="password")
        assert not (base / "incomplete").exists()
        cli("test", encrypted, password="demo-password")

        assert not cli("list", encrypted)["listing"]["editable_zip"]
        archive_preview(encrypted, "资料.txt", error="password")
        assert archive_preview(encrypted, "资料.txt", ["demo-password"])["text"] == CONTENTS.decode()

        carrier = base / "encrypted-carrier.mp4"
        carrier.write_bytes(b"source prefix")
        created = cli("embed", carrier, encrypted, base, "secret.mp4")
        embedded_encrypted = Path(created["path"])
        assert embedded_encrypted.read_bytes() == carrier.read_bytes() + encrypted.read_bytes()
        embedded_listing = cli("list", embedded_encrypted)["listing"]
        assert embedded_listing["entries"][0]["encrypted"]
        saved = invoke({
            "mode": "save_embedded", "source": str(embedded_encrypted),
            "embedded": embedded_listing["embedded_target"],
            "parent": str(base), "name": "saved-secret.zip",
        })
        assert Path(saved["path"]).read_bytes() == encrypted.read_bytes()
        assert cli("test", saved["path"], password="demo-password")["bytes"] == len(CONTENTS)
        cli("extract", embedded_encrypted, base, "embedded-without-password", error="password")
        assert not (base / "embedded-without-password").exists()
        cli("extract", embedded_encrypted, base, "embedded-unlocked", password="demo-password")
        assert (base / "embedded-unlocked/资料.txt").read_bytes() == CONTENTS

        raw_preview = base / "raw-preview.txt.gz"
        raw_preview.write_bytes(gzip.compress(b"A" * (256 * 1024 + 1)))
        archive_preview(raw_preview, "raw-preview.txt", error="preview")

        bad_gzip = base / "corrupted.gz"
        data = bytearray(gzip.compress(CONTENTS))
        data[-8] ^= 1
        bad_gzip.write_bytes(data)
        cli("test", bad_gzip, error="archive")

        archive = base / "links.tar"
        with tarfile.open(archive, "w") as tar:
            file = tarfile.TarInfo("ordinary.txt")
            file.size = len(CONTENTS)
            tar.addfile(file, io.BytesIO(CONTENTS))
            for kind in [tarfile.SYMTYPE, tarfile.LNKTYPE]:
                link = tarfile.TarInfo(f"reference-{kind.decode()}")
                link.type = kind
                link.linkname = "ordinary.txt"
                tar.addfile(link)
        outcome = cli("extract", archive, base, "no-links")
        assert outcome["skipped"] == 2
        assert list((base / "no-links").iterdir()) == [base / "no-links/ordinary.txt"]

        archive = base / "collision.zip"
        with ZipFile(archive, "w") as zip_file:
            zip_file.writestr("Example.txt", b"one")
            zip_file.writestr("example.txt", b"two")
        cli("extract", archive, base, "collision", error="collision")
        assert not (base / "collision").exists()

        seven = shutil.which("7zz") or shutil.which("7z")
        if seven:
            archive = base / "protected.7z"
            subprocess.run([seven, "a", "-bd", "-psecret", "-mhe=on", archive, item],
                           stdout=subprocess.DEVNULL, check=True, cwd=folder)
            cli("list", archive, error="password")
            cli("test", archive, password="secret")
            cli("extract", archive, base, "protected", password="secret")
            assert (base / "protected/资料.txt").read_bytes() == CONTENTS
            assert archive_preview(archive, "资料.txt", ["secret"])["text"] == CONTENTS.decode()
            archive = base / "split.7z"
            subprocess.run([seven, "a", "-bd", "-v60b", archive, item],
                           stdout=subprocess.DEVNULL, check=True, cwd=folder)
            cli("test", base / "split.7z.001")
            (base / "split.7z.002").unlink()
            cli("extract", base / "split.7z.001", base, "broken-split", error="archive")
            assert not (base / "broken-split").exists()

        fixture_dir = ROOT / ".engine/source/libarchive/test"
        if fixture_dir.is_dir():
            for version in ["4", "5"]:
                archive = uu_fixture(f"test_read_format_rar{version}_encrypted_filenames.rar", base)
                cli("list", archive, error="password")
                assert cli("test", archive, password="password")["files"] == 4
                automatic = cli("list", archive, password="password")["listing"]["entries"]
                cli("list", archive, "cp932", password="wrong", error="password")
                assert cli("list", archive, "cp932", password="password")["listing"]["entries"] == automatic
                assert cli("extract", archive, base, f"rar{version}-retry", "cp932", password="password")["files"] == 4
                disguised = archive.with_name(f"rar{version}.zip")
                shutil.copyfile(archive, disguised)
                assert cli("test", disguised, password="password")["files"] == 4
            rar_dir = base / "rar-selection"
            rar_dir.mkdir()
            parts = []
            for number in (1, 2, 3):
                archive = uu_fixture(f"test_rar_multivolume_single_file.part{number}.rar", rar_dir)
                parts.append(archive.rename(rar_dir / f"BAW2.part{number}.rar"))
            assert cli("test", parts[0])["bytes"] == 20111
            listing = cli("list", parts[2])["listing"]
            assert Path(listing["first_volume"]) == parts[0] and listing["volume_stem"] == "BAW2"
            if sys.platform == "darwin":
                # The same entry point as Explorer. macOS can run it without a progress panel.
                subprocess.run([BINARY, "--extract-here", parts[2], parts[0], parts[1]],
                               check=True, timeout=30)
                outputs = [p for p in rar_dir.iterdir() if p.is_dir()]
                assert outputs == [rar_dir / "BAW2"], outputs
                data = (outputs[0] / "LibarchiveAddingTest.html").read_bytes()
                assert len(data) == 20111 and data.endswith(b"</HTML>")
            for volume in range(1, 9):
                uu_fixture(f"test_read_format_rar5_multiarchive.part{volume:02}.rar", base)
            split = base / "test_read_format_rar5_multiarchive.part01.rar"
            assert cli("test", split)["files"] == 2
            last = split.with_name(split.name.replace("part01", "part08"))
            assert Path(cli("list", last)["listing"]["first_volume"]) == split
            assert cli("test", last)["files"] == 2
            missing = split.with_name(split.name.replace("part01", "part04"))
            parked = missing.with_suffix(".away")
            missing.rename(parked)
            assert missing.name in cli("test", split, error="archive")["message"]
            parked.rename(missing)
            assert cli("test", split)["files"] == 2

        assert not list(base.glob(".unizip-*"))
        print("UniZip archive smoke tests passed")


if __name__ == "__main__":
    main()
