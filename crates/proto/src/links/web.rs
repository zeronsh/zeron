//! Web link validation and classification (plan §7b): `validate` (no
//! credentials, whitespace, `\`, control characters or bad `%XX`), 
//! `loopback_port` (localhost, 127.0.0.1, `[::1]`, 0.0.0.0, `*.localhost`),
//! `classify_scheme` (web / mail / editor-file / zeron-route / unknown).
//! Implemented in T1a3.
