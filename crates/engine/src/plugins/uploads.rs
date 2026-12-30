use std::collections::HashMap;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use zeron_rpc::RpcError;

use super::package;
use super::reviews::Origin;

pub const TTL: Duration = Duration::from_secs(10 * 60);
pub const PIECE: usize = 384 << 10;
const MAX: usize = 8;

struct Upload {
    origin: Origin,
    bytes: Vec<u8>,
    at: Instant,
}

#[derive(Default)]
pub struct Uploads {
    open: HashMap<String, Upload>,
}

fn failed(message: impl Into<String>) -> RpcError {
    RpcError::Failed(message.into())
}

impl Uploads {
    pub fn stage(&mut self, origin: Origin, upload: Option<&str>, data: &str) -> Result<(String, usize), RpcError> {
        self.prune();
        let piece = B64.decode(data.trim()).map_err(|_| failed("That piece of the plugin file didn't arrive whole; try again"))?;
        if piece.len() > PIECE {
            return Err(failed(format!("A piece of a plugin file is at most {PIECE} bytes")));
        }
        let id = match upload.filter(|u| !u.is_empty()) {
            Some(id) => {
                let up = self
                    .open
                    .get(id)
                    .filter(|up| up.origin == origin)
                    .ok_or_else(|| failed("That upload is gone (it waited too long); install the file again"))?;
                if (up.bytes.len() + piece.len()) as u64 > package::MAX_PACKAGE_BYTES {
                    self.open.remove(id);
                    return Err(failed("That plugin file is too big"));
                }
                id.to_owned()
            }
            None => {
                while self.open.len() >= MAX {
                    let Some(oldest) = self.open.iter().min_by_key(|(_, u)| u.at).map(|(id, _)| id.clone()) else {
                        break;
                    };
                    self.open.remove(&oldest);
                }
                let id = zeron_rpc::ipc_auth::generate_token().map_err(|e| failed(format!("Couldn't take the file: {e}")))?;
                self.open.insert(id.clone(), Upload { origin, bytes: Vec::new(), at: Instant::now() });
                id
            }
        };
        let up = self.open.get_mut(&id).expect("staged above");
        up.bytes.extend_from_slice(&piece);
        up.at = Instant::now();
        Ok((id, up.bytes.len()))
    }

    pub fn take(&mut self, origin: &Origin, upload: &str) -> Result<Vec<u8>, RpcError> {
        self.prune();
        match self.open.remove(upload) {
            Some(up) if up.origin == *origin => Ok(up.bytes),
            _ => Err(failed("That upload is gone (it waited too long); install the file again")),
        }
    }

    /// Put a previously taken upload back when installation fails due to a
    /// transient root or state unavailability error, so retrying with the same
    /// upload id succeeds once the plugins root recovers.
    pub fn restore(&mut self, upload: String, origin: Origin, bytes: Vec<u8>) {
        self.prune();
        if self.open.contains_key(&upload) {
            return;
        }
        while self.open.len() >= MAX {
            let Some(oldest) = self
                .open
                .iter()
                .min_by_key(|(_, u)| u.at)
                .map(|(id, _)| id.clone())
            else {
                break;
            };
            self.open.remove(&oldest);
        }
        self.open.insert(
            upload,
            Upload {
                origin,
                bytes,
                at: Instant::now(),
            },
        );
    }

    fn prune(&mut self) {
        self.open.retain(|_, u| u.at.elapsed() < TTL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces_add_up_for_whoever_sent_them() {
        let mut uploads = Uploads::default();
        let laptop = Origin::Peer("laptop".into());
        let (id, held) = uploads.stage(laptop.clone(), None, &B64.encode(b"hello ")).unwrap();
        assert_eq!(held, 6);
        assert!(uploads.stage(Origin::Peer("desk".into()), Some(&id), &B64.encode(b"x")).is_err());
        let (_, held) = uploads.stage(laptop.clone(), Some(&id), &B64.encode(b"world")).unwrap();
        assert_eq!(held, 11);
        assert!(uploads.take(&Origin::Local, &id).is_err(), "someone else's, and now gone");
        let (id, _) = uploads.stage(laptop.clone(), None, &B64.encode(b"again")).unwrap();
        assert_eq!(uploads.take(&laptop, &id).unwrap(), b"again");
        assert!(uploads.take(&laptop, &id).is_err(), "taken once");
    }

    #[test]
    fn a_piece_is_bounded() {
        let mut uploads = Uploads::default();
        assert!(uploads.stage(Origin::Local, None, &B64.encode(vec![0u8; PIECE + 1])).is_err());
        assert!(uploads.stage(Origin::Local, None, "not base64!").is_err());
        assert!(uploads.stage(Origin::Local, None, &B64.encode(vec![0u8; PIECE])).is_ok());
    }
}
