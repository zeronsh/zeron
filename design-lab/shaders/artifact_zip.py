"""Read only static files from a bounded artifact bundle. Never extract paths."""
import base64
import io
import json
from pathlib import PurePosixPath
import sys
import zipfile

TYPES = {".html", ".htm", ".css", ".png", ".jpeg", ".jpg", ".gif", ".webp", ".svg",
         ".woff", ".woff2", ".ttf", ".otf", ".avif"}
def unpack(data):
    files = {}
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        if len(archive.infolist()) > 512:
            raise ValueError()
        budget = 24 * 1024 * 1024
        for entry in archive.infolist():
            name = entry.filename
            path = PurePosixPath(name)
            if entry.is_dir():
                continue
            if (name != str(path) or path.is_absolute() or ".." in path.parts
                    or "\\" in name or name in files or len(name) > 512):
                raise ValueError()
            if path.suffix.lower() not in TYPES or "__MACOSX" in path.parts:
                continue
            if entry.file_size > budget:
                raise ValueError()
            raw = archive.read(entry)
            budget -= len(raw)
            files[name] = base64.b64encode(raw).decode("ascii")
    return files

if __name__ == "__main__":
    try:
        print(json.dumps(unpack(sys.stdin.buffer.read(8 * 1024 * 1024 + 1))))
    except Exception:
        sys.exit(1)
