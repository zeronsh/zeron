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

pub fn zsp_src() -> PathBuf {
    let dir =
        std::env::var_os("ZSP_SRC").map_or_else(|| zeron().join(".opm/libs/zsp"), PathBuf::from);
    dir.canonicalize().unwrap_or_else(|e| {
        panic!(
            "{}, the zsp plugins build against: {e} (run `opm sync` in the Zeron repository, or set ZSP_SRC)",
            dir.display()
        )
    })
}

fn libs() -> &'static Path {
    static LIBS: OnceLock<PathBuf> = OnceLock::new();
    LIBS.get_or_init(|| {
        let libs = out_dir().join("libs");
        std::fs::create_dir_all(&libs).expect("target/plugin-tests/libs");
        for (name, to) in [
            ("zgx", zgx_src().join("bindings/odin/zgx")),
            ("zsp", zsp_src()),
        ] {
            let at = libs.join(name);
            let _ = std::fs::remove_file(&at);
            std::os::unix::fs::symlink(&to, &at)
                .unwrap_or_else(|e| panic!("{} links to {}: {e}", at.display(), to.display()));
        }
        libs
    })
}

fn zgx_collections() -> Vec<String> {
    let bindings = zgx_src().join("bindings/odin");
    vec![
        format!("-collection:lib={}", bindings.display()),
        format!("-collection:libs={}", libs().display()),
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
    host_checks_with(check, wasm, more, &[])
}

pub fn host_checks_with(check: &str, wasm: &Path, more: &[&str], env: &[(&str, &str)]) -> bool {
    host_checking(check, wasm, more, env)
        .wait()
        .unwrap_or_else(|e| panic!("the plugin host test runs: {e}"))
        .success()
}

pub fn host_checking(
    check: &str,
    wasm: &Path,
    more: &[&str],
    env: &[(&str, &str)],
) -> std::process::Child {
    Command::new(odin_host())
        .arg(check)
        .arg(wasm)
        .args(more)
        .envs(env.iter().copied())
        .current_dir(out_dir())
        .spawn()
        .unwrap_or_else(|e| panic!("the plugin host test runs: {e}"))
}

pub fn zspd() -> &'static Path {
    static ZSPD: OnceLock<PathBuf> = OnceLock::new();
    ZSPD.get_or_init(|| {
        let out = out_dir().join("zspd");
        let built = Command::new(odin())
            .arg("build")
            .arg(zsp_src().join("zspd"))
            .arg(format!(
                "-collection:pkg={}",
                zeron().join(".opm/pkg").display()
            ))
            .arg(format!(
                "-collection:libs={}",
                zeron().join(".opm/libs").display()
            ))
            .arg("-define:ODIN_NBIO_QUEUE_SIZE=256")
            .arg(format!("-out:{}", out.display()))
            .status()
            .unwrap_or_else(|e| panic!("{} runs: {e}", odin().display()));
        assert!(built.success(), "zspd builds");
        out
    })
}

pub struct Node {
    dir: PathBuf,
    running: Option<(
        std::process::Child,
        std::io::BufReader<std::process::ChildStdout>,
    )>,
    pub address: String,
    pub token: String,
}

impl Node {
    pub fn made(name: &str) -> Node {
        let dir = out_dir().join(name);
        let _ = std::fs::remove_dir_all(&dir);
        let made = Command::new(zspd())
            .arg("create")
            .arg(&dir)
            .output()
            .unwrap_or_else(|e| panic!("zspd runs: {e}"));
        assert!(
            made.status.success(),
            "zspd makes a space: {}",
            String::from_utf8_lossy(&made.stderr)
        );
        let token = format!("plugin-test-{}", std::process::id());
        std::fs::write(dir.join("token"), &token).expect("the node's token");
        let free = std::net::TcpListener::bind("127.0.0.1:0").expect("a free port");
        let address = format!("ws://{}", free.local_addr().expect("its address"));
        Node {
            dir,
            running: None,
            address,
            token,
        }
    }

    pub fn start(name: &str) -> Node {
        let mut node = Node::made(name);
        node.run();
        node
    }

    pub fn run(&mut self) {
        use std::io::BufRead;
        let listen = self.address.trim_start_matches("ws://");
        let mut child = Command::new(zspd())
            .arg("run")
            .arg(&self.dir)
            .arg(format!("--listen={listen}"))
            .arg("--no-udp")
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap_or_else(|e| panic!("zspd runs: {e}"));
        let mut line = String::new();
        let mut said = std::io::BufReader::new(child.stdout.take().expect("zspd's output"));
        said.read_line(&mut line)
            .expect("zspd says where it listens");
        if !line.contains(&format!("listening on {}", self.address)) {
            let _ = child.kill();
            panic!(
                "zspd said {line:?}, not that it listens on {}",
                self.address
            );
        }
        self.running = Some((child, said));
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        if let Some((mut child, _)) = self.running.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}
