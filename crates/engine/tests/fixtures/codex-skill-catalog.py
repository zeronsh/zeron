#!/usr/bin/env python3
import json
import sys
from pathlib import Path

assert sys.argv[1:] == ["app-server"]
for line in sys.stdin:
    request = json.loads(line)
    if request["method"] == "initialized":
        continue
    if request["method"] == "initialize":
        result = {}
    else:
        assert request["method"] == "skills/list"
        cwd = Path.cwd()
        assert request["params"]["cwds"] == [str(cwd)]
        assert request["params"]["forceReload"]
        skills = [
            {"name": path.parent.name, "path": str(path)}
            for path in cwd.glob(".agents/skills/*/SKILL.md")
        ]
        result = {"data": [{"cwd": str(cwd), "skills": skills}]}
    print(json.dumps({"id": request["id"], "result": result}), flush=True)
