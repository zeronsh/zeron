#!/usr/bin/env python3
"""Optional DESIGN_LAB_IMAGE_BIN wrapper for a local diffusers model folder.

Contract (see image-provider.cjs): no arguments, one JSON object on stdin
{prompt, width, height, seed?}, one raw PNG of exactly width x height on stdout.

Setup, all on your side: a Python environment that already has torch,
diffusers, transformers and pillow, and a model folder you already have on
disk (with model_index.json and .safetensors weights). Then:

    export DESIGN_LAB_DIFFUSERS_MODEL=/abs/path/to/model-folder
    export DESIGN_LAB_IMAGE_BIN=/abs/path/to/diffusers-local.py   # chmod +x
    # or point DESIGN_LAB_IMAGE_BIN at a two-line script of your own that
    # runs `exec /abs/venv/bin/python -I /abs/path/diffusers-local.py`

Optional: DESIGN_LAB_DIFFUSERS_STEPS (1..100, default 28).

It never downloads anything, never runs code shipped inside the model folder,
loads only safetensors, refuses outbound network connections, and never
prints the prompt.
"""
import os
import sys

# Offline and quiet before any library import.
for _key in list(os.environ):
    if any(s in _key.upper() for s in ("TOKEN", "SECRET", "PASSW", "API_KEY", "APIKEY", "CREDENTIAL")):
        del os.environ[_key]
os.environ.update({
    "HF_HUB_OFFLINE": "1",
    "TRANSFORMERS_OFFLINE": "1",
    "HF_DATASETS_OFFLINE": "1",
    "HF_HUB_DISABLE_TELEMETRY": "1",
    "HF_HUB_DISABLE_IMPLICIT_TOKEN": "1",
    "HF_HUB_DISABLE_PROGRESS_BARS": "1",
    "DISABLE_TELEMETRY": "1",
    "DO_NOT_TRACK": "1",
    "DIFFUSERS_VERBOSITY": "error",
    "TRANSFORMERS_VERBOSITY": "error",
    "TOKENIZERS_PARALLELISM": "false",
})

import io  # noqa: E402
import json  # noqa: E402
import socket  # noqa: E402

PROMPT_MAX = 1000
SIZE_MIN, SIZE_MAX = 256, 2048
SEED_MAX = 0xFFFFFFFF
STDIN_MAX = 64 * 1024
ALLOWED_LIBRARIES = {"diffusers", "transformers", None}


class Refused(Exception):
    """A failure whose message is safe to show (never contains the prompt)."""


def block_network():
    """Refuse any non-local socket connection for the life of this process."""
    real_connect = socket.socket.connect
    real_connect_ex = socket.socket.connect_ex

    def local_only(sock, address):
        if sock.family == getattr(socket, "AF_UNIX", object()):
            return True
        host = address[0] if isinstance(address, tuple) and address else ""
        return host in ("127.0.0.1", "::1", "localhost")

    def connect(sock, address):
        if not local_only(sock, address):
            raise OSError("network access is disabled")
        return real_connect(sock, address)

    def connect_ex(sock, address):
        if not local_only(sock, address):
            raise OSError("network access is disabled")
        return real_connect_ex(sock, address)

    def no_dns(*_args, **_kwargs):
        raise OSError("network access is disabled")

    socket.socket.connect = connect
    socket.socket.connect_ex = connect_ex
    socket.getaddrinfo = no_dns
    socket.create_connection = no_dns


def whole(value, lo, hi, name):
    if isinstance(value, bool) or not isinstance(value, int) or not lo <= value <= hi:
        raise Refused(f"{name} must be a whole number from {lo} to {hi}")
    return value


def read_request():
    raw = sys.stdin.buffer.read(STDIN_MAX + 1)
    if len(raw) > STDIN_MAX:
        raise Refused("request too large")
    try:
        job = json.loads(raw.decode("utf-8"))
    except (UnicodeDecodeError, ValueError):
        raise Refused("request is not JSON") from None
    if not isinstance(job, dict) or not set(job) <= {"prompt", "width", "height", "seed"}:
        raise Refused("unsupported request")
    prompt = job.get("prompt")
    if not isinstance(prompt, str) or not prompt.strip():
        raise Refused("prompt is required")
    prompt = prompt.strip()
    if len(prompt) > PROMPT_MAX:
        raise Refused("prompt too long")
    if any(ord(c) < 32 and c not in "\t\n\r" or ord(c) == 127 for c in prompt):
        raise Refused("prompt contains control characters")
    width = whole(job.get("width", 1024), SIZE_MIN, SIZE_MAX, "width")
    height = whole(job.get("height", 1024), SIZE_MIN, SIZE_MAX, "height")
    seed = job.get("seed")
    if seed is not None:
        seed = whole(seed, 0, SEED_MAX, "seed")
    return prompt, width, height, seed


