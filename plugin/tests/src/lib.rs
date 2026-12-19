use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

pub fn zeron() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("the Zeron repository")
}

pub fn zgx_src() -> PathBuf {
    let Some(dir) = std::env::var_os("ZGX_SRC") else {
        panic!(
            "ZGX_SRC names no zgx checkout: set it to the zgx whose examples and Odin tests run as plugins here"
        );
    };
    PathBuf::from(dir)
        .canonicalize()
        .expect("ZGX_SRC, a zgx checkout")
}

fn odin() -> PathBuf {
    std::env::var_os("ODIN").map_or_else(|| PathBuf::from("odin"), PathBuf::from)
}

fn zgx_foreign() -> PathBuf {
    std::env::var_os("ZGX_FOREIGN").map_or_else(
        || zgx_src().join("bindings/odin/zgx/foreign"),
        PathBuf::from,
    )
}

pub fn out_dir() -> PathBuf {
    let dir = zeron().join("target/plugin-tests");
    std::fs::create_dir_all(&dir).expect("target/plugin-tests");
    dir
}

fn zgx_collections() -> Vec<String> {
    let bindings = zgx_src().join("bindings/odin");
    vec![
        format!("-collection:lib={}", bindings.display()),
        format!("-collection:libs={}", bindings.display()),
    ]
}

fn odin_build(package: &Path, out: &Path, args: &[String]) {
    let built = Command::new(odin())
        .arg("build")
        .arg(package)
        .args(zgx_collections())
        .args(args)
        .arg(format!("-out:{}", out.display()))
        .status()
        .unwrap_or_else(|e| panic!("{} runs: {e}", odin().display()));
    assert!(built.success(), "{} builds", package.display());
}

pub fn plugin(name: &str, package: &Path, args: &[String]) -> PathBuf {
    let out = out_dir().join(format!("{name}.wasm"));
    let mut all = vec!["-target:wasi_wasm64p32".to_string()];
    all.extend_from_slice(args);
    odin_build(package, &out, &all);
    out
}

fn odin_host() -> &'static Path {
    static HOST: OnceLock<PathBuf> = OnceLock::new();
    HOST.get_or_init(|| {
        let staticlib = zeron().join("target/release/libzeron_plugin_host.a");
        assert!(
            staticlib.exists(),
            "no {}: build it with `cargo build --release -p zeron-plugin-host`",
            staticlib.display()
        );
        let foreign = zgx_foreign();
        let shared = foreign.join("zgx/linux-amd64/shared");
        let out = out_dir().join("plugin-host-test");
        odin_build(
            &zeron().join("plugin/tests/host"),
            &out,
            &[
                "-define:ZGX_SHARED=true".to_string(),
                format!("-collection:foreign={}", foreign.display()),
                format!("-extra-linker-flags:-Wl,-rpath,{}", shared.display()),
            ],
        );
        out
    })
}

pub fn host_checks(check: &str, wasm: &Path, more: &[&str]) -> bool {
    Command::new(odin_host())
        .arg(check)
        .arg(wasm)
        .args(more)
        .current_dir(out_dir())
        .status()
        .unwrap_or_else(|e| panic!("the plugin host test runs: {e}"))
        .success()
}
