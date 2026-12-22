"""Translate trusted local library GLSL into ZGX shaders at assembly time."""

import json
import re
import subprocess
from pathlib import Path

HERE = Path(__file__).resolve().parent
COMPILER = HERE / "build/compiler/debug/lab-wgsl"
UNIFORM = re.compile(r"(?:(/\*\*(?:(?!\*/)[\s\S])*\*/)\s*)?uniform\s+(\w+)\s+(\w+)\s*;")
CHECK = """
struct LayerInput { color:vec4f,p:vec2f,size:vec2f,time:f32,scale:f32,params:array<vec4f,4>,radii:vec4f }
struct FillInput { p:vec2f,size:vec2f,time:f32,scale:f32,params:array<vec4f,4> }
var<private> zgx_readable:vec4f;
fn zgx_sample(p:vec2f)->vec4f {return vec4f(p,0.,1.);}
fn zgx_backdrop(p:vec2f)->vec4f {return vec4f(p,0.,1.);}
"""


def run(source, *flags):
    p = subprocess.run(
        [COMPILER, *flags], text=True, input=source, check=False, capture_output=True
    )
    if p.returncode:
        raise ValueError(p.stderr[:240])
    return p.stdout


def reference_uv(src):
    # Frost divides its sample position by aspect before looking it up.
    for expr, local in (
        ("back(vec2(0.004))", "height"),
        ("texture2D(u_backdrop, vec2(0.004)).rgb", "uv"),
    ):
        if expr in src:
            return expr, local
    return None


def stabilize_noise(sources):
    """Use the same GLSL lowering as the headless renderer, once per build."""
    result = subprocess.run(
        ["node", HERE / "shaders/lib/noise.cjs"],
        input=json.dumps(sources),
        text=True,
        stdout=subprocess.PIPE,
        check=True,
    )
    return json.loads(result.stdout)


