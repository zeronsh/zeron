"""Copy the ZGX shell for the Design Lab launcher.

Design Lab's side of the shell (the Designs button, a board beside its chat, /zdesign and
review comments) is part of apps/zgx/ui: screens/panel/board.luau and feedback.luau,
with their calls in the panel and the composer.
"""
import shutil
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent


def build():
    ui = HERE.parent / "apps/zgx/ui"
    if not (ui / "screens/panel/board.luau").is_file():
        raise ValueError("apps/zgx/ui has no screens/panel/board.luau")
    dest = HERE / "build/ui"
    dest.parent.mkdir(exist_ok=True)
    builtin = dest.parent / "plugins-builtin"
    shutil.copytree(ui.parent / "plugins-builtin", builtin, dirs_exist_ok=True)
    with tempfile.TemporaryDirectory(dir=dest.parent) as td:
        tmp = Path(td) / "ui"
        shutil.copytree(ui, tmp, symlinks=True)
        if dest.exists():
            shutil.rmtree(dest)
        tmp.rename(dest)


if __name__ == "__main__":
    build()
