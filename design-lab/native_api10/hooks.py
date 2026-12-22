"""Lane 10: the native layer API (render-native.md sections 2-5).

01's native.py merges these edit lists into its one rewrite per file
(`collect_hooks`), after design-lab's own edits and before lanes 32 and 31.

- crates/zgx/src/canvas.rs: `Blend`, `Layer`, `layer_support`, the
  `Draw::Layer / Mask / EndLayer` commands, recording (`begin_layer`,
  `layer_mask`, `end_layer`, `close_layers`, `has_layers`), text order
  (a layer is one unit for `layers()`), parts and culling bounds.
- crates/zgx-script: `c:layer{}`, `c:mask()`, `c:end_layer()`,
  `c:features()`; drawings end their open layers.
- crates/zgx-gpu: the exhaustive matches, and the two no-op arms the backends
  replace: `// lane10:layer-cpu` (CPU raster: content drawn unisolated, mask
  content left out) and `// lane10:layer-gpu` (detail classification).
  Neither registers support, so scripts keep their emulation until 32 and 31
  register theirs (`layer_support::register_cpu / register_gpu`).
"""
from pathlib import Path

HERE = Path(__file__).resolve().parent


def _read(name):
    return (HERE / name).read_text()


def _zgx_canvas():
    types = _read("layer_types.rs")
    methods = _read("layer_methods.rs")
    tests = _read("layer_tests.rs")
    return [
        ("/// Equal command lists preserve pixels, uploads and retained layout.\n",
         types + "/// Equal command lists preserve pixels, uploads and retained layout.\n"),
        ("    /// End the most recent clip.\n    Restore,\n",
         "    /// End the most recent clip.\n    Restore,\n"
         "    /// Begin an isolated group ([`Layer`]): what follows, until its\n"
         "    /// `EndLayer`, draws into a surface of its own, then composites.\n"
         "    Layer(Box<Layer>),\n"
         "    /// What follows in the innermost layer, until it ends, is its alpha\n"
         "    /// mask (the layer keeps what the mask covers).\n"
         "    Mask,\n"
         "    /// End the innermost layer: blur it, mask it, composite it.\n"
         "    EndLayer,\n"),
        ("    parts: Vec<CanvasPart>,\n}\nimpl TextOrder {",
         "    parts: Vec<CanvasPart>,\n"
         "    /// Whether a layer was begun ([`Canvas::has_layers`]).\n"
         "    layered: bool,\n"
         "    /// How many layers are open now ([`Canvas::layer_depth`]): 0 once a\n"
         "    /// drawing is recorded, so equal drawings stay equal.\n"
         "    open_layers: usize,\n}\nimpl TextOrder {"),
        ("        let clip = matches!(command, Draw::Clip { .. });\n"
         "        if clip || (self.order.is_none() && !self.text.is_empty()) {\n"
         "            self.order_command(clip);\n        }\n",
         "        let clip = matches!(command, Draw::Clip { .. });\n"
         "        let layer = matches!(command, Draw::Layer(_) | Draw::EndLayer);\n"
         "        if clip || layer || (self.order.is_none() && !self.text.is_empty()) {\n"
         "            self.order_command(clip, layer.then_some(matches!(command, Draw::Layer(_))));\n        }\n"),
        ("    fn order_command(&mut self, clip: bool) {\n        let order = self.order();\n"
         "        if clip {\n            order.clipped = true;\n        }\n    }\n",
         "    fn order_command(&mut self, clip: bool, layer: Option<bool>) {\n        let order = self.order();\n"
         "        if clip {\n            order.clipped = true;\n        }\n"
         "        match layer {\n"
         "            Some(true) => {\n                order.layered = true;\n                order.open_layers += 1;\n            }\n"
         "            Some(false) => order.open_layers = order.open_layers.saturating_sub(1),\n"
         "            None => {}\n        }\n    }\n"),
        ("    pub fn restore(&mut self) -> &mut Self {\n        self.push(Draw::Restore);\n        self\n    }\n",
         "    pub fn restore(&mut self) -> &mut Self {\n        self.push(Draw::Restore);\n        self\n    }\n"
         + methods),
        ("        if other.texts_transformed() {\n            self.order();\n        }\n",
         "        if other.texts_transformed() {\n            self.order();\n        }\n"
         "        if other.has_layers() {\n"
         "            // (the layers it leaves open, or closes, count from here on)\n"
         "            let net = other.commands.iter().fold(0isize, |net, command| match command {\n"
         "                Draw::Layer(_) => net + 1,\n                Draw::EndLayer => net - 1,\n                _ => net,\n            });\n"
         "            let order = self.order();\n            order.layered = true;\n"
         "            order.open_layers = (order.open_layers as isize + net).max(0) as usize;\n        }\n"),
        ("        let mut depth = 0usize;\n        let balanced = other.commands.iter().all(|command| {\n"
         "            match command {\n                Draw::Clip { .. } => depth += 1,\n"
         "                Draw::Restore if depth == 0 => return false,\n"
         "                Draw::Restore => depth -= 1,\n                _ => {}\n            }\n"
         "            true\n        }) && depth == 0;\n",
         "        // (and its layers: each ended, none closing a clip opened outside it)\n"
         "        let (mut depth, mut layers) = (0usize, Vec::new());\n"
         "        let balanced = other.commands.iter().all(|command| {\n"
         "            match command {\n                Draw::Clip { .. } => depth += 1,\n"
         "                Draw::Restore if depth == 0 || layers.last() == Some(&depth) => return false,\n"
         "                Draw::Restore => depth -= 1,\n"
         "                Draw::Layer(_) => layers.push(depth),\n"
         "                Draw::EndLayer if layers.last() != Some(&depth) => return false,\n"
         "                Draw::EndLayer => {\n                    layers.pop();\n                }\n"
         "                _ => {}\n            }\n"
         "            true\n        }) && depth == 0\n            && layers.is_empty();\n"),
        ("        let mut afters = self.texts_after().peekable();\n"
         "        for (at, command) in self.commands.iter().enumerate() {\n",
         "        let mut afters = self.texts_after().peekable();\n"
         "        // A layer is one unit for its texts: cut before it where what it\n"
         "        // can paint reaches a text under it, never inside it.\n"
         "        let reaches = self.layer_reaches();\n"
         "        let mut open_layers = 0usize;\n"
         "        for (at, command) in self.commands.iter().enumerate() {\n"
         "            let in_layer = open_layers > 0;\n"
         "            match command {\n"
         "                Draw::Layer(_) => open_layers += 1,\n"
         "                Draw::EndLayer => open_layers = open_layers.saturating_sub(1),\n"
         "                _ => {}\n            }\n"),
        ("            let Some(covered_now) = covered else { continue };\n"
         "            let Some(reach) = command_bounds(command) else {\n                continue;\n            };\n",
         "            let Some(covered_now) = covered else { continue };\n"
         "            if in_layer {\n                continue;\n            }\n"
         "            let reach = match command {\n"
         "                Draw::Layer(_) => reaches.get(at).copied().flatten(),\n"
         "                _ => command_bounds(command),\n            };\n"
         "            let Some(reach) = reach else {\n                continue;\n            };\n"),
        ("        Draw::Clip { .. } | Draw::Restore => None,\n    }\n}\n",
         "        // (a layer's reach is its content's: `Canvas::layer_reaches`)\n"
         "        Draw::Clip { .. } | Draw::Restore | Draw::Layer(_) | Draw::Mask | Draw::EndLayer => None,\n    }\n}\n"),
        ("    fn square(x: f32, y: f32) -> Path {\n        Path::rectangle(Rect::new(x, y, 10., 10.))\n    }\n",
         "    fn square(x: f32, y: f32) -> Path {\n        Path::rectangle(Rect::new(x, y, 10., 10.))\n    }\n" + tests),
    ]


