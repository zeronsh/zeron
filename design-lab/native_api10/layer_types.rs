/// How a layer composites onto what is under it: the W3C compositing and
/// blending modes, and Skia's `Plus` (the format's `linearDodge`). Colours blend
/// premultiplied in the target's encoded (sRGB) space, as the reference editor, Skia and CSS do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Blend {
    /// Source over.
    #[default]
    Normal,
    /// The darker of the two.
    Darken,
    /// The product: darkens.
    Multiply,
    /// Darkens the backdrop to reflect the source.
    ColorBurn,
    /// The lighter of the two.
    Lighten,
    /// The inverse of multiplying the inverses: lightens.
    Screen,
    /// Brightens the backdrop to reflect the source.
    ColorDodge,
    /// Skia's Plus: the sum, clamped.
    Plus,
    /// Multiply or screen, by the backdrop.
    Overlay,
    /// A softer hard light.
    SoftLight,
    /// Multiply or screen, by the source.
    HardLight,
    /// The absolute difference.
    Difference,
    /// A softer difference.
    Exclusion,
    /// The source's hue with the backdrop's saturation and luminosity.
    Hue,
    /// The source's saturation with the backdrop's hue and luminosity.
    Saturation,
    /// The source's hue and saturation with the backdrop's luminosity.
    Color,
    /// The source's luminosity with the backdrop's hue and saturation.
    Luminosity,
}
impl Blend {
    /// Every mode, in Design Lab's order (`render.md`, composite.luau `MODES`).
    pub const ALL: [Blend; 17] = [
        Blend::Normal,
        Blend::Darken,
        Blend::Multiply,
        Blend::ColorBurn,
        Blend::Lighten,
        Blend::Screen,
        Blend::ColorDodge,
        Blend::Plus,
        Blend::Overlay,
        Blend::SoftLight,
        Blend::HardLight,
        Blend::Difference,
        Blend::Exclusion,
        Blend::Hue,
        Blend::Saturation,
        Blend::Color,
        Blend::Luminosity,
    ];
    /// Its name as scripts write it.
    pub fn name(self) -> &'static str {
        match self {
            Blend::Normal => "normal",
            Blend::Darken => "darken",
            Blend::Multiply => "multiply",
            Blend::ColorBurn => "colorBurn",
            Blend::Lighten => "lighten",
            Blend::Screen => "screen",
            Blend::ColorDodge => "colorDodge",
            Blend::Plus => "plus",
            Blend::Overlay => "overlay",
            Blend::SoftLight => "softLight",
            Blend::HardLight => "hardLight",
            Blend::Difference => "difference",
            Blend::Exclusion => "exclusion",
            Blend::Hue => "hue",
            Blend::Saturation => "saturation",
            Blend::Color => "color",
            Blend::Luminosity => "luminosity",
        }
    }
    /// The mode a name gives: Design Lab's names, the format's spellings (`light`,
    /// `linearDodge`, and `linearBurn`, which the reference editor draws as multiply) and
    /// CSS's kebab-case ones.
    pub fn from_name(name: &str) -> Option<Blend> {
        let found = match name {
            "light" => Blend::Lighten,
            "linearDodge" | "plus-lighter" | "plusLighter" => Blend::Plus,
            "linearBurn" => Blend::Multiply,
            "color-burn" => Blend::ColorBurn,
            "color-dodge" => Blend::ColorDodge,
            "soft-light" => Blend::SoftLight,
            "hard-light" => Blend::HardLight,
            _ => return Blend::ALL.into_iter().find(|b| b.name() == name),
        };
        Some(found)
    }
    /// Whether each channel blends on its own (all but hue, saturation,
    /// color and luminosity).
    pub fn separable(self) -> bool {
        !matches!(
            self,
            Blend::Hue | Blend::Saturation | Blend::Color | Blend::Luminosity
        )
    }
}

