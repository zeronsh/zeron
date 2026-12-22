"""Exercise the exact insert in the built plugin with two stale cache reads."""
import re
import sqlite3
import unittest
from pathlib import Path


class ImageRace(unittest.TestCase):
    def test_two_layers_share_one_image(self):
        src = Path(__file__).resolve().parents[1] / "build/design-lab/engine/images.luau"
        text = src.read_text()
        schema = re.search(r"CREATE TABLE IF NOT EXISTS images .*?;", text)[0]
        insert = re.search(r'INSERT INTO images .*?(?=")', text)[0]
        db = sqlite3.connect(":memory:")
        self.addCleanup(db.close)
        db.execute(schema)
        for _ in range(2):
            self.assertIsNone(db.execute("SELECT key FROM images WHERE key='same'").fetchone())
        for at in (1, 2):
            db.execute(insert, ("same", "image/png", 100, 100, 10, "bytes", at))
        self.assertEqual(db.execute("SELECT key, at FROM images").fetchall(), [("same", 1)])


if __name__ == "__main__":
    unittest.main()
