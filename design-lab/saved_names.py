"""Names stored in boards and read from imported design files and the assets folder. They are
part of the saved format: older plugins read them, so their spelling never changes."""
KEY = "pen"
PROJECTS_TABLE = "pen_projects"
MOTION_TABLE = "pen_motion"
MOTION_STEPS_TABLE = "pen_motion_steps"
CHECKS_TABLE = "pen_checks"
DEPS_FORMAT = "zeron-pen-dependencies/1"
EXT = ".pen"
EXT_WORD = "pen"
SCRIPT_GLOBAL = "pencil"
ASSET_SCHEME = "pencil://"
SAMPLER_PREFIX = "pencil:"
KIT_PREFIX = "pencil-"
# The window host's companions function and open_files option, and the picked file's field.
HOST_COMPANIONS = "pen_assets"
HOST_COMPANIONS_FIELD = "penAssets"
# The assets folder's own layout.
GUIDE_DIR = "out/skills/pen-dev"
SKILLS_DIR = "pencil/skills"


def catalog_path(rel):
    """An asset-relative path as the catalog names it: the folder's own guide folders become lab/ and skills/."""
    for old, new in ((GUIDE_DIR, "lab"), (SKILLS_DIR, "skills")):
        if rel == old or rel.startswith(old + "/"):
            return new + rel[len(old):]
    return rel


# Vu's source (pinned, read only) describes its editor by the other app's name in comments and
# notes. The build rewords them in the assembled plugin, after every patch step has matched.
_VU_RULES = [
    (r"\bpen-pop\b", "popup"),
    (r"\bpen\.dev's\b", "the reference editor's"),
    (r"\bpen\.dev\b", "the reference editor"),
    (r"\b[Pp]en's(?! (?:press|points|next|handles))\b", "the reference editor's"),
    (r"(?<![\w/.-])[Pp]en(?![\w'-]|: click| tool|\.\w)(?<!Touch / pen)", "the reference editor"),
]


def reword_vu(root, files):
    """Reword the comments of Vu's files (and its notes) in the assembled plugin at root."""
    import re
    from pathlib import Path
    rules = [(re.compile(a), b) for a, b in _VU_RULES]
    for rel in files:
        path = Path(root) / rel
        if not path.is_file() or path.suffix not in (".luau", ".md"):
            continue
        text = path.read_text()
        lines = text.split("\n")
        for i, line in enumerate(lines):
            at = 0 if path.suffix == ".md" else line.find("--")
            if at < 0 or "Lucide" in line or "icon" in line:
                continue
            head, tail = line[:at], line[at:]
            for rx, new in rules:
                tail = rx.sub(new, tail)
            lines[i] = head + tail
        new = "\n".join(lines)
        if new != text:
            path.unlink()
            path.write_text(new)
