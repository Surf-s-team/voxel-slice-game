# -*- coding: utf-8 -*-
"""全量材质候选批量生成：18 种材质 × 4 候选，turbo LoRA 512×512。"""
import json
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from anima_test import QUALITY, NEG_DEFAULT, build_prompt, http_json, http_bytes  # noqa: E402
import urllib.parse

SERVER = os.environ.get("ANIMA_SERVER", "http://127.0.0.1:8188")
ROOT = os.path.dirname(os.path.abspath(__file__))
OUT = os.path.join(ROOT, "out", "candidates")
META = os.path.join(ROOT, "out", "candidates_meta.json")
os.makedirs(OUT, exist_ok=True)

SUFFIX = ", flat colors, limited palette, crisp hard pixels, fills entire frame, no characters, no text, no watermark, no border"
MATERIALS = [
    ("dirt",        "pixel art texture, top-down view, seamless tileable pattern of dirt soil ground, warm brown earth with small pebbles"),
    ("grass_top",   "pixel art texture, top-down view, seamless tileable pattern of lush green grass field, short grass blades, fresh green"),
    ("grass_side",  "pixel art side view texture of a grass block in a platformer game, green grass layer along the top edge, brown dirt soil with small pebbles below, clear horizontal grass-dirt boundary"),
    ("stone",       "pixel art texture, top-down view, seamless tileable pattern of rough grey stone rock surface, cracked granite, medium grey"),
    ("wood_top",    "pixel art texture, top-down view, wooden log cross section, concentric tree growth rings, warm brown wood, tree trunk end"),
    ("wood_side",   "pixel art texture, seamless tileable pattern of tree bark, vertical dark brown ridges and grooves, wooden log side"),
    ("plank",       "pixel art texture, seamless tileable pattern of wooden planks, horizontal wooden boards with dark seams, warm light brown wood"),
    ("cobble",      "pixel art texture, seamless tileable pattern of cobblestone pavement, rounded grey stones with dark gaps, mossy medieval road"),
    ("sand",        "pixel art texture, top-down view, seamless tileable pattern of fine pale yellow sand, desert beach surface, soft ripples"),
    ("water",       "pixel art texture, top-down view, seamless tileable pattern of deep blue water surface, gentle ripples and small waves, clear blue"),
    ("ore_iron",    "pixel art texture, seamless tileable pattern of grey stone embedded with iron ore, beige and tan ore chunks and speckles in grey rock, mining game"),
    ("ore_copper",  "pixel art texture, seamless tileable pattern of grey stone embedded with copper ore, orange and green oxidized copper chunks and speckles in grey rock, mining game"),
    ("ore_coal",    "pixel art texture, seamless tileable pattern of grey stone embedded with coal ore, black coal lumps and dark flecks in grey rock, mining game"),
    ("bedrock",     "pixel art texture, seamless tileable pattern of very dark bedrock, black and charcoal jagged rock, ominous deep underground stone"),
    ("ladder",      "pixel art texture, wooden ladder seen from the front, two vertical side rails and evenly spaced horizontal rungs, grey-brown wood, dark background, fills entire frame, game asset"),
    ("sapling",     "pixel art texture, top-down view of a young green tree sapling with bright green leaves, small seedling, fills entire frame, game asset"),
    ("leaves",      "pixel art texture, top-down view, seamless tileable pattern of dense green tree leaves foliage canopy, deep forest green, clustered leaf shapes"),
    ("berrybush",   "pixel art texture, top-down view of a wild berry bush, dense green leaves with bright red berries, fills entire frame, game asset"),
]
CANDS = 4


def submit(cfg, payload):
    r = http_json("/prompt", {"prompt": cfg, "client_id": "voxel-material-batch"})
    return r["prompt_id"]


def wait(pid, timeout=300):
    t0 = time.time()
    while time.time() - t0 < timeout:
        time.sleep(1.2)
        try:
            hist = http_json(f"/history/{pid}", timeout=15)
        except Exception:
            continue
        if pid in hist:
            e = hist[pid]
            if e.get("status", {}).get("status_str") == "error":
                return None, json.dumps(e.get("status"), ensure_ascii=False)[:1500]
            outs = e.get("outputs", {})
            for out in outs.values():
                if "images" in out:
                    return out["images"][0], time.time() - t0
    return None, "timeout"


def main():
    meta = {}
    if os.path.exists(META):
        meta = json.load(open(META, encoding="utf-8"))
    for mi, (key, desc) in enumerate(MATERIALS):
        for k in range(CANDS):
            name = f"{key}_{k}"
            path = os.path.join(OUT, name + ".png")
            if name in meta and os.path.exists(path):
                continue
            seed = 520000 + mi * 100 + k * 7919
            prompt = QUALITY + ", " + desc + SUFFIX
            cfg = build_prompt(prompt, NEG_DEFAULT, "turbo", 512, 512, seed, 12, 1.0, "er_sde", "simple", "voxel_mat")
            try:
                pid = submit(cfg, None)
                img, info = wait(pid)
            except Exception as e:
                print("ERR submit", name, e, flush=True)
                continue
            if img is None:
                print("FAIL", name, info, flush=True)
                continue
            q = urllib.parse.urlencode({"filename": img["filename"], "subfolder": img.get("subfolder", ""), "type": img["type"]})
            with open(path, "wb") as f:
                f.write(http_bytes("/view?" + q))
            meta[name] = {"material": key, "k": k, "seed": seed, "prompt": prompt, "elapsed_sec": round(info, 2), "file": path}
            json.dump(meta, open(META, "w", encoding="utf-8"), ensure_ascii=False, indent=1)
            print(f"OK {name} {info:.1f}s", flush=True)
    print("ALL DONE", len(meta), flush=True)


if __name__ == "__main__":
    main()
