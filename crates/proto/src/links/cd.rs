//! `cd` operands of exec tool commands (plan §5.5), ported from t3code
//! `cdOperands`: skip commands with `$`, backticks or globs, support
//! `sh -c "…"` (`sh|bash|zsh|dash|ksh|mksh|ash` with `-c`/`-lc`/`-c --`),
//! stop at heredocs, drop network paths. Implemented in T1a3.