def model_folder():
    folder = os.environ.get("DESIGN_LAB_DIFFUSERS_MODEL", "")
    if not folder or not os.path.isabs(folder) or not os.path.isdir(folder):
        raise Refused("DESIGN_LAB_DIFFUSERS_MODEL must be an absolute path to a model folder")
    index_path = os.path.join(folder, "model_index.json")
    try:
        with open(index_path, "r", encoding="utf-8") as fh:
            index = json.load(fh)
    except (OSError, ValueError):
        raise Refused("model folder has no readable model_index.json") from None
    if not isinstance(index, dict) or not isinstance(index.get("_class_name"), str):
        raise Refused("model_index.json is not a diffusers pipeline")
    # Components from any other library would be imported from .py files in
    # the folder: that is remote code, so refuse it.
    for key, value in index.items():
        if key.startswith("_"):
            continue
        if isinstance(value, list) and len(value) == 2 and value[0] not in ALLOWED_LIBRARIES:
            raise Refused("model folder needs custom code, which is not allowed")
    if "custom_pipeline" in index:
        raise Refused("model folder needs custom code, which is not allowed")
    return folder, index["_class_name"]


def steps():
    raw = os.environ.get("DESIGN_LAB_DIFFUSERS_STEPS", "")
    if not raw:
        return 28
    try:
        return whole(int(raw), 1, 100, "DESIGN_LAB_DIFFUSERS_STEPS")
    except ValueError:
        raise Refused("DESIGN_LAB_DIFFUSERS_STEPS must be a whole number") from None


def generate(prompt, width, height, seed, out):
    import torch
    import diffusers
    from diffusers import DiffusionPipeline
    from diffusers.utils import logging as dlogging

    dlogging.set_verbosity_error()
    dlogging.disable_progress_bar()
    try:
        from transformers.utils import logging as tlogging
        tlogging.set_verbosity_error()
        tlogging.disable_progress_bar()
    except Exception:
        pass

    folder, class_name = model_folder()
    if not hasattr(diffusers, class_name):
        raise Refused("pipeline class is not part of the installed diffusers")

    if torch.cuda.is_available():
        device, dtype = "cuda", torch.float16
    elif getattr(torch.backends, "mps", None) and torch.backends.mps.is_available():
        device, dtype = "mps", torch.float16
    else:
        device, dtype = "cpu", torch.float32

    pipe = DiffusionPipeline.from_pretrained(
        folder,
        local_files_only=True,
        use_safetensors=True,
        torch_dtype=dtype,
    )
    pipe = pipe.to(device)
    pipe.set_progress_bar_config(disable=True)

    # Most pipelines need sides divisible by 8 (some by 16): render a little
    # larger, then crop the centre to the exact size asked for.
    gen_w = -(-width // 16) * 16
    gen_h = -(-height // 16) * 16
    generator = None
    if seed is not None:
        generator = torch.Generator(device="cpu" if device == "mps" else device).manual_seed(seed)

    with torch.inference_mode():
        result = pipe(
            prompt=prompt,
            width=gen_w,
            height=gen_h,
            num_inference_steps=steps(),
            generator=generator,
            num_images_per_prompt=1,
        )
    image = result.images[0].convert("RGB")
    if image.size != (gen_w, gen_h):
        from PIL import Image
        image = image.resize((gen_w, gen_h), Image.LANCZOS)
    left, top = (gen_w - width) // 2, (gen_h - height) // 2
    image = image.crop((left, top, left + width, top + height))
    if image.size != (width, height):
        raise Refused("pipeline returned the wrong size")

    buf = io.BytesIO()
    image.save(buf, format="PNG", optimize=False)
    data = buf.getvalue()
    if len(data) >= 15 * 1024 * 1024:
        raise Refused("image too large")
    view = memoryview(data)
    while view:
        written = os.write(out, view)
        view = view[written:]


def main():
    block_network()
    # Keep the real stdout for the PNG only: anything a library prints goes to stderr.
    out = os.dup(1)
    os.dup2(2, 1)
    sys.stdout = sys.stderr
    try:
        prompt, width, height, seed = read_request()
        generate(prompt, width, height, seed, out)
    except Refused as err:
        sys.stderr.write(f"diffusers-local: {err}\n")
        return 2
    except Exception as err:  # message from libraries could echo input; keep only the type
        sys.stderr.write(f"diffusers-local: generation failed ({type(err).__name__})\n")
        return 1
    finally:
        os.close(out)
    return 0


if __name__ == "__main__":
    sys.exit(main())
