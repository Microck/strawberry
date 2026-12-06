"""Read and validate the tar.xz stream without extracting or running its files."""
import argparse
import hashlib
import lzma
import re
import tarfile
from pathlib import Path, PurePosixPath

MAX_ENTRIES = 100_000
MAX_EXPANDED = 8 * 1024**3

def inspect_archive(archive: Path):
    seen = set()
    assemblies, launchers, content = set(), set(), set()
    total = 0
    with archive.open("rb") as source, lzma.LZMAFile(source) as unpacked:
        with tarfile.open(fileobj=unpacked, mode="r|") as tf:
            for entry in tf:
                path = PurePosixPath(entry.name)
                if (
                    path.is_absolute() or ".." in path.parts or "\\" in entry.name
                    or re.match(r"^[A-Za-z]:", entry.name)
                    or any(ord(c) < 32 or ord(c) == 127 for c in entry.name)
                ):
                    raise ValueError("archive contains an unsafe entry path")
                if path in seen:
                    raise ValueError("archive contains duplicate entry paths")
                seen.add(path)
                total += entry.size
                if len(seen) > MAX_ENTRIES or total > MAX_EXPANDED:
                    raise ValueError("archive exceeds inspection limits")
                if not entry.isreg():
                    # Inspection never follows links or opens special entries.
                    continue
                parent = path.parent
                if path.name.lower() in {"celeste.exe", "celeste.dll"}:
                    assemblies.add(parent)
                if path.name.lower() in {"celeste", "celeste.bin.x86_64", "celeste.bin.x86", "celeste.sh"}:
                    launchers.add(parent)
                for i, part in enumerate(path.parts[:-1]):
                    if part.lower() == "content":
                        content.add(PurePosixPath(*path.parts[:i]))
        # Finish the XZ stream so the decompressor verifies its checksum and
        # detects truncation even after tar's end marker.
        tail = 0
        while block := unpacked.read(65536):
            tail += len(block)
            if tail > 1048576 or any(block):
                raise ValueError("unexpected data after the tar end marker")
    if len(assemblies & launchers & content) != 1:
        raise ValueError("expected one common root with Celeste assembly, Linux launcher and Content")
    with archive.open("rb") as f:
        digest = hashlib.file_digest(f, "sha256").hexdigest()
    return len(seen), total, digest

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    args = parser.parse_args()
    try:
        count, total, digest = inspect_archive(args.archive)
    except (OSError, EOFError, ValueError, tarfile.TarError, lzma.LZMAError) as err:
        parser.exit(2, f"Reference preflight failed: {err}\n")
    print(f"Archive readable; probable Linux game layout; {count} entries, {total} declared uncompressed bytes")
    print(f"SHA-256: {digest}")
    print("No files extracted or executed; game launch and version remain unverified.")

if __name__ == "__main__":
    main()
