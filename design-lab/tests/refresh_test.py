"""A lab update requires a new user decision without uninstalling the board store."""
import json
from pathlib import Path
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import run  # noqa: E402


class Refresh(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.base = Path(directory.name)
        self.plugins = self.base / 'plugins'
        self.plugins.mkdir()
        self.state = self.plugins / '.state.json'
        self.old = self.plugins / run.PLUGIN_ID
        self.old.mkdir()
        (self.old/'version').write_text('v1')
        self.src = self.base / 'src'
        self.src.mkdir()
        (self.src/'version').write_text('v2')

    def test_upgrade(self):
        db = self.plugins / '.storage' / 'design-lab.sqlite3'
        db.parent.mkdir()
        db.write_bytes(b'my boards')
        other = {'allowed': True, 'off': False}
        self.state.write_text(json.dumps({'decisions': {run.PLUGIN_ID: other, 'other': other}, 'root_id': 'abc'}))
        self.assertEqual(run.install_plugin(self.src, self.base), 'stale')
        self.assertIn(run.PLUGIN_ID, json.loads(self.state.read_text())['decisions'])
        self.assertEqual(run.install_plugin(self.src, self.base, refresh=True), 'refreshed')
        self.assertEqual(json.loads(self.state.read_text()), {'decisions': {'other': other}, 'root_id':'abc'})
        self.assertEqual(db.read_bytes(), b'my boards')
        self.assertEqual((self.old/'version').read_text(), 'v2')
        self.assertEqual(next((self.base/'plugin-backups').glob('*/version')).read_text(), 'v1')

    def test_preserve(self):
        for decision in ({'allowed':False}, {'allowed':True,'off':True}, {'allowed':True,'author_key':'abc'}):
            raw = json.dumps({'decisions': {run.PLUGIN_ID: decision}})
            self.state.write_text(raw)
            run.request_fresh_review(self.base)
            self.assertEqual(self.state.read_text(), raw)

    def test_refuse_ambiguous_state(self):
        self.state.write_text('{"decisions":{},"decisions":{}}')
        with self.assertRaises(run.LabError):
            run.request_fresh_review(self.base)
