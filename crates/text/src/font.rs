use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use rustc_hash::FxBuildHasher;
use rustybuzz::Feature;
use rustybuzz::ttf_parser::{self, Tag};

static NEXT_BOOK_ID: AtomicU64 = AtomicU64::new(1);

fn next_book_id() -> u64 {
    NEXT_BOOK_ID.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FaceId(pub u16);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct StyleId(pub u16);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StyleOptions {
    pub letter_spacing: f32,
    pub ligatures: bool,
}

impl Default for StyleOptions {
    fn default() -> Self {
        Self {
            letter_spacing: 0.0,
            ligatures: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style {
    pub face: FaceId,
    pub size: f32,
    pub options: StyleOptions,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FontMetrics {
    pub ascent: f32,
    pub descent: f32,
    pub line_gap: f32,
    pub cap_height: f32,
    pub x_height: f32,
}

impl FontMetrics {
    pub fn line_height(&self) -> f32 {
        self.ascent + self.descent + self.line_gap
    }
}

pub trait FallbackMeasurer: Send + Sync {
    fn measure(&self, style: StyleId, text: &str) -> f32;

    fn measure_run(&self, style: StyleId, text: &str, advances: &mut Vec<f32>) -> bool {
        let _ = (style, text, advances);
        false
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FontError {
    Parse,
    TooManyFaces,
}

impl fmt::Display for FontError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FontError::Parse => f.write_str("font data could not be parsed"),
            FontError::TooManyFaces => f.write_str("too many faces registered"),
        }
    }
}

impl std::error::Error for FontError {}

pub(crate) struct FaceData {
    pub(crate) hb: rustybuzz::Face<'static>,
    pub(crate) upem: f32,
    pub(crate) ascii: u128,
    pub(crate) bmp: Box<[u64; 1024]>,
}

impl FaceData {
    #[inline]
    pub(crate) fn covers(&self, c: char) -> bool {
        let u = c as u32;
        if (0x20..0x80).contains(&u) {
            return self.ascii & (1u128 << u) != 0;
        }
        if u < 0x10000 {
            return self.bmp[u as usize / 64] & (1u64 << (u % 64)) != 0;
        }
        self.hb.glyph_index(c).is_some()
    }
}

pub(crate) struct StyleData {
    pub(crate) style: Style,
    pub(crate) scale: f32,
    pub(crate) features: Box<[Feature]>,
}

type StyleKey = (u16, u32, u32, bool);

pub struct FontBook {
    id: u64,
    faces: Vec<FaceData>,
    styles: Vec<StyleData>,
    interned: HashMap<StyleKey, StyleId, FxBuildHasher>,
    fallback: Option<Arc<dyn FallbackMeasurer>>,
}

impl Default for FontBook {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for FontBook {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FontBook")
            .field("faces", &self.faces.len())
            .field("styles", &self.styles.len())
            .field("fallback", &self.fallback.is_some())
            .finish()
    }
}

impl FontBook {
    pub fn new() -> Self {
        Self {
            id: next_book_id(),
            faces: Vec::new(),
            styles: Vec::new(),
            interned: HashMap::default(),
            fallback: None,
        }
    }

    pub fn add_face(&mut self, data: Vec<u8>) -> Result<FaceId, FontError> {
        if self.faces.len() >= u16::MAX as usize {
            return Err(FontError::TooManyFaces);
        }
        ttf_parser::Face::parse(&data, 0).map_err(|_| FontError::Parse)?;
        self.add_static_face(Box::leak(data.into_boxed_slice()))
    }

    pub fn add_static_face(&mut self, data: &'static [u8]) -> Result<FaceId, FontError> {
        if self.faces.len() >= u16::MAX as usize {
            return Err(FontError::TooManyFaces);
        }
        let hb = rustybuzz::Face::from_slice(data, 0).ok_or(FontError::Parse)?;
        let upem = hb.units_per_em() as f32;
        let mut ascii = 0u128;
        for u in 0x20u32..0x7F {
            if let Some(c) = char::from_u32(u)
                && hb.glyph_index(c).is_some()
            {
                ascii |= 1u128 << u;
            }
        }
        let mut bmp = Box::new([0u64; 1024]);
        if let Some(cmap) = hb.tables().cmap {
            for sub in cmap.subtables {
                if !sub.is_unicode() {
                    continue;
                }
                sub.codepoints(|u| {
                    if u < 0x10000
                        && let Some(c) = char::from_u32(u)
                        && hb.glyph_index(c).is_some()
                    {
                        bmp[u as usize / 64] |= 1u64 << (u % 64);
                    }
                });
            }
        }
        if hb.glyph_index('\u{FFFF}').is_some() {
            bmp[1023] |= 1 << 63;
        }
        let id = FaceId(self.faces.len() as u16);
        self.faces.push(FaceData {
            hb,
            upem,
            ascii,
            bmp,
        });
        Ok(id)
    }

    pub fn face_postscript_name(&self, face: FaceId) -> Option<String> {
        let face = &self.faces.get(face.0 as usize)?.hb;
        face.names().into_iter().find_map(|name| {
            (name.name_id == ttf_parser::name_id::POST_SCRIPT_NAME)
                .then(|| name.to_string())
                .flatten()
        })
    }

    pub fn add_style(&mut self, face: FaceId, size: f32, opts: StyleOptions) -> StyleId {
        let face_data = self
            .faces
            .get(face.0 as usize)
            .expect("add_style: unknown FaceId");
        let key = (
            face.0,
            size.to_bits(),
            opts.letter_spacing.to_bits(),
            opts.ligatures,
        );
        if let Some(&id) = self.interned.get(&key) {
            return id;
        }
        assert!(self.styles.len() < u16::MAX as usize, "too many styles");
        let features: Box<[Feature]> = if opts.ligatures {
            Box::new([])
        } else {
            Box::new([
                Feature::new(Tag::from_bytes(b"liga"), 0, ..),
                Feature::new(Tag::from_bytes(b"clig"), 0, ..),
            ])
        };
        let id = StyleId(self.styles.len() as u16);
        self.styles.push(StyleData {
            style: Style {
                face,
                size,
                options: opts,
            },
            scale: size / face_data.upem,
            features,
        });
        self.interned.insert(key, id);
        id
    }

    pub fn style(&self, id: StyleId) -> &Style {
        &self.style_data(id).style
    }

    pub fn style_count(&self) -> usize {
        self.styles.len()
    }

    pub fn metrics(&self, id: StyleId) -> FontMetrics {
        let sd = self.style_data(id);
        let face = &self.face_data(sd.style.face).hb;
        let s = sd.scale;
        FontMetrics {
            ascent: face.ascender() as f32 * s,
            descent: -(face.descender() as f32) * s,
            line_gap: face.line_gap() as f32 * s,
            cap_height: face.capital_height().unwrap_or(0) as f32 * s,
            x_height: face.x_height().unwrap_or(0) as f32 * s,
        }
    }

    pub fn set_fallback(&mut self, m: Arc<dyn FallbackMeasurer>) {
        self.fallback = Some(m);
        self.id = next_book_id();
    }

    pub(crate) fn id(&self) -> u64 {
        self.id
    }

    #[inline]
    pub(crate) fn style_data(&self, id: StyleId) -> &StyleData {
        self.styles
            .get(id.0 as usize)
            .expect("StyleId not from this FontBook")
    }

    #[inline]
    pub(crate) fn face_data(&self, id: FaceId) -> &FaceData {
        &self.faces[id.0 as usize]
    }

    #[inline]
    pub(crate) fn fallback(&self) -> Option<&dyn FallbackMeasurer> {
        self.fallback.as_deref()
    }
}
