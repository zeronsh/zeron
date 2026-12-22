// Reuse premultiplied pixels across tiles, zooms and repeated images.
// ImageData IDs are immutable and unique. Never hold the cache mutex
// while decoding or converting, and bound both bytes and metadata.
fn lab_rgba(image: &ImageData, pixels: &[u8]) -> Arc<Vec<u8>> {
    const LIMIT: usize = 64 << 20;
    type Entry = (u64, Arc<Vec<u8>>);
    static CACHE: OnceLock<Mutex<std::collections::VecDeque<Entry>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    let id = image.id();
    let keep = (4096..=LIMIT / 2).contains(&pixels.len());
    if keep {
        let mut q = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = q.iter().position(|v| v.0 == id) {
            let hit = q.remove(i).unwrap();
            let bytes = hit.1.clone();
            q.push_back(hit);
            return bytes;
        }
    }
    let mut data = pixels.to_vec();
    for p in data.as_chunks_mut::<4>().0 {
        let alpha = u16::from(p[3]);
        if alpha != 255 {
            for channel in &mut p[..3] {
                *channel = ((u16::from(*channel) * alpha + 127) / 255) as u8;
            }
        }
    }
    let bytes = Arc::new(data);
    if keep {
        let mut q = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(hit) = q.iter().find(|v| v.0 == id) {
            return hit.1.clone();
        }
        let mut size = bytes.len() + q.iter().map(|v| v.1.len()).sum::<usize>();
        while size > LIMIT || q.len() >= 256 {
            size -= q.pop_front().unwrap().1.len();
        }
        q.push_back((id, bytes.clone()));
    }
    bytes
}
