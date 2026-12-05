use std::{
    fs::{File, OpenOptions},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

use serde_json::Value;

const POLL_BYTES: usize = 256 * 1024;
const LINE_BYTES: usize = 1024 * 1024;

pub(super) struct HistoryReader {
    path: PathBuf,
    file: File,
    offset: u64,
    carry: Vec<u8>,
    skip_line: bool,
    header: Vec<u8>,
    checkpoint: Vec<u8>,
}

fn regular(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::other("not a regular Droid history file"));
    }
    Ok(file)
}

impl HistoryReader {
    pub(super) fn open(path: PathBuf) -> std::io::Result<Self> {
        let file = regular(&path)?;
        Ok(Self {
            path,
            file,
            offset: 0,
            carry: Vec::new(),
            skip_line: false,
            header: Vec::new(),
            checkpoint: Vec::new(),
        })
    }

    pub(super) fn position(&self) -> u64 {
        self.offset
    }

    fn matches_at(&mut self, offset: u64, expected: &[u8]) -> std::io::Result<bool> {
        self.file.seek(SeekFrom::Start(offset))?;
        let mut bytes = vec![0; expected.len()];
        match self.file.read_exact(&mut bytes) {
            Ok(()) => Ok(bytes == expected),
            Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => Ok(false),
            Err(err) => Err(err),
        }
    }

    pub(super) fn read(&mut self) -> std::io::Result<(bool, Vec<Value>)> {
        let mut reset = false;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let pinned = self.file.metadata()?;
            if let Ok(current) = std::fs::symlink_metadata(&self.path)
                && (pinned.dev(), pinned.ino()) != (current.dev(), current.ino())
            {
                self.file = regular(&self.path)?;
                reset = true;
            }
        }
        if self.offset > 0 && !reset {
            let header = std::mem::take(&mut self.header);
            let checkpoint = std::mem::take(&mut self.checkpoint);
            let intact = self.file.metadata()?.len() >= self.offset
                && self.matches_at(0, &header)?
                && self.matches_at(self.offset - checkpoint.len() as u64, &checkpoint)?;
            self.header = header;
            self.checkpoint = checkpoint;
            reset = !intact;
        }
        if reset {
            self.rewind();
        }
        self.file.seek(SeekFrom::Start(self.offset))?;
        let mut bytes = Vec::new();
        (&mut self.file)
            .take(POLL_BYTES as u64)
            .read_to_end(&mut bytes)?;
        if !self.header.is_empty() {
            let header = std::mem::take(&mut self.header);
            let intact = self.matches_at(0, &header);
            self.header = header;
            if !intact? {
                self.rewind();
                return Ok((true, Vec::new()));
            }
        }
        self.offset += bytes.len() as u64;
        if !bytes.is_empty() {
            self.checkpoint = bytes[bytes.len().saturating_sub(128)..].to_vec();
        }
        let mut records = Vec::new();
        for part in bytes.split_inclusive(|byte| *byte == b'\n') {
            let complete = part.last() == Some(&b'\n');
            if self.carry.len() + part.len() > LINE_BYTES {
                self.carry.clear();
                self.skip_line = true;
            }
            if !self.skip_line {
                self.carry.extend_from_slice(part);
            }
            if complete {
                if let Ok(value) = serde_json::from_slice::<Value>(&self.carry) {
                    if self.header.is_empty() && value["type"] == "session_start" {
                        self.header.clone_from(&self.carry);
                    }
                    records.push(value);
                }
                self.carry.clear();
                self.skip_line = false;
            }
        }
        Ok((reset, records))
    }

    fn rewind(&mut self) {
        self.offset = 0;
        self.carry.clear();
        self.header.clear();
        self.checkpoint.clear();
        self.skip_line = false;
    }
}
