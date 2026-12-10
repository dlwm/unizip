# Extraction safety

[简体中文](docs/security.zh-CN.md) · [README](README.md)

UniZip reads archives in a separate process. It checks entry paths before extraction and blocks absolute paths, paths that escape the destination, links, and special files. It writes data to a staging directory and publishes it after verification. When merging into an existing folder, it follows the conflict policy you select.

- Each archive can contain up to 100,000 entries. The limits are 32 GiB per file and 128 GiB of output per extraction.
- Verification uses the checksums or hashes offered by the archive format. Traditional TAR provides header checksums only.
- On macOS, UniZip adds the quarantine attribute to extracted files. On Windows volumes that support alternate data streams, it adds a Mark of the Web. The Windows decoder process runs with the current user's file and network access.
- Cancelling a task or failing verification clears the files staged for that task. A power loss or forced exit can leave temporary directories with names starting with `.unizip-`.

The engine build script pins upstream versions and verifies source checksums. When updating an engine, review the local patches and rerun the smoke tests. [Build and test from source](docs/build.md)
