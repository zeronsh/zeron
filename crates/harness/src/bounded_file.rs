use std::io::Read;
use std::path::Path;

pub fn read(path: &Path, max: u64) -> std::io::Result<Vec<u8>> {
    let (file, len) = open(path, max)?;
    let mut bytes = Vec::with_capacity(len.min(usize::MAX as u64) as usize);
    file.take(max.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max {
        return Err(too_large());
    }
    Ok(bytes)
}

/// Opens `path` as a regular file no larger than `max` bytes, reads up to
/// `header_len` initial bytes, and invokes `classify(&head)` to decide whether
/// the rest of the file should be read into memory.
///
/// Returns `Ok(None)` when `classify` returns `None`, without reading the rest
/// of the file. Re-checks `max` while reading so a file that grows after `open`
/// still fails with [`std::io::ErrorKind::FileTooLarge`].
pub fn read_if_header<T>(
    path: &Path,
    max: u64,
    header_len: usize,
    classify: impl FnOnce(&[u8]) -> Option<T>,
) -> std::io::Result<Option<(T, Vec<u8>)>> {
    let (mut file, len) = open(path, max)?;
    let probe_len = header_len.min(max.min(usize::MAX as u64) as usize);
    let mut head = Vec::with_capacity(probe_len.min(len.min(usize::MAX as u64) as usize));
    (&mut file).take(probe_len as u64).read_to_end(&mut head)?;
    let Some(tag) = classify(&head) else {
        return Ok(None);
    };
    let mut bytes = Vec::with_capacity((len.min(usize::MAX as u64) as usize).max(head.len()));
    bytes.extend_from_slice(&head);
    let remaining = max.saturating_sub(bytes.len() as u64);
    file.take(remaining.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max {
        return Err(too_large());
    }
    Ok(Some((tag, bytes)))
}

pub fn read_to_string(path: &Path, max: u64) -> std::io::Result<String> {
    String::from_utf8(read(path, max)?)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))
}

pub fn open(path: &Path, max: u64) -> std::io::Result<(std::fs::File, u64)> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY);
    }
    let file = options.open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    if meta.len() > max {
        return Err(too_large());
    }
    Ok((file, meta.len()))
}

fn too_large() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::FileTooLarge, "file too large")
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn read_promptly(path: &Path, max: u64) -> std::io::Result<Vec<u8>> {
        let path = path.to_path_buf();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(read(&path, max));
        });
        rx.recv_timeout(Duration::from_secs(5))
            .expect("the read hung")
    }

    #[test]
    fn a_regular_file_within_the_limit_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.json");
        std::fs::write(&path, b"{}").unwrap();
        assert_eq!(read(&path, 2).unwrap(), b"{}");
        assert_eq!(
            read(&path, 1).unwrap_err().kind(),
            std::io::ErrorKind::FileTooLarge
        );
        let link = dir.path().join("link.json");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert_eq!(read(&link, 16).unwrap(), b"{}");
        assert_eq!(
            read(&dir.path().join("missing"), 16).unwrap_err().kind(),
            std::io::ErrorKind::NotFound
        );
    }

    #[test]
    fn a_symlink_to_dev_zero_is_refused_promptly() {
        let dir = tempfile::tempdir().unwrap();
        let link = dir.path().join(".mcp.json");
        std::os::unix::fs::symlink("/dev/zero", &link).unwrap();
        let started = Instant::now();
        let err = read_promptly(&link, 1024 * 1024).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn a_fifo_is_refused_without_waiting_for_a_writer() {
        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("settings.json");
        let c_path = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
        let err = read_promptly(&fifo, 1024).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
    }

    #[test]
    fn read_if_header_skips_unmatched_and_oversized_files() {
        let dir = tempfile::tempdir().unwrap();

        let png = dir.path().join("ok.png");
        let png_bytes = b"\x89PNG\r\n\x1a\n0123456789payload";
        std::fs::write(&png, png_bytes).unwrap();
        let (tag, bytes) = read_if_header(&png, 1024, 12, |head| {
            head.starts_with(b"\x89PNG").then_some("image/png")
        })
        .unwrap()
        .unwrap();
        assert_eq!(tag, "image/png");
        assert_eq!(bytes, png_bytes);

        let text = dir.path().join("notes.txt");
        std::fs::write(&text, vec![b'a'; 4096]).unwrap();
        let mut seen_header_len = 0;
        let skipped = read_if_header(&text, 8192, 12, |head| {
            seen_header_len = head.len();
            head.starts_with(b"\x89PNG").then_some("image/png")
        })
        .unwrap();
        assert!(skipped.is_none());
        assert_eq!(seen_header_len, 12);

        let huge = dir.path().join("huge.bin");
        let file = std::fs::File::create(&huge).unwrap();
        file.set_len(2 * 1024 * 1024 * 1024).unwrap();
        drop(file);
        let err = read_if_header(&huge, 5 * 1024 * 1024, 12, |_| Some(())).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::FileTooLarge);

        let zero = dir.path().join("zero.png");
        std::os::unix::fs::symlink("/dev/zero", &zero).unwrap();
        let err = read_if_header(&zero, 5 * 1024 * 1024, 12, |_| Some(())).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
    }
}