def compile_one(src, row, name):
    shape = row["kind"] == "Shape"
    # The gallery smooths the heated tips and limits the hue excursion.
    if name == "heated-shapes":
        src = src.replace("1.0-abs(x)/len", "1.0-sqrt(x*x+0.0025)/sqrt(len*len+0.0025)")
        src = src.replace(
            "col=palette(col)*u_exposure;",
            """vec3 toned=toHSV(palette(col));
            float hue=toHSV(u_color).x;
            toned.x=hue+clamp(fract(toned.x-hue+0.5)-0.5,-0.045,0.085);
            col=fromHSV(toned)*u_exposure;""",
        )
    if shape:
        # Keep the gallery's antialiased falloff through a stroke centre.
        src = src.replace("glen > 1e-5 ? g / glen : vec2(0.0)", "g / max(glen, 0.52)")
    neighbors = (
        shape and len(re.findall(r"texture(?:2D)?\(\s*u_(?:shape|sdf)\s*,", src)) > 1
    )
    if neighbors:
        src = re.sub(r"textureSize\(u_(?:sdf|shape),\s*0\)", "ivec2(1536,864)", src)
    image = row["kind"] == "Image"
    # These shaders classify foreground against a single backdrop texel.
    # A clipped compositor copy cannot supply it after the camera pans.
    reference = reference_uv(src) if image else None
    if reference:
        src = src.replace(reference[0], "labReference")
    fields = {}
    samplers = []

    def uniform(m):
        doc, typ, k = m.groups()
        if typ == "sampler2D":
            samplers.append(k)
            return ""
        match = re.search(r"@default\s+([^@*\n]+)", doc or "")
        val = match[1].strip() if match else "0"
        if k not in ("u_resolution", "u_time", "u_mouse"):
            if typ not in ["float", "int", "vec2", "vec3", "vec4"]:
                raise ValueError(typ)
            fields[k] = [typ, val]
        return f"{typ} {k};"

    code = UNIFORM.sub(uniform, src)
    code = re.sub(r"precision\s+\w+\s+\w+\s*;", "", code)
    code = code.replace("gl_FragColor", "labOut").replace("gl_FragCoord", "labCoord")
    prefix = "#version 450\nvec4 labOut;vec4 labCoord;\n"
    if reference:
        prefix += "vec3 labReference;\n"
    for sampler in samplers:
        fn = "labField" if sampler in ("u_shape", "u_sdf") else "labBackdrop"
        code = re.sub(r"texture(?:2D)?\(\s*" + sampler + r"\s*,", fn + "(", code)
        if "vec4 " + fn not in prefix:
            prefix += "vec4 " + fn + "(vec2 uv){return vec4(uv,0.,1.);}\n"
    out = run(prefix + code)
    layer = image or shape
    out = re.sub(r"\blayer\(", "labLayer(", out)
    out = out.replace("fn main(", "fn labRun(")
    out = re.sub(
        r"fn labBackdrop\(.*?\n}",
        """var<private> labBounds:vec4f;
fn labBackdrop(uv:vec2f)->vec4f {
 let p = vec2f(uv.x,1.-uv.y)*labSize;
 return zgx_backdrop(clamp(p,labBounds.xy,labBounds.zw));
}""",
        out,
        flags=re.DOTALL,
    )
    out = re.sub(
        r"fn labField\(.*?\n}",
        """fn labField(uv:vec2f)->vec4f { return labMask; }""",
        out,
        flags=re.DOTALL,
    )
    if shape:
        out += """
var<private> labContour:bool;
fn labDepth(v:f32)->f32 {
 return select(v*64.,exp2(v*log2(65.))-1.,labContour);
}
"""
    if neighbors:
        # Input coordinates are bottom-up in the library. ZGX samples
        # the retained mask in local, cropped logical pixels.
        out = out.replace(
            "return labMask;",
            """
 let p = (vec2f(uv.x,1.-uv.y)-labCrop.xy)/labCrop.zw;
 let s = zgx_sample(p*labSize);
 return select(vec4f(0.),vec4f(labDepth(s.r),s.gb*2.-1.,s.a),s.a>0.);
""",
        )
        out += "\nvar<private> labCrop:vec4f;\n"
    out += "\nvar<private> labSize:vec2f;\nvar<private> labMask:vec4f;\n"
    out += (
        "fn layer(ip:LayerInput)->vec4f {\n"
        if layer
        else "fn fill(ip:FillInput)->vec4f {\n"
    )
    out += """labSize=ip.size;
 let uv=ip.p/ip.size;
 let rect=ip.params[1];
 let st=rect.xy+uv*rect.zw;
"""
    resolution = "vec2f(768.,432.)"
    if image:
        # Use document points for all distances and the true aspect ratio.
        # ip.size is the on-screen size and varies with camera zoom.
        resolution = "max(ip.params[2].xy,vec2f(1.))"
    out += f""" let labResolution={resolution};
 labCoord=vec4f(vec2f(st.x,1.-st.y)*labResolution,0.,1.);
"""
    if "var<private> labBounds" in out:
        # The pinned ZGX compositor exposes the visible read rectangle in
        # layer points. Stay inside its edge so linear interpolation can't
        # pull adjacent canvas chrome or a neighbouring frame into the blur.
        out += """let mid=(zgx_readable.xy+zgx_readable.zw)*0.5;
 let inset=vec2f(1.5/ip.scale);
 labBounds=vec4f(min(mid,zgx_readable.xy+inset),max(mid,zgx_readable.zw-inset));
"""
    if reference:
        out += """labReference=zgx_sample(labSize*0.5).rgb;
"""
    if neighbors:
        out += "labCrop=rect;\n"
    if shape:
        out += """if(ip.color.a<0.001){return vec4f(0.);}
 labContour=ip.params[3].z>0.5;
 let maskPixels=max(ip.params[3].xy*rect.zw,vec2f(1.));
 let pitch=ip.size/maskPixels;
 let density=min(pitch.x,pitch.y)*ip.scale;
 let contrast=select(1.,clamp(density*2.,1.,32.),labContour);
 let coverage=clamp((ip.color.a-0.5)*contrast+0.5,0.,1.);
 if(coverage<=0.){return vec4f(0.);}
 // Average the quantized bevel and normals separately from the outline.
 // Keep the tap spacing in mask space so highlights don't swim on zoom.
 var material=ip.color.rgb;
 if(density>1.){
   let dx=vec2f(pitch.x*0.66,0.);
   let dy=vec2f(0.,pitch.y*0.66);
   let l=zgx_sample(ip.p-dx);
   let r=zgx_sample(ip.p+dx);
   let t=zgx_sample(ip.p-dy);
   let b=zgx_sample(ip.p+dy);
   let soft=(l.rgb*l.a+r.rgb*r.a+t.rgb*t.a+b.rgb*b.a+material*2.)/(l.a+r.a+t.a+b.a+2.);
   material=mix(material,soft,smoothstep(1.,2.,density));
 }
 labMask=vec4f(labDepth(material.r),material.gb*2.-1.,coverage);
"""
    for key, val in [
        ("u_time", "ip.time*ip.params[0].x+ip.params[0].y"),
        ("u_resolution", "labResolution"),
        ("u_mouse", "labResolution*0.5"),
    ]:
        if f"var<private> {key}:" in out:
            out += f"{key}={val};\n"
    for k, (typ, _) in fields.items():
        var = k + "_" if k[-1].isdigit() else k
        if f"var<private> {var}:" not in out:
            raise ValueError(k)
        out += f"{var}=LAB_{k};\n"
    out += (
        "labRun();\nreturn vec4f(labOut.rgb,labOut.a*ip.params[0].z"
        + ("*coverage" if shape else "")
        + ");\n}\n"
    )
    probe = out
    for k, (typ, _) in fields.items():
        probe = probe.replace(
            "LAB_" + k + ";",
            ({"float": "0.", "int": "0"}.get(typ, typ + "f(0.)")) + ";",
        )
    run(CHECK + probe, "check")
    return out, fields, reference and reference[1]


