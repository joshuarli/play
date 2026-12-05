import hashlib
import tempfile
import unittest
from pathlib import Path

import ctrs_engine

PIN = hashlib.sha256(b"ctrs").hexdigest()


class FetchTests(unittest.TestCase):
    def test_returns_a_download_that_matches_its_pin(self):
        with tempfile.TemporaryDirectory() as temp:
            asset = Path(temp) / "asset"
            asset.write_bytes(b"ctrs")
            self.assertEqual(ctrs_engine.fetch(asset.as_uri(), PIN), b"ctrs")

    def test_refuses_a_download_that_does_not_match_its_pin(self):
        with tempfile.TemporaryDirectory() as temp:
            asset = Path(temp) / "asset"
            asset.write_bytes(b"tampered")
            with self.assertRaises(ctrs_engine.EngineError):
                ctrs_engine.fetch(asset.as_uri(), PIN)


if __name__ == "__main__":
    unittest.main()