/// An isolated group (the format's and Skia's `saveLayer`): what is drawn between
/// [`Draw::Layer`] and its [`Draw::EndLayer`] goes into a transparent surface
/// of its own, which is then blurred, masked and composited onto what is
/// under it, through the clips open outside it.
#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    /// 0 to 1: multiplies the finished layer.
    pub opacity: f32,
    /// How the finished layer composites onto its backdrop.
    pub blend: Blend,
    /// A Gaussian's sigma, in canvas units, blurring the finished layer
    /// (layer blur); 0 for none. Scripts write CSS's blur, twice it.
    pub blur: f32,
    /// A Gaussian's sigma: above 0 the layer starts as what is under it,
    /// blurred, inside `clip` (background blur), and its content draws over that.
    pub backdrop_blur: f32,
    /// The layer's shape for the backdrop (nonzero rule); `None`: its bounds.
    pub clip: Option<Path>,
    /// What its content can reach before blur, as a hint for culling and
    /// for sizing its surface (backends may ignore it); `None`: its commands'.
    pub bounds: Option<Rect>,
}
impl Default for Layer {
    fn default() -> Self {
        Self {
            opacity: 1.,
            blend: Blend::Normal,
            blur: 0.,
            backdrop_blur: 0.,
            clip: None,
            bounds: None,
        }
    }
}
impl Layer {
    /// Whether compositing it changes nothing by itself: opaque, normal, no
    /// blur (a mask still does).
    pub fn is_plain(&self) -> bool {
        self.opacity >= 1.
            && self.blend == Blend::Normal
            && self.blur <= 0.
            && self.backdrop_blur <= 0.
    }
    /// What it can paint, from what its content reaches (`content`, before
    /// blur): grown three blur sigmas, and with a backdrop blur its backdrop
    /// shape too. `None`: nothing.
    pub fn reach(&self, content: Option<Rect>) -> Option<Rect> {
        let content = self.bounds.or(content);
        let blurred = content.map(|r| r.expand(3. * self.blur.max(0.)));
        if self.backdrop_blur > 0. {
            let shape = self.clip.as_ref().map(path_bounds).or(content);
            return match (blurred, shape) {
                (Some(a), Some(b)) => Some(a.union(b)),
                (a, b) => a.or(b),
            };
        }
        blurred
    }
}

/// How deep layers may nest: recorders refuse a deeper one (`c:layer`).
pub const MAX_LAYER_DEPTH: usize = 64;

/// The innermost layer open while recording ([`Canvas::end_layer`]).
struct OpenLayer {
    /// Clips opened in it (since its mask, once masked) still open.
    clips: usize,
    masked: bool,
}

/// Which layer operations a backend really draws. Each path registers what
/// it handles; scripts are told an operation is supported
/// (`c:features()`) only when every path does, so a canvas drawn by either
/// renderer looks the same and a script keeps its own emulation otherwise.
/// Nothing registers by default: the API alone claims nothing.
pub mod layer_support {
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    /// Isolated groups with opacity.
    pub const LAYER: u32 = 1;
    /// Every [`super::Blend`] mode.
    pub const BLEND: u32 = 2;
    /// Layer blur.
    pub const BLUR: u32 = 4;
    /// Background (backdrop) blur.
    pub const BACKDROP: u32 = 8;
    /// Alpha masks ([`super::Draw::Mask`]).
    pub const MASK: u32 = 16;
    /// Every operation.
    pub const ALL: u32 = LAYER | BLEND | BLUR | BACKDROP | MASK;
    static CPU: AtomicU32 = AtomicU32::new(0);
    static GPU: AtomicU32 = AtomicU32::new(0);
    /// The CPU raster (exports, screenshots, tiles) draws these.
    pub fn register_cpu(bits: u32) {
        CPU.fetch_or(bits & ALL, Relaxed);
    }
    /// The GPU paths draw these, or hand canvases using them to the CPU raster.
    pub fn register_gpu(bits: u32) {
        GPU.fetch_or(bits & ALL, Relaxed);
    }
    /// What every path draws.
    pub fn active() -> u32 {
        CPU.load(Relaxed) & GPU.load(Relaxed)
    }
    /// (tests) forget what was registered.
    #[doc(hidden)]
    pub fn reset() {
        CPU.store(0, Relaxed);
        GPU.store(0, Relaxed);
    }
}