def _script_canvas():
    return [
        ('        methods.add_method("restore", |_, c, ()| {\n'
         "            c.0.borrow_mut().restore();\n            Ok(())\n        });\n",
         '        methods.add_method("restore", |_, c, ()| {\n'
         "            c.0.borrow_mut().restore();\n            Ok(())\n        });\n"
         "        // Isolated groups (lane 10): `c:layer{...}` ... `c:end_layer()`, with\n"
         "        // `c:mask()` between for an alpha mask. Ask `c:features()` first: an\n"
         "        // operation a renderer doesn't draw yet reads false there.\n"
         '        methods.add_method("layer", |_, c, options: Option<Table>| {\n'
         "            let layer = layer_arg(options.as_ref())?;\n"
         "            if c.0.borrow().layer_depth() >= zgx::canvas::MAX_LAYER_DEPTH {\n"
         "                return Err(mlua::Error::runtime(format!(\n"
         "                    \"c:layer(): layers nest at most {} deep\",\n"
         "                    zgx::canvas::MAX_LAYER_DEPTH\n                )));\n            }\n"
         "            c.0.borrow_mut().begin_layer(layer);\n            Ok(())\n        });\n"
         '        methods.add_method("mask", |_, c, ()| {\n'
         "            if c.0.borrow_mut().layer_mask() {\n                Ok(())\n            } else {\n"
         '                Err(mlua::Error::runtime("c:mask(): no open c:layer(), or it has its mask"))\n'
         "            }\n        });\n"
         '        methods.add_method("end_layer", |_, c, ()| {\n'
         "            if c.0.borrow_mut().end_layer() {\n                Ok(())\n            } else {\n"
         '                Err(mlua::Error::runtime("c:end_layer(): no open c:layer()"))\n'
         "            }\n        });\n"
         '        methods.add_method("features", |lua, _, ()| layer_features(lua));\n'),
        ("pub(crate) fn install(lua: &Lua, ui: &Table) -> mlua::Result<()> {\n",
         _read("script_layer.rs") + "pub(crate) fn install(lua: &Lua, ui: &Table) -> mlua::Result<()> {\n"
         + (CPU_REGISTER if (HERE.parent / "native_cpu32" / "hooks.py").is_file() else "")),
        ("        let canvas = recorder.take::<Recorder>()?.0.into_inner();\n",
         "        let mut canvas = recorder.take::<Recorder>()?.0.into_inner();\n"
         "        canvas.close_layers();\n"),
    ]


