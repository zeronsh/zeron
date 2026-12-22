// Design Lab files (lane 03): what ui.file_info, ui.write_file's guard,
// ui.write_companion and ui.reveal_file do on disk, for files the person
// picked. No mlua here, so the rules are tested on their own
// (design-lab/tests/file_io_test.sh).
pub(crate) mod lab_files {
    use std::fs;
    use std::io::Write as _;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    pub(crate) const COMPANION_LIMIT: usize = 64 << 20;

    #[derive(Debug, Clone, PartialEq)]
    pub(crate) struct Info {
        pub exists: bool,
        pub size: u64,
        /// Milliseconds since the epoch.
        pub modified: f64,
        pub readonly: bool,
    }

    fn said(path: &Path, e: std::io::Error) -> String {
        format!("{}: {e}", path.display())
    }

    fn millis(meta: &fs::Metadata) -> f64 {
        meta.modified()
            .ok()
            .and_then(|at| at.duration_since(std::time::SystemTime::UNIX_EPOCH).ok())
            .map_or(0., |at| at.as_secs_f64() * 1000.)
    }

    fn readonly(meta: &fs::Metadata) -> bool {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            meta.permissions().mode() & 0o222 == 0
        }
        #[cfg(not(unix))]
        {
            meta.permissions().readonly()
        }
    }

    pub(crate) fn info(path: &Path) -> Result<Info, String> {
        match fs::metadata(path) {
            Ok(meta) if meta.is_dir() => Err(format!("{}: Is a directory (os error 21)", path.display())),
            Ok(meta) => Ok(Info { exists: true, size: meta.len(), modified: millis(&meta), readonly: readonly(&meta) }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Ok(Info { exists: false, size: 0, modified: 0., readonly: false })
            }
            Err(e) => Err(said(path, e)),
        }
    }

    /// What a guarded write expects to find before it replaces the file.
    #[derive(Debug, Clone, PartialEq)]
    pub(crate) enum Expect {
        Any,
        Absent,
        Stat { size: Option<u64>, modified: Option<f64> },
    }

    fn check(path: &Path, expect: &Expect) -> Result<Option<fs::Metadata>, String> {
        let meta = match fs::metadata(path) {
            Ok(meta) => Some(meta),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(said(path, e)),
        };
        let changed = || Err(format!("{}: changed on disk", path.display()));
        match (expect, &meta) {
            (Expect::Absent, Some(_)) => return changed(),
            (Expect::Stat { .. }, None) => return changed(),
            (Expect::Stat { size, modified }, Some(meta)) => {
                if size.is_some_and(|s| s != meta.len()) {
                    return changed();
                }
                if modified.is_some_and(|m| (m - millis(meta)).abs() >= 1.) {
                    return changed();
                }
            }
            _ => {}
        }
        if let Some(meta) = &meta {
            if meta.is_dir() {
                return Err(format!("{}: Is a directory (os error 21)", path.display()));
            }
            if readonly(meta) {
                return Err(format!("{}: read-only file", path.display()));
            }
        }
        Ok(meta)
    }

    fn sync_dir(dir: &Path) {
        #[cfg(unix)]
        if let Ok(d) = fs::File::open(dir) {
            let _ = d.sync_all();
        }
        #[cfg(not(unix))]
        let _ = dir;
    }

    static WRITES: AtomicU64 = AtomicU64::new(0);

    fn temporary(dir: &Path, name: &str) -> PathBuf {
        dir.join(format!(".{name}.zgx-write-{}-{}", std::process::id(), WRITES.fetch_add(1, Ordering::Relaxed)))
    }

    /// `bytes` over `path`, whole or not at all: a temporary file beside it
    /// (synced, given the old file's permissions), the guard checked again
    /// just before the rename, then the folder synced. Never a read-only
    /// file, and never a link: what it leads to was not what the person
    /// picked, and replacing the link would silently break it.
    pub(crate) fn replace(path: &Path, bytes: &[u8], expect: &Expect) -> Result<(), String> {
        if fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink()) {
            return Err(format!("{}: is a symbolic link", path.display()));
        }
        let target = path.to_path_buf();
        let old = check(&target, expect)?;
        let dir = match target.parent() {
            Some(d) if !d.as_os_str().is_empty() => d.to_path_buf(),
            _ => PathBuf::from("."),
        };
        let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).ok_or_else(|| format!("{}: not a file name", path.display()))?;
        let temp = temporary(&dir, &name);
        let written = (|| -> Result<(), String> {
            let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&temp).map_err(|e| said(path, e))?;
            file.write_all(bytes).map_err(|e| said(path, e))?;
            file.sync_all().map_err(|e| said(path, e))?;
            if let Some(old) = &old {
                fs::set_permissions(&temp, old.permissions()).map_err(|e| said(path, e))?;
            }
            // Another app may have saved while we wrote.
            check(&target, expect)?;
            fs::rename(&temp, &target).map_err(|e| said(path, e))
        })();
        if written.is_err() {
            let _ = fs::remove_file(&temp);
        } else {
            sync_dir(&dir);
        }
        written
    }

    const FOLDERS: [&str; 4] = ["images", "shaders", "scripts", "fonts"];

    /// `images|shaders|scripts|fonts/<name>`, or why not.
    pub(crate) fn companion_path(rel: &str) -> Result<(&str, &str), String> {
        let rel = rel.strip_prefix("./").unwrap_or(rel);
        let refused = || Err(format!("{rel}: not a project asset path"));
        let Some((dir, name)) = rel.split_once('/') else { return refused() };
        if !FOLDERS.contains(&dir)
            || name.is_empty()
            || name.len() > 255
            || name.starts_with('.')
            || name.contains(['/', '\\', ':'])
            || name.chars().any(char::is_control)
        {
            return refused();
        }
        Ok((dir, name))
    }

    /// A new asset beside a picked design file. Never replaces a file (`already
    /// exists`), never follows a link, never leaves the .the format's folder.
    pub(crate) fn companion(doc_file: &Path, rel: &str, bytes: &[u8]) -> Result<(), String> {
        if bytes.len() > COMPANION_LIMIT {
            return Err(format!("{rel}: too large ({} MiB at most)", COMPANION_LIMIT >> 20));
        }
        let (dir, name) = companion_path(rel)?;
        let base = match doc_file.parent() {
            Some(d) if !d.as_os_str().is_empty() => d.to_path_buf(),
            _ => PathBuf::from("."),
        };
        let folder = base.join(dir);
        match fs::symlink_metadata(&folder) {
            Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => {
                return Err(format!("{dir}: not a plain folder beside the file"));
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                fs::create_dir(&folder).map_err(|e| format!("{dir}: {e}"))?;
            }
            Err(e) => return Err(format!("{dir}: {e}")),
        }
        let target = folder.join(name);
        if fs::symlink_metadata(&target).is_ok() {
            return Err(format!("{rel}: already exists"));
        }
        let temp = temporary(&folder, name);
        let written = (|| -> Result<(), String> {
            let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&temp).map_err(|e| format!("{rel}: {e}"))?;
            file.write_all(bytes).map_err(|e| format!("{rel}: {e}"))?;
            file.sync_all().map_err(|e| format!("{rel}: {e}"))?;
            // A link refuses an existing name: no overwrite, even racing another writer.
            match fs::hard_link(&temp, &target) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(format!("{rel}: already exists")),
                // A file system without links: the check above stands.
                Err(_) => fs::rename(&temp, &target).map_err(|e| format!("{rel}: {e}")),
            }
        })();
        let _ = fs::remove_file(&temp);
        if written.is_ok() {
            sync_dir(&folder);
        }
        written
    }

    /// `file://` and the path, its bytes outside the unreserved set escaped.
    pub(crate) fn file_uri(path: &Path) -> String {
        let mut out = String::from("file://");
        for b in path.to_string_lossy().bytes() {
            if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
                out.push(b as char);
            } else {
                out.push_str(&format!("%{b:02X}"));
            }
        }
        out
    }

    /// Shows `path` selected in the file manager, else opens its folder.
    pub(crate) fn reveal(path: &Path) -> Result<(), String> {
        use std::process::{Command, Stdio};
        let quiet = |c: &mut Command| {
            c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        };
        #[cfg(target_os = "macos")]
        {
            let mut c = Command::new("open");
            c.arg("-R").arg(path);
            quiet(&mut c);
            return c.status().map_err(|e| e.to_string()).and_then(|s| if s.success() { Ok(()) } else { Err("open -R failed".into()) });
        }
        #[cfg(target_os = "windows")]
        {
            let mut c = Command::new("explorer");
            c.arg(format!("/select,{}", path.display()));
            quiet(&mut c);
            return c.spawn().map(|_| ()).map_err(|e| e.to_string());
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            let mut c = Command::new("dbus-send");
            c.args(["--session", "--print-reply", "--dest=org.freedesktop.FileManager1", "--type=method_call",
                "/org/freedesktop/FileManager1", "org.freedesktop.FileManager1.ShowItems"])
                .arg(format!("array:string:{}", file_uri(path)))
                .arg("string:");
            quiet(&mut c);
            if c.status().is_ok_and(|s| s.success()) {
                return Ok(());
            }
            let folder = path.parent().unwrap_or(Path::new("."));
            let mut o = Command::new("xdg-open");
            o.arg(folder);
            quiet(&mut o);
            o.spawn().map(|_| ()).map_err(|e| format!("{}: {e}", folder.display()))
        }
    }

    /// The most dropped paths one drop makes readable.
    pub(crate) const DROP_LIMIT: usize = 64;

    /// Of the paths a person dropped on a plugin's `on_file_drop`, the ones the
    /// plugin may then read and write as picked files: regular files (a link
    /// counts when it ends at one; `replace` still refuses to write through it),
    /// each once, at most `DROP_LIMIT`. Folders, devices, sockets, pipes and
    /// missing paths stay unreadable, and nothing beside a dropped file is ever
    /// added, so a drop never opens a folder or its neighbours.
    pub(crate) fn droppable(paths: &[PathBuf]) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = Vec::new();
        for path in paths {
            if out.len() >= DROP_LIMIT {
                break;
            }
            if !path.is_absolute() || out.contains(path) {
                continue;
            }
            if fs::metadata(path).is_ok_and(|meta| meta.is_file()) {
                out.push(path.clone());
            }
        }
        out
    }

    #[cfg(all(test, unix))]
    mod tests {
        use super::*;
        include!("saved_names.rs");

        fn dir(name: &str) -> PathBuf {
            let base = std::env::var_os("LAB_FILES_TEST_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
            let d = base.join(format!("lab-files-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&d);
            fs::create_dir_all(&d).unwrap();
            d
        }

        fn leftovers(d: &Path) -> Vec<String> {
            fs::read_dir(d).unwrap().filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.contains("zgx-write")).collect()
        }

        #[test]
        fn drops_make_only_the_dropped_regular_files_readable() {
            let d = dir("drop");
            let f = d.join(format!("a.{DESIGN_FILE_EXT}"));
            let sibling = d.join("secret.txt");
            fs::write(&f, "{}").unwrap();
            fs::write(&sibling, "x").unwrap();
            let sub = d.join("folder");
            fs::create_dir_all(&sub).unwrap();
            fs::write(sub.join(format!("inside.{DESIGN_FILE_EXT}")), "{}").unwrap();
            let link = d.join(format!("link.{DESIGN_FILE_EXT}"));
            std::os::unix::fs::symlink(&f, &link).unwrap();
            let dangling = d.join(format!("gone.{DESIGN_FILE_EXT}"));
            std::os::unix::fs::symlink(d.join("nowhere"), &dangling).unwrap();
            let got = droppable(&[
                f.clone(),
                f.clone(),
                sub.clone(),
                PathBuf::from("/dev/null"),
                d.join(format!("missing.{DESIGN_FILE_EXT}")),
                PathBuf::from(format!("relative.{DESIGN_FILE_EXT}")),
                dangling,
                link.clone(),
            ]);
            assert_eq!(got, vec![f.clone(), link]);
            assert!(!got.contains(&sibling), "a neighbour is never added");
            assert!(!got.iter().any(|p| p.starts_with(&sub)), "a folder opens nothing inside it");
            let many: Vec<PathBuf> = (0..DROP_LIMIT + 5)
                .map(|i| {
                    let p = d.join(format!("m{i}.png"));
                    fs::write(&p, "x").unwrap();
                    p
                })
                .collect();
            assert_eq!(droppable(&many).len(), DROP_LIMIT);
        }

        #[test]
        fn info_reports_missing_files_and_stats() {
            let d = dir("info");
            let f = d.join(format!("a.{DESIGN_FILE_EXT}"));
            assert_eq!(info(&f).unwrap().exists, false);
            fs::write(&f, "abc").unwrap();
            let i = info(&f).unwrap();
            assert!(i.exists && i.size == 3 && i.modified > 0. && !i.readonly);
            assert!(info(&d).unwrap_err().contains("os error 21"));
        }

        #[test]
        fn replace_writes_whole_files_and_keeps_permissions() {
            use std::os::unix::fs::PermissionsExt as _;
            let d = dir("replace");
            let f = d.join(format!("a.{DESIGN_FILE_EXT}"));
            replace(&f, b"one", &Expect::Absent).unwrap();
            assert_eq!(fs::read(&f).unwrap(), b"one");
            fs::set_permissions(&f, fs::Permissions::from_mode(0o640)).unwrap();
            let i = info(&f).unwrap();
            replace(&f, b"two", &Expect::Stat { size: Some(i.size), modified: Some(i.modified) }).unwrap();
            assert_eq!(fs::read(&f).unwrap(), b"two");
            assert_eq!(fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o640);
            assert!(leftovers(&d).is_empty());
        }

        #[test]
        fn replace_refuses_external_changes() {
            let d = dir("guard");
            let f = d.join(format!("a.{DESIGN_FILE_EXT}"));
            fs::write(&f, "mine").unwrap();
            let i = info(&f).unwrap();
            fs::write(&f, "theirs, longer").unwrap();
            let e = replace(&f, b"new", &Expect::Stat { size: Some(i.size), modified: Some(i.modified) }).unwrap_err();
            assert!(e.contains("changed on disk"), "{e}");
            assert_eq!(fs::read(&f).unwrap(), b"theirs, longer");
            let e = replace(&f, b"new", &Expect::Absent).unwrap_err();
            assert!(e.contains("changed on disk"));
            fs::remove_file(&f).unwrap();
            let e = replace(&f, b"new", &Expect::Stat { size: Some(4), modified: None }).unwrap_err();
            assert!(e.contains("changed on disk"));
            assert!(leftovers(&d).is_empty());
        }

        #[test]
        fn interrupted_writes_leave_the_original_whole() {
            use std::os::unix::fs::PermissionsExt as _;
            let d = dir("interrupted");
            let f = d.join(format!("a.{DESIGN_FILE_EXT}"));
            fs::write(&f, "the last good file").unwrap();
            // an earlier run died between writing its temporary and the rename
            let stale = d.join(format!(".a.{DESIGN_FILE_EXT}.zgx-write-1-0"));
            fs::write(&stale, "half a fi").unwrap();
            assert_eq!(fs::read(&f).unwrap(), b"the last good file", "the original is untouched by a dead write");
            // the next write uses its own temporary, replaces the file whole and leaves the stale one alone
            let i = info(&f).unwrap();
            replace(&f, b"the new file", &Expect::Stat { size: Some(i.size), modified: Some(i.modified) }).unwrap();
            assert_eq!(fs::read(&f).unwrap(), b"the new file");
            assert_eq!(fs::read(&stale).unwrap(), b"half a fi", "another write's temporary is not ours to take");
            fs::remove_file(&stale).unwrap();
            // a write that cannot finish (no room for the temporary): the file stays whole, nothing is left behind
            fs::set_permissions(&d, fs::Permissions::from_mode(0o555)).unwrap();
            let e = replace(&f, b"never written", &Expect::Any);
            fs::set_permissions(&d, fs::Permissions::from_mode(0o755)).unwrap();
            assert!(e.unwrap_err().contains("ermission denied"));
            assert_eq!(fs::read(&f).unwrap(), b"the new file");
            assert!(leftovers(&d).is_empty());
        }

        #[test]
        fn replace_refuses_read_only_files() {
            use std::os::unix::fs::PermissionsExt as _;
            let d = dir("readonly");
            let f = d.join(format!("a.{DESIGN_FILE_EXT}"));
            fs::write(&f, "keep").unwrap();
            fs::set_permissions(&f, fs::Permissions::from_mode(0o444)).unwrap();
            let e = replace(&f, b"new", &Expect::Any).unwrap_err();
            assert!(e.contains("read-only"), "{e}");
            assert_eq!(fs::read(&f).unwrap(), b"keep");
            assert!(info(&f).unwrap().readonly);
            fs::set_permissions(&f, fs::Permissions::from_mode(0o644)).unwrap();
        }

        #[test]
        fn replace_refuses_links() {
            let d = dir("link");
            let real = d.join(format!("real.{DESIGN_FILE_EXT}"));
            fs::write(&real, "old").unwrap();
            let link = d.join(format!("link.{DESIGN_FILE_EXT}"));
            std::os::unix::fs::symlink(&real, &link).unwrap();
            assert!(replace(&link, b"new", &Expect::Any).unwrap_err().contains("symbolic link"));
            assert!(fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
            assert_eq!(fs::read(&real).unwrap(), b"old");
        }

        #[test]
        fn replace_reports_missing_folders() {
            let d = dir("nofolder");
            let e = replace(&d.join(format!("gone/a.{DESIGN_FILE_EXT}")), b"x", &Expect::Any).unwrap_err();
            assert!(e.contains("os error 2"), "{e}");
        }

        #[test]
        fn companions_stay_in_project_folders_and_never_overwrite() {
            let d = dir("companion");
            let doc_file = d.join(format!("a.{DESIGN_FILE_EXT}"));
            fs::write(&doc_file, "{}").unwrap();
            companion(&doc_file, "images/p.png", b"png").unwrap();
            assert_eq!(fs::read(d.join("images/p.png")).unwrap(), b"png");
            companion(&doc_file, "./fonts/Inter.ttf", b"ttf").unwrap();
            let e = companion(&doc_file, "images/p.png", b"other").unwrap_err();
            assert!(e.contains("already exists"));
            assert_eq!(fs::read(d.join("images/p.png")).unwrap(), b"png");
            for bad in ["../x.png", "images/../x.png", "images/.x", "other/x.png", "images/a/b.png", "images", "/etc/x", "images/a:b"] {
                assert!(companion(&doc_file, bad, b"x").is_err(), "{bad}");
            }
            assert!(leftovers(&d.join("images")).is_empty());
        }

        #[test]
        fn unicode_and_nested_project_paths() {
            let d = dir("unicode").join("Ünïcode проект").join("глубже");
            fs::create_dir_all(&d).unwrap();
            let doc_file = d.join("дизайн карта ✓design file");
            // a whole write, guarded, in a Unicode folder
            replace(&doc_file, "{}".as_bytes(), &Expect::Absent).unwrap();
            let i = info(&doc_file).unwrap();
            replace(&doc_file, "{\"v\":2}".as_bytes(), &Expect::Stat { size: Some(i.size), modified: Some(i.modified) }).unwrap();
            assert_eq!(fs::read_to_string(&doc_file).unwrap(), "{\"v\":2}");
            assert!(leftovers(&d).is_empty());
            // Unicode companion names are fine; nesting and escapes never are
            companion(&doc_file, "images/фото.png", b"png").unwrap();
            companion(&doc_file, "fonts/Шрифт Regular.ttf", b"ttf").unwrap();
            assert_eq!(fs::read(d.join("images/фото.png")).unwrap(), b"png");
            for bad in ["images/sub/deep.png", "fonts/../../x.ttf", "images/\u{202e}gnp.exe/x", "images/a\u{0}b.png", "шрифты/x.ttf"] {
                assert!(companion(&doc_file, bad, b"x").is_err(), "{bad}");
            }
            assert!(!d.join("images/sub").exists());
            assert!(file_uri(&doc_file).starts_with("file:///") && !file_uri(&doc_file).contains(' '));
        }

        #[test]
        fn companions_refuse_linked_folders() {
            let d = dir("companion-link");
            let outside = dir("companion-outside");
            let doc_file = d.join(format!("a.{DESIGN_FILE_EXT}"));
            fs::write(&doc_file, "{}").unwrap();
            std::os::unix::fs::symlink(&outside, d.join("images")).unwrap();
            assert!(companion(&doc_file, "images/p.png", b"x").unwrap_err().contains("not a plain folder"));
            assert!(fs::read_dir(&outside).unwrap().next().is_none());
            fs::write(d.join("shaders"), "a file").unwrap();
            assert!(companion(&doc_file, "shaders/s.glsl", b"x").is_err());
        }

        #[test]
        fn file_uris_escape_reserved_bytes() {
            assert_eq!(file_uri(Path::new(&format!("/home/u/My File #1.{DESIGN_FILE_EXT}"))), format!("file:///home/u/My%20File%20%231.{DESIGN_FILE_EXT}"));
            assert_eq!(file_uri(Path::new(&format!("/a/é.{DESIGN_FILE_EXT}"))), format!("file:///a/%C3%A9.{DESIGN_FILE_EXT}"));
        }
    }
}
