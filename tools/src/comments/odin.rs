use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use super::Comments;

const TOKENIZER: &str = include_str!("../../odin-comments/main.odin");

const PROJECT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/..");

pub struct Odin {
    program: OnceLock<Result<PathBuf, String>>,
}

fn output(command: &mut Command) -> Result<Vec<u8>, String> {
    let ran = command.output().map_err(|error| format!("{command:?}: {error}"))?;
    if !ran.status.success() {
        return Err(format!("{command:?}: {}", String::from_utf8_lossy(&ran.stderr).trim()));
    }
    Ok(ran.stdout)
}

fn build() -> Result<PathBuf, String> {
    let compiler = String::from_utf8_lossy(&output(Command::new("opm").args(["toolchain", "which"]).current_dir(PROJECT))?)
        .trim()
        .to_owned();
    let mut hasher = DefaultHasher::new();
    (&compiler, TOKENIZER).hash(&mut hasher);
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let dir = exe.parent().ok_or("x has no directory")?;
    let name = format!("odin-comments-{:016x}", hasher.finish());
    let program = dir.join(&name);
    if !program.exists() {
        let package = dir.join(format!("{name}-src"));
        write_package(&package)?;
        output(Command::new(&compiler).arg("build").arg(&package).arg(format!("-out:{}", program.display())))?;
    }
    Ok(program)
}

fn write_package(package: &Path) -> Result<(), String> {
    std::fs::create_dir_all(package).map_err(|error| error.to_string())?;
    std::fs::write(package.join("main.odin"), TOKENIZER).map_err(|error| error.to_string())
}

impl Odin {
    pub fn new() -> Self {
        Self { program: OnceLock::new() }
    }

    pub fn comments(&self, text: &str) -> Comments {
        let program = self.program.get_or_init(build).clone()?;
        let mut child = Command::new(&program)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| error.to_string())?;
        let mut stdin = child.stdin.take().ok_or("no stdin")?;
        let source = text.as_bytes().to_vec();
        let writer = std::thread::spawn(move || stdin.write_all(&source));
        let ran = child.wait_with_output().map_err(|error| error.to_string())?;
        writer.join().map_err(|_| "writing to the Odin tokenizer panicked")?.map_err(|error| error.to_string())?;
        if !ran.status.success() {
            return Err(String::from_utf8_lossy(&ran.stderr).trim().to_owned());
        }
        String::from_utf8_lossy(&ran.stdout)
            .lines()
            .map(|line| {
                let (start, end) = line.split_once(' ').ok_or("the Odin tokenizer said something else")?;
                Ok(start.parse::<usize>().map_err(|error| error.to_string())?..end.parse::<usize>().map_err(|error| error.to_string())?)
            })
            .collect()
    }
}
