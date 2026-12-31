# -*- coding: utf-8 -*-
"""调用本地 Anima (ComfyUI @127.0.0.1:8188) 生成体素材质测试图。

用法示例：
  python anima_test.py --prompt "..." --workflow turbo --size 512 --out out/pilot_grass.png
"""
import argparse
import json
import os
import random
import sys
import time
import urllib.parse
import urllib.request

SERVER = os.environ.get("ANIMA_SERVER", "http://127.0.0.1:8188")

NEG_DEFAULT = (
    "worst quality, low quality, score_1, score_2, score_3, artist name, blurry, "
    "jpeg artifacts, chromatic aberration, bad hands, artistic error, "
    "character, person, human, face, hands, text, watermark, signature, "
    "3d render, photorealistic, depth of field, bokeh, frame, border"
)
QUALITY = "year 2026, newest, masterpiece, best quality, score_7, highres, aesthetic, safe"


def http_json(path, data=None, timeout=30):
    url = SERVER + path
    if data is not None:
        req = urllib.request.Request(url, data=json.dumps(data).encode("utf-8"),
                                     headers={"Content-Type": "application/json"})
    else:
        req = urllib.request.Request(url)
    with urllib.request.urlopen(req, timeout=timeout) as r:
        return json.loads(r.read().decode("utf-8"))


def http_bytes(path, timeout=60):
    with urllib.request.urlopen(SERVER + path, timeout=timeout) as r:
        return r.read()


def build_prompt(prompt, negative, workflow, width, height, seed, steps, cfg, sampler, scheduler, prefix):
    g = {
        "44": {"class_type": "UNETLoader", "inputs": {"unet_name": "anima-base-v1.0.safetensors", "weight_dtype": "default"}},
        "45": {"class_type": "CLIPLoader", "inputs": {"clip_name": "qwen_3_06b_base.safetensors", "type": "stable_diffusion", "device": "default"}},
        "15": {"class_type": "VAELoader", "inputs": {"vae_name": "qwen_image_vae.safetensors"}},
        "11": {"class_type": "CLIPTextEncode", "inputs": {"text": prompt, "clip": ["45", 0]}},
        "12": {"class_type": "CLIPTextEncode", "inputs": {"text": negative, "clip": ["45", 0]}},
        "28": {"class_type": "EmptyLatentImage", "inputs": {"width": width, "height": height, "batch_size": 1}},
        "19": {"class_type": "KSampler", "inputs": {
            "seed": seed, "steps": steps, "cfg": cfg, "sampler_name": sampler,
            "scheduler": scheduler, "denoise": 1.0,
            "model": ["44", 0], "positive": ["11", 0], "negative": ["12", 0], "latent_image": ["28", 0],
        }},
        "8": {"class_type": "VAEDecode", "inputs": {"samples": ["19", 0], "vae": ["15", 0]}},
        "46": {"class_type": "SaveImage", "inputs": {"images": ["8", 0], "filename_prefix": prefix}},
    }
    if workflow == "turbo":
        g["51"] = {"class_type": "LoraLoaderModelOnly", "inputs": {
            "model": ["44", 0], "lora_name": "anima-turbo-lora-v0.1.safetensors", "strength_model": 1.0}}
        g["19"]["inputs"]["model"] = ["51", 0]
    return g


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--prompt", required=True)
    ap.add_argument("--negative", default=NEG_DEFAULT)
    ap.add_argument("--workflow", choices=["base", "turbo"], default="turbo")
    ap.add_argument("--size", type=int, default=512)
    ap.add_argument("--width", type=int, default=0)
    ap.add_argument("--height", type=int, default=0)
    ap.add_argument("--seed", type=int, default=0)
    ap.add_argument("--steps", type=int, default=0)
    ap.add_argument("--cfg", type=float, default=0)
    ap.add_argument("--sampler", default="er_sde")
    ap.add_argument("--scheduler", default="simple")
    ap.add_argument("--prefix", default="voxel_anima")
    ap.add_argument("--out", required=True)
    ap.add_argument("--meta-out", default="")
    a = ap.parse_args()

    width = a.width or a.size
    height = a.height or a.size
    seed = a.seed or random.randint(1, 2**48)
    steps = a.steps or (12 if a.workflow == "turbo" else 30)
    cfg = a.cfg if a.cfg > 0 else (1.0 if a.workflow == "turbo" else 4.0)
    full_prompt = QUALITY + ", " + a.prompt

    graph = build_prompt(full_prompt, a.negative, a.workflow, width, height, seed, steps, cfg,
                         a.sampler, a.scheduler, a.prefix)
    t0 = time.time()
    res = http_json("/prompt", {"prompt": graph, "client_id": "voxel-texture-test"})
    pid = res["prompt_id"]
    print("submitted", pid, f"wf={a.workflow} {width}x{height} steps={steps} cfg={cfg} seed={seed}", flush=True)

    # poll history
    imgs = None
    while time.time() - t0 < 600:
        time.sleep(1.5)
        try:
            hist = http_json(f"/history/{pid}", timeout=15)
        except Exception as e:
            print("poll err", e, flush=True)
            continue
        if pid in hist:
            entry = hist[pid]
            status = entry.get("status", {})
            if status.get("status_str") == "error" or entry.get("outputs") is None:
                print("ERROR:", json.dumps(status, ensure_ascii=False)[:1500], flush=True)
                sys.exit(2)
            outs = entry.get("outputs", {})
            for node_id, out in outs.items():
                if "images" in out:
                    imgs = out["images"]
                    break
            if imgs:
                break
    if not imgs:
        print("timeout waiting for history", flush=True)
        sys.exit(3)
    elapsed = time.time() - t0
    img = imgs[0]
    q = urllib.parse.urlencode({"filename": img["filename"], "subfolder": img.get("subfolder", ""), "type": img["type"]})
    data = http_bytes("/view?" + q)
    os.makedirs(os.path.dirname(os.path.abspath(a.out)), exist_ok=True)
    with open(a.out, "wb") as f:
        f.write(data)
    meta = {
        "output": a.out, "prompt": full_prompt, "negative": a.negative, "workflow": a.workflow,
        "width": width, "height": height, "seed": seed, "steps": steps, "cfg": cfg,
        "sampler": a.sampler, "scheduler": a.scheduler, "elapsed_sec": round(elapsed, 2),
        "comfy_filename": img["filename"], "prompt_id": pid,
    }
    if a.meta_out:
        with open(a.meta_out, "w", encoding="utf-8") as f:
            json.dump(meta, f, ensure_ascii=False, indent=2)
    print(f"OK {a.out} elapsed={elapsed:.1f}s comfy={img['filename']}", flush=True)


if __name__ == "__main__":
    main()
