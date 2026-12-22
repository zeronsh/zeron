"""Optional Vulkan regression test for the local noise library after assembly."""

import json
import math
import os
import re
import sys
import unittest
from pathlib import Path

LAB = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(LAB))
from gpu_build import run, stabilize_noise

try:
    import wgpu
except ImportError:
    wgpu = None

ASSETS = Path(os.getenv("DESIGN_LAB_ASSETS", Path.home() / "Documents/dev/design-assets"))
FUNCTION = re.compile(r"\b(vec[234]|float)\s+(\w+)\s*\(([^)]*)\)\s*\{([^{}]*)\}")
FIELDS = {
    "noise",
    "vnoise",
    "valueNoise",
    "noise2",
    "vnoiseD",
    "gnoise",
    "smoothNoise",
    "vnoise1",
    "vnoise3",
    "n1",
    "seedNoise",
}


def probes(source):
    """Extract simple noise helpers and their dependencies without scene uniforms."""
    source = re.sub(r"/\*[\s\S]*?\*/|//[^\n]*", "", source)
    functions = {m[2]: m for m in FUNCTION.finditer(source)}

    def include(key, pieces):
        for dep in re.findall(r"\b(\w+)\s*\(", functions[key][4]):
            if dep in functions and dep not in pieces:
                include(dep, pieces)
        pieces[key] = functions[key][0]

    for name, match in functions.items():
        if name not in FIELDS or "floor(" not in match[4]:
            continue
        pieces = {}

        include(name, pieces)
        ty = match[3].split()[0]
        dim = {"float": 1, "vec2": 2, "vec3": 3}[ty]
        # Cross each axis separately. Keep the other coordinates inside a cell.
        values = ["0.0"] * 4
        for axis in range(dim):
            coords = ["p.x", "p.y+0.371", "p.y*0.237+0.46"][:dim]
            coords[0], coords[axis] = coords[axis], coords[0]
            args = "p.x" if dim == 1 else f"{ty}({','.join(coords)})"
            if name == "vnoise1":
                args += ",1.25"
            values[axis] = f"{name}({args})"
        for channel in [""] if match[1] == "float" else "xyzw"[: int(match[1][-1])]:
            suffix = "." + channel if channel else ""
            result = [v + suffix for v in values[:dim]] + values[dim:]
            yield (
                name + suffix,
                "\n".join(
                    [
                        "const float u_seed=0.473;",
                        *pieces.values(),
                        "vec4 probe(vec2 p){return vec4(" + ",".join(result) + ");}",
                    ]
                ),
            )


# Adjacent fragments straddle each integer boundary by +/- 1/65536.
STAGES = """
@vertex fn vs(@builtin(vertex_index) i:u32)->@builtin(position) vec4f {
    return vec4f(select(-1.,3.,i==1u),select(-1.,3.,i==2u),0.,1.);
}
@fragment fn fs(@builtin(position) p:vec4f)->@location(0) vec4f {
    let x=floor(p.x/2.)-64.+select(-1.,1.,u32(p.x)%2u==1u)/65536.;
    return probe(vec2f(x,floor(p.y)-32.));
}
"""


def jumps(device, code):
    size = (256, 64, 1)
    texture = device.create_texture(
        size=size,
        format="rgba32float",
        usage=wgpu.TextureUsage.RENDER_ATTACHMENT | wgpu.TextureUsage.COPY_SRC,
    )
    module = device.create_shader_module(code=code + STAGES)
    pipeline = device.create_render_pipeline(
        layout="auto",
        vertex={"module": module, "entry_point": "vs"},
        fragment={
            "module": module,
            "entry_point": "fs",
            "targets": [{"format": "rgba32float"}],
        },
    )
    encoder = device.create_command_encoder()
    render = encoder.begin_render_pass(
        color_attachments=[
            {
                "view": texture.create_view(),
                "load_op": "clear",
                "store_op": "store",
                "clear_value": (0, 0, 0, 0),
            }
        ]
    )
    render.set_pipeline(pipeline)
    render.draw(3)
    render.end()
    device.queue.submit([encoder.finish()])
    data = device.queue.read_texture(
        {"texture": texture}, {"bytes_per_row": 4096}, size
    ).cast("f")
    for i in range(0, len(data), 8):
        for j in range(i, i + 3):
            yield abs(data[j] - data[j + 4])


@unittest.skipUnless(
    wgpu and ASSETS.is_dir(), "requires Python wgpu and local shader assets"
)
class NoiseContinuity(unittest.TestCase):
    def test_corners(self):
        rows = json.loads((LAB / "build/renders/index.json").read_text())["shaders"]
        cases = {}
        for key, row in rows.items():
            path = next(ASSETS / p for p in row["paths"] if (ASSETS / p).is_file())
            for name, src in probes(path.read_text()):
                cases.setdefault(src, f"{key}/{name}")
        self.assertGreaterEqual(len(cases), 28)
        adapters = [
            a
            for a in wgpu.gpu.enumerate_adapters_sync()
            if a.info["backend_type"] == "Vulkan"
        ]
        if not adapters:
            self.skipTest("no Vulkan device")
        sources = stabilize_noise(list(cases))
        for adapter in adapters:
            device = adapter.request_device_sync()
            for name, src in zip(cases.values(), sources, strict=True):
                with self.subTest(gpu=adapter.info["device"], field=name):
                    code = run("#version 450\n" + src + "\nvoid main(){}")
                    diffs = list(jumps(device, code))
                    self.assertTrue(all(map(math.isfinite, diffs)))
                    self.assertLess(max(diffs), 0.001)
            print(adapter.info["device"], len(cases), "noise channels tested")


if __name__ == "__main__":
    unittest.main()
