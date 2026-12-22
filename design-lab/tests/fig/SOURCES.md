# Real .fig fixtures

`real_test.luau` reads ten files saved by Figma (file versions 20 to 106) from
the test data of fig2sketch, a Figma to Sketch converter:

- Repository: https://github.com/sketch-hq/fig2sketch, folder `tests/data/`
- Commit: `bc7b84716d4f200ade6dcb18768cdecb2d44dc8f`
- License: MIT, "Copyright (c) 2022 Sketch B.V. and contributors"

The files are not part of this repository. `real_fixtures.py DIR OUT --fetch`
fetches any that are missing from that commit (512 KiB cap per file, 528 KiB in
all) and checks every file against the sha256 pinned in the script. `run.sh`
runs the test when `FIG_REAL_DIR` names the folder holding them.

The test's expectations follow fig2sketch's own integration tests for the same
files (`tests/integration/test_structure.py`, `test_corners.py`,
`test_sections.py`, `test_stacks_wrap.py`), as far as Design Lab can show them.