def build(root, assets, shaders):
    target = HERE / "build/compiler"
    subprocess.run(
        [
            "cargo",
            "build",
            "--quiet",
            "--locked",
            "-j",
            "4",
            "--manifest-path",
            HERE / "gpu/Cargo.toml",
            "--target-dir",
            target,
        ],
        check=True,
    )
    ids = {}
    work = root / "tab/gpu_src"
    work.mkdir(exist_ok=True)
    candidates = []
    for name, row in shaders.items():
        if not row["motion"] or name == "gasfire":
            continue
        if row["kind"] == "Image" and row["inputs"]["text"]:
            continue
        path = next((assets / v for v in row["paths"] if (assets / v).is_file()), None)
        if path is None:
            continue
        candidates.append((name, row, path))
    sources = stabilize_noise([path.read_text() for _, _, path in candidates])
    for (name, row, _), src in zip(candidates, sources, strict=True):
        try:
            source, fields, reference = compile_one(src, row, name)
        except ValueError as e:
            print("fallback", name, str(e)[:108])
            continue
        if "]=]" in source:
            continue
        # Compact defaults and preset uniforms. No runtime shader document source.
        key = "soft-shape" if name == "soft-shape-original" else name
        (work / (key + ".luau")).write_text(
            "return {source=[=["
            + source
            + "]=],"
            + (f"reference='{reference}'," if reference else "")
            + "default="
            + str(row["render"].get("preset") or 0)
            + ",fields="
            + lua(fields)
            + ",presets="
            + lua([x["values"] for x in row["presets"][1:]])
            + "}\n"
        )
        ids[key] = row["kind"]
    (root / "tab/gpu_index.luau").write_text("return " + lua(ids) + "\n")
    print("GPU effects:", len(ids), ", ".join(ids))


def lua(v):
    if isinstance(v, dict):
        return (
            "{"
            + ",".join("[" + json.dumps(k) + "]=" + lua(x) for k, x in v.items())
            + "}"
        )
    if isinstance(v, list):
        return "{" + ",".join(map(lua, v)) + "}"
    return json.dumps(v, ensure_ascii=False)