# Lane 32's CPU compositor registers before any script reads `c:features()`
# (a headless first `ui.render_canvas` included), only where it is built in.
CPU_REGISTER = (
    "    // (lane 10) the CPU layer compositor (lane 32) says what it draws before any\n"
    "    // script asks `c:features()`; `layer_support::active()` still needs the GPU's.\n"
    "    #[cfg(not(target_arch = \"wasm32\"))]\n"
    "    zgx_gpu::canvas::register_layer_cpu();\n"
)


def _zgx_compose():
    return [
        ("        if self.raster_text {\n            Self::show_raster(scene, drawing, content);\n            return;\n        }\n",
         "        // (lane 10) A drawing with isolated layers draws its words into its\n"
         "        // raster: the CPU compositor puts each text inside its group in order\n"
         "        // and leaves it out of the drawing's own text, so no text node shows a\n"
         "        // word twice or over the group that should cover or fade it.\n"
         "        if self.raster_text || content.has_layers() {\n"
         "            if !self.raster_text && (!self.labels.nodes.is_empty() || !self.layers.is_empty()) {\n"
         "                self.labels.show(scene, root, &content, 0..0, &[], None, size);\n"
         "                self.keep(scene, 0);\n            }\n"
         "            Self::show_raster(scene, drawing, content);\n            return;\n        }\n"),
    ]


def _script_lower():
    return [
        ("                        Ok(recorder) => Some(recorder.0.into_inner()),\n",
         "                        Ok(recorder) => {\n"
         "                            let mut drawn = recorder.0.into_inner();\n"
         "                            drawn.close_layers();\n"
         "                            Some(drawn)\n                        }\n"),
    ]


# The no-op arms 32 and 31 replace (anchor on these exact lines).
CPU_STATE = "    let mut lane10_masking: Vec<bool> = Vec::new(); // lane10:layer-cpu-state\n"
CPU_ARM = (
    "            // lane10:layer-cpu (until lane 32: content unisolated, mask content left out)\n"
    "            Draw::Layer(_) => {\n                lane10_masking.push(false);\n                continue;\n            }\n"
    "            Draw::Mask => {\n                if let Some(masking) = lane10_masking.last_mut() {\n"
    "                    *masking = true;\n                }\n                continue;\n            }\n"
    "            Draw::EndLayer => {\n                lane10_masking.pop();\n                continue;\n            }\n"
)
CPU_SKIP = "        if lane10_masking.iter().any(|m| *m) {\n            continue; // lane10:layer-cpu-skip\n        }\n"
GPU_ARM = (
    "                        // lane10:layer-gpu\n"
    "                        Draw::Layer(_) | Draw::Mask | Draw::EndLayer => Feature::Control,\n"
)


def _gpu_canvas():
    return [
        ("                        Draw::Clip { .. } | Draw::Restore => Feature::Control,\n"
         "                        _ => Feature::Edge,\n",
         GPU_ARM + "                        Draw::Clip { .. } | Draw::Restore => Feature::Control,\n"
         "                        _ => Feature::Edge,\n"),
        ("            Draw::Clip { .. } | Draw::Restore => {}\n        }\n    }\n    out\n}\n",
         "            // (a layer's content is weighed command by command)\n"
         "            Draw::Clip { .. } | Draw::Restore | Draw::Layer(_) | Draw::Mask | Draw::EndLayer => {}\n"
         "        }\n    }\n    out\n}\n"),
        ("    let mut walked = 0u32;\n", CPU_STATE + "    let mut walked = 0u32;\n"),
        ("            Draw::Restore => {\n                if masks.pop().is_none() {\n",
         CPU_ARM + "            Draw::Restore => {\n                if masks.pop().is_none() {\n"),
        ("        let Some(mask) = clipped(&masks) else {\n            continue;\n        };\n",
         CPU_SKIP + "        let Some(mask) = clipped(&masks) else {\n            continue;\n        };\n"),
    ]


def _gpu_lib():
    return [
        ("                    Clip { .. } | Restore => 0,\n",
         "                    Clip { .. } | Restore | Layer(_) | Mask | EndLayer => 0,\n"),
    ]


def patches():
    return {
        ("zgx", "canvas", "rs"): _zgx_canvas(),
        ("zgx", "compose", "rs"): _zgx_compose(),
        ("zgx-script", "canvas", "rs"): _script_canvas(),
        ("zgx-script", "lower", "rs"): _script_lower(),
        ("zgx-gpu", "canvas", "rs"): _gpu_canvas(),
        ("zgx-gpu", "lib", "rs"): _gpu_lib(),
    }


FILES = {}
