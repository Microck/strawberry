import io
import tarfile
import tempfile
import unittest
from pathlib import Path

from check_reference import inspect_archive

class ReferenceTests(unittest.TestCase):
    def archive(self, root, names):
        path = root / "synthetic.tar.xz"
        with tarfile.open(path, "w:xz") as tf:
            for name in names:
                entry = tarfile.TarInfo(name)
                entry.size = 4
                tf.addfile(entry, io.BytesIO(b"fake"))
        return path

    def test_plausible_structure(self):
        with tempfile.TemporaryDirectory() as d:
            archive = self.archive(Path(d), ["game/Celeste.exe", "game/Celeste", "game/Content/Maps/demo.bin"])
            self.assertEqual(inspect_archive(archive)[:2], (3, 12))

    def test_files_must_share_root(self):
        with tempfile.TemporaryDirectory() as d:
            archive = self.archive(Path(d), ["game/Celeste.exe", "other/Celeste", "game/Content/Maps/demo.bin"])
            with self.assertRaisesRegex(ValueError, "common root"):
                inspect_archive(archive)

    def test_path_escape_rejected(self):
        with tempfile.TemporaryDirectory() as d:
            archive = self.archive(Path(d), ["../escape"])
            with self.assertRaisesRegex(ValueError, "unsafe"):
                inspect_archive(archive)

    def test_truncated_compressed_file_rejected(self):
        with tempfile.TemporaryDirectory() as d:
            archive = self.archive(Path(d), ["game/Celeste.exe", "game/Celeste", "game/Content/Maps/demo.bin"])
            archive.write_bytes(archive.read_bytes()[:-10])
            with self.assertRaises(EOFError):
                inspect_archive(archive)
