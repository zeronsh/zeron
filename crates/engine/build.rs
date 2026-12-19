//! Build-time metadata embedded in `zeron-engine`:
//! - `ZERON_GIT_COMMIT`: short git commit hash (or `"unknown"` outside a checkout)
//! - `ZERON_BUILTIN_PLUGINS_DIGEST`: canonical SHA-256 digest of the repository's
//!   packaged `apps/zgx/plugins-builtin/` tree (with `apps/zgx/plugins-sdk/zeron.luau`
//!   substituted as each plugin's `zeron.luau`, excluding dot-named entries — matching
//!   `scripts/package-{zgx-macos.sh,linux.sh,windows.ps1}`), used by the engine to
//!   authenticate `package-manifest.json` before auto-trusting built-in plugins.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn main() {
    let commit = std::process::Command::new("git")
        .args(["rev-parse", "--short=12", "HEAD"])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".into());
    println!("cargo:rustc-env=ZERON_GIT_COMMIT={commit}");

    let manifest_dir = PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR must be set"),
    );
    let repo_root = manifest_dir
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf);
    let (builtin_digest, builtin_ids) = repo_root
        .as_deref()
        .and_then(compute_builtin_plugins_metadata)
        .unwrap_or_default();
    println!("cargo:rustc-env=ZERON_BUILTIN_PLUGINS_DIGEST={builtin_digest}");
    println!("cargo:rustc-env=ZERON_BUILTIN_PLUGIN_IDS={builtin_ids}");

    // (Run again only when this script or the packaged built-in plugin inputs
    // change: the build's own time is the executable's, read as it runs.)
    println!("cargo:rerun-if-changed=build.rs");
}

fn compute_builtin_plugins_metadata(repo_root: &Path) -> Option<(String, String)> {
    let builtins_root = repo_root.join("apps/zgx/plugins-builtin");
    let sdk_path = repo_root.join("apps/zgx/plugins-sdk/zeron.luau");
    println!("cargo:rerun-if-changed={}", builtins_root.display());
    println!("cargo:rerun-if-changed={}", sdk_path.display());

    let sdk_bytes = std::fs::read(&sdk_path).ok()?;
    let sdk_sha256 = sha256_hex(&sdk_bytes);

    let mut inventory: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    let entries = std::fs::read_dir(&builtins_root).ok()?;
    for entry in entries {
        let entry = entry.ok()?;
        let name = entry.file_name().into_string().ok()?;
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let meta = std::fs::symlink_metadata(&path).ok()?;
        if !meta.file_type().is_dir() {
            continue;
        }
        println!("cargo:rerun-if-changed={}", path.display());
        let mut files = BTreeMap::new();
        collect_plugin_files(&path, "", &mut files)?;
        // Every packaging script overlays the canonical SDK at `<plugin>/zeron.luau`.
        files.insert("zeron.luau".to_owned(), sdk_sha256.clone());
        inventory.insert(name, files);
    }
    if inventory.is_empty() {
        return None;
    }

    let mut hasher = Sha256::new();
    hasher.update(b"zeron-builtins-v1\n");
    for (plugin_id, files) in &inventory {
        for (rel_path, digest_hex) in files {
            hasher.update(&(plugin_id.len() as u64).to_le_bytes());
            hasher.update(plugin_id.as_bytes());
            hasher.update(&(rel_path.len() as u64).to_le_bytes());
            hasher.update(rel_path.as_bytes());
            hasher.update(&(digest_hex.len() as u64).to_le_bytes());
            hasher.update(digest_hex.as_bytes());
        }
    }
    let ids = inventory
        .keys()
        .cloned()
        .collect::<Vec<_>>()
        .join(",");
    Some((to_hex(&hasher.finalize()), ids))
}

fn collect_plugin_files(
    dir: &Path,
    prefix: &str,
    out: &mut BTreeMap<String, String>,
) -> Option<()> {
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries {
        let entry = entry.ok()?;
        let name = entry.file_name().into_string().ok()?;
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let meta = std::fs::symlink_metadata(&path).ok()?;
        let rel = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        if meta.file_type().is_dir() {
            println!("cargo:rerun-if-changed={}", path.display());
            collect_plugin_files(&path, &rel, out)?;
        } else if meta.file_type().is_file() {
            println!("cargo:rerun-if-changed={}", path.display());
            let bytes = std::fs::read(&path).ok()?;
            out.insert(rel, sha256_hex(&bytes));
        } else {
            // Symlinks or special files are never valid packaged built-ins.
            return None;
        }
    }
    Some(())
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    to_hex(&h.finalize())
}

fn to_hex(bytes: &[u8; 32]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

/// Minimal FIPS 180-4 SHA-256 for build.rs (avoids extra build-dependencies).
struct Sha256 {
    state: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total_len: u64,
}

impl Sha256 {
    const H0: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
        0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];

    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];

    fn new() -> Self {
        Self {
            state: Self::H0,
            buf: [0u8; 64],
            buf_len: 0,
            total_len: 0,
        }
    }

    fn update(&mut self, mut data: &[u8]) {
        self.total_len = self.total_len.wrapping_add(data.len() as u64);
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                self.compress(&block);
                self.buf_len = 0;
            }
        }
        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            self.compress(&block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buf[..data.len()].copy_from_slice(data);
            self.buf_len = data.len();
        }
    }

    fn finalize(mut self) -> [u8; 32] {
        let bit_len = self.total_len.wrapping_mul(8);
        self.buf[self.buf_len] = 0x80;
        self.buf_len += 1;
        if self.buf_len > 56 {
            for b in &mut self.buf[self.buf_len..64] {
                *b = 0;
            }
            let block = self.buf;
            self.compress(&block);
            self.buf_len = 0;
        }
        for b in &mut self.buf[self.buf_len..56] {
            *b = 0;
        }
        self.buf[56..64].copy_from_slice(&bit_len.to_be_bytes());
        let block = self.buf;
        self.compress(&block);
        let mut out = [0u8; 32];
        for (i, &word) in self.state.iter().enumerate() {
            out[i * 4..(i + 1) * 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(Self::K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
        self.state[4] = self.state[4].wrapping_add(e);
        self.state[5] = self.state[5].wrapping_add(f);
        self.state[6] = self.state[6].wrapping_add(g);
        self.state[7] = self.state[7].wrapping_add(h);
    }
}
