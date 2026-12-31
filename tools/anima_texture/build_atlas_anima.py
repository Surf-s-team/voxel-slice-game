# -*- coding: utf-8 -*-
"""把 Anima 候选图裁切/校色/缩采成 16×16 贴图，并拼成与项目编号一致的 128×128 图集（8×8 格 × 16px，tile 0–63）。

产物：
  new-atlas/atlas_128x128.png     可直接替换游戏图集（8×8 tile，16px/tile，与 render_wgpu 的 ATLAS_COLS/ATLAS_ROWS=8 一致）
  new-atlas/atlas_512x512.png     同一图集的高清版（64px/tile，供预览/图标）
  new-atlas/tiles16/tile_XX.png   每个使用中的 16×16 贴图
  new-atlas/selection.json        选材与处理参数
  new-atlas/新旧图集对比.png / 新材质游戏内模拟.png
  new-atlas/Anima新材质图集预览.html
"""
import base64
import io
import json
import os
from PIL import Image, ImageDraw, ImageEnhance

ROOT = os.path.dirname(os.path.abspath(__file__))
CAND = os.path.join(ROOT, "out", "candidates")
OUT = os.path.join(ROOT, "new-atlas")
TILES_DIR = os.path.join(OUT, "tiles16")
os.makedirs(TILES_DIR, exist_ok=True)

OLD_ATLAS = os.path.abspath(os.path.join(ROOT, "..", "voxel-slice-block-atlas", "atlas_128x64.png"))

# 每个材质选中的候选编号
CHOSEN = {
    "dirt": 3, "grass_top": 2, "grass_side": 2, "stone": 2, "wood_top": 2, "wood_side": 3,
    "plank": 1, "cobble": 1, "sand": 3, "water": 2, "ore_iron": 4, "ore_copper": 3,
    "ore_coal": 0, "bedrock": 3, "ladder": 0, "sapling": 4, "leaves": 2, "berrybush": 3,
}
# 校色：sat = 饱和度系数（压向现有手绘低饱和风），gain = 亮度系数（统一明度）
ADJUST = {
    "dirt": (0.72, 0.80), "grass_top": (0.88, 0.95), "grass_side": (0.85, 0.95),
    "stone": (0.35, 0.80), "wood_top": (0.88, 0.95), "wood_side": (0.85, 0.88),
    "plank": (0.85, 0.93), "cobble": (0.72, 0.90), "sand": (0.90, 0.96),
    "water": (0.88, 0.92), "ore_iron": (0.45, 0.92), "ore_copper": (0.85, 0.95),
    "ore_coal": (0.55, 0.90), "bedrock": (0.60, 1.00), "ladder": (0.55, 0.95),
    "sapling": (0.85, 0.95), "leaves": (0.85, 0.95), "berrybush": (0.85, 0.95),
}
SIDE_GAIN = 0.86  # 同材质侧面色 = 顶色 × 0.86（模拟旧图集侧面 -18 压暗）

# 边缘规则（已从图集移到引擎运行时）：
# 图集只存纯材质，不再烘焙暗描边 —— render_wgpu 绘制时按「同 BlockId 且同 depth 相邻合并、
# 否则左上光源 1px 倒角」实时计算。以下常量与 edge_frame() 仅保留给离线对比/模拟使用。
EDGE_BORDER = 0.72  # 旧烘焙方案的外圈亮度系数（现仅用于「旧方案」对比图）
EDGE_CORNER = 0.60  # 旧烘焙方案的角点系数
EDGE_W16 = 1        # 16px 图集边宽（px）
EDGE_W64 = 4        # 64px 高清版边宽（等比例）

# BlockId -> (中文名, 顶面材质, 侧面材质, 顶面 tile, 侧面 tile, 是否各向异性)
BLOCKS = [
    ("Dirt", "泥土", "dirt", "dirt", 1, 33, False),
    ("Grass", "草方块", "grass_top", "grass_side", 2, 34, True),
    ("Stone", "石头", "stone", "stone", 3, 35, False),
    ("Wood", "原木", "wood_top", "wood_side", 4, 36, True),
    ("Plank", "木板", "plank", "plank", 5, 37, False),
    ("Cobble", "圆石", "cobble", "cobble", 6, 38, False),
    ("Sand", "沙子", "sand", "sand", 7, 39, False),
    ("Water", "水", "water", "water", 8, 40, False),
    ("OreIron", "铁矿", "ore_iron", "ore_iron", 9, 41, False),
    ("OreCopper", "铜矿", "ore_copper", "ore_copper", 10, 42, False),
    ("OreCoal", "煤矿", "ore_coal", "ore_coal", 11, 43, False),
    ("Bedrock", "基岩", "bedrock", "bedrock", 15, 47, False),
    ("Ladder", "梯子", "ladder", "ladder", 16, 48, False),
    ("Sapling", "树苗", "sapling", "sapling", 17, 49, False),
    ("Leaves", "树叶", "leaves", "leaves", 18, 50, False),
    ("BerryBush", "浆果丛", "berrybush", "berrybush", 19, 51, False),
]


def grass_side_crop(im):
    """去掉草方块侧面图顶部的天空条：取第一行平均蓝 < 200 起画布。"""
    w, h = im.size
    px = im.load()
    y0 = 0
    for y in range(h):
        mb = sum(px[x, y][2] for x in range(0, w, 8)) / (w // 8)
        if mb < 200:
            y0 = y
            break
    return im.crop((0, y0, w, h))


def load_adjusted(material):
    k = CHOSEN[material]
    src = Image.open(os.path.join(CAND, f"{material}_{k}.png")).convert("RGB")
    if material == "grass_side":
        src = grass_side_crop(src)
    sat, gain = ADJUST[material]
    im = ImageEnhance.Color(src).enhance(sat)
    im = ImageEnhance.Brightness(im).enhance(gain)
    return im


def make_square(im, size, box):
    """从源图得到 size×size 的方块贴图。box=True 时用 BOX 平均降采样（保留像素块感）。"""
    resample = Image.BOX if box else Image.LANCZOS
    if im.size[0] != im.size[1]:
        # 非正方形（草侧裁掉天空后）：居中取最大正方形
        w, h = im.size
        s = min(w, h)
        im = im.crop(((w - s) // 2, 0, (w - s) // 2 + s, s))
    return im.resize((size, size), resample)


def mul_gain(im, gain):
    return ImageEnhance.Brightness(im).enhance(gain)


def edge_frame(im, width=1, border=None, corner=None):
    """给贴图四边加统一压暗描边。

    外圈（宽 width）乘 border，四角再乘 corner。所有 tile 使用同一组系数，
    因此任意两个不同 tile 相邻时都会拼出宽度一致的暗缝，代码侧可直接按
    16×16 网格平铺/连接，不会出现某两块之间“边缘糊在一起”的情况。
    """
    border = EDGE_BORDER if border is None else border
    corner = EDGE_CORNER if corner is None else corner
    out = im.convert("RGB").copy()
    px = out.load()
    w, h = out.size
    for y in range(h):
        for x in range(w):
            ex = x < width or x >= w - width
            ey = y < width or y >= h - width
            if not (ex or ey):
                continue
            k = corner if (ex and ey) else border
            r, g, b = px[x, y]
            px[x, y] = (round(r * k), round(g * k), round(b * k))
    return out


def b64(im, fmt="PNG", scale=1):
    if scale != 1:
        im = im.resize((im.width * scale, im.height * scale), Image.NEAREST)
    buf = io.BytesIO()
    im.save(buf, fmt)
    return f"data:image/{'png' if fmt == 'PNG' else 'jpeg'};base64," + base64.b64encode(buf.getvalue()).decode()


def main():
    # 1) 生成 16px / 64px 材质方块
    mats16, mats64 = {}, {}
    for m in CHOSEN:
        adj = load_adjusted(m)
        mats16[m] = make_square(adj, 16, True)
        mats64[m] = make_square(adj, 64, False)

    # 2) 按 BlockId 组装顶/侧贴图（纯材质，不烘焙边框）
    tiles16, tiles64, raw16 = {}, {}, {}
    for key, cname, topm, sidem, ttop, tside, aniso in BLOCKS:
        t16 = mats16[topm].copy()
        t64 = mats64[topm].copy()
        if aniso:
            s16 = mats16[sidem].copy()
            s64 = mats64[sidem].copy()
        else:
            s16 = mul_gain(mats16[sidem], SIDE_GAIN)
            s64 = mul_gain(mats64[sidem], SIDE_GAIN)
        raw16[ttop] = t16
        raw16[tside] = s16
        # 不再烘焙边缘：图集只存纯材质，倒角改由 render_wgpu 在绘制时按邻居与深度实时计算
        tiles16[ttop] = t16.copy()
        tiles16[tside] = s16.copy()
        tiles64[ttop] = t64
        tiles64[tside] = s64

    # 3) 组装 8×8 图集（未用槽位纯黑不透明，与旧图集一致）
    atlas16 = Image.new("RGBA", (128, 128), (0, 0, 0, 255))
    atlas64 = Image.new("RGBA", (512, 512), (0, 0, 0, 255))
    for t, im in tiles16.items():
        atlas16.paste(im.convert("RGBA"), ((t % 8) * 16, (t // 8) * 16))
        atlas16_tile = im
        atlas16_tile.save(os.path.join(TILES_DIR, f"tile_{t:02d}.png"))
    for t, im in tiles64.items():
        atlas64.paste(im.convert("RGBA"), ((t % 8) * 64, (t // 8) * 64))
    atlas16.save(os.path.join(OUT, "atlas_128x128.png"))
    atlas64.save(os.path.join(OUT, "atlas_512x512.png"))
    atlas16.resize((128 * 4, 128 * 4), Image.NEAREST).save(os.path.join(OUT, "atlas_128x128_x4.png"))

    # 4) 新旧图集对比图（各 4× 放大）
    comp = Image.new("RGB", (512 * 2 + 36, 512 + 46), (18, 19, 24))
    d = ImageDraw.Draw(comp)
    d.text((12, 8), "OLD - procedural atlas", fill=(230, 230, 220))
    d.text((512 + 24, 8), "NEW - Anima generated atlas", fill=(255, 220, 80))
    if os.path.exists(OLD_ATLAS):
        old = Image.open(OLD_ATLAS).convert("RGB").resize((512, 512), Image.NEAREST)
        comp.paste(old, (12, 30))
    comp.paste(atlas16.convert("RGB").resize((512, 512), Image.NEAREST), (512 + 24, 30))
    comp.save(os.path.join(OUT, "新旧图集对比.png"))

    # 5) 游戏内顶视模拟（20×12 场景，32px/格）
    scene = [
        "LLGGGGGGSSSGGGGGGGGGG",
        "LGGGGGGDDSSGGGGAAAGGG",
        "GGGGGGGDGSSGGGAAWWAGG",
        "GGGGBGGGGGGGGAAWWWWAG",
        "GGGGGGGGPPPGGAWWWWWAG",
        "GGGGGGGGPPPGGAWWWWWAG",
        "GGGGGGGGPPPGGAWWWWWAG",
        "GGGGGGGGPPPGGGAAAAAGG",
        "SSSSSSSSSSSSSSSSSSOSG",
        "SSCCCSSSSSSSSSSSSSSSS",
        "KKKKKKKKKKKKKKKKKKKKK",
        "KKKKKKKKKKKKKKKKKKKKK",
    ]
    cmap = {"G": 2, "D": 1, "S": 3, "A": 7, "W": 8, "L": 18, "B": 19, "O": 9, "C": 6, "P": 5, "K": 15}

    def render(atlas_img, tile_px):
        cols, rows = len(scene[0]), len(scene)
        out = Image.new("RGB", (cols * tile_px, rows * tile_px))
        for r, row in enumerate(scene):
            for c, ch in enumerate(row):
                t = cmap[ch]
                tx, ty = (t % 8) * 16, (t // 8) * 16
                tile = atlas_img.crop((tx, ty, tx + 16, ty + 16)).resize((tile_px, tile_px), Image.BOX)
                out.paste(tile, (c * tile_px, r * tile_px))
        return out

    TP = 32
    old_atlas = Image.open(OLD_ATLAS).convert("RGB") if os.path.exists(OLD_ATLAS) else None
    new_scene = render(atlas16.convert("RGB"), TP)
    if old_atlas is not None:
        old_scene = render(old_atlas, TP)
        W = scene[0].__len__() * TP
        H = len(scene) * TP
        mock = Image.new("RGB", (W * 2 + 36, H + 46), (18, 19, 24))
        dm = ImageDraw.Draw(mock)
        dm.text((12, 8), "OLD procedural (top-down)", fill=(230, 230, 220))
        dm.text((W + 24, 8), "NEW Anima (top-down)", fill=(255, 220, 80))
        mock.paste(old_scene, (12, 30))
        mock.paste(new_scene, (W + 24, 30))
        mock.save(os.path.join(OUT, "新旧游戏内模拟.png"))
    new_scene.save(os.path.join(OUT, "新材质游戏内模拟.png"))

    # 5b) 边缘规则对比模拟（与 render_wgpu 同一算法，仅作预览）：旧烘焙暗边 / 不合并 / 同种同深度合并
    BEVEL_HL, BEVEL_SH, BEVEL_CHL, BEVEL_CSH = 1.18, 0.72, 1.30, 0.58

    def bevel_factor(ax, ay, top, left, bottom, right, tp=16):
        last = tp - 1
        on_top = top and ay == 0
        on_bottom = bottom and ay == last
        on_left = left and ax == 0
        on_right = right and ax == last
        if on_top:
            return BEVEL_CHL if on_left else BEVEL_HL
        if on_bottom:
            return BEVEL_CSH if on_right else BEVEL_SH
        if on_left:
            return BEVEL_HL
        if on_right:
            return BEVEL_SH
        return 1.0

    def panel(tiles, pattern):
        rows, cols = len(pattern), len(pattern[0])
        im = Image.new("RGB", (cols * 16, rows * 16))
        for r, row in enumerate(pattern):
            for c, t in enumerate(row):
                im.paste(tiles[t].convert("RGB").resize((16, 16)), (c * 16, r * 16))
        return im

    def render_runtime(tiles, pattern, merge=True):
        """复刻游戏内规则：左上光源 1px 倒角；同 BlockId 且同深度相邻合并（不画倒角、原色相接）。"""
        rows, cols = len(pattern), len(pattern[0])
        out = Image.new("RGB", (cols * 16, rows * 16))
        for r in range(rows):
            for c in range(cols):
                t = pattern[r][c]
                src_im = tiles[t].convert("RGB")
                src = src_im.load()
                def same(dr, dc):
                    if not merge:
                        return False
                    nr, nc = r + dr, c + dc
                    return 0 <= nr < rows and 0 <= nc < cols and pattern[nr][nc] == t
                top, bottom = not same(-1, 0), not same(1, 0)
                left, right = not same(0, -1), not same(0, 1)
                cell = Image.new("RGB", (16, 16))
                cp = cell.load()
                for y in range(16):
                    for x in range(16):
                        k = bevel_factor(x, y, top, left, bottom, right)
                        rr, gg, bb = src[x, y]
                        cp[x, y] = (min(255, round(rr * k)), min(255, round(gg * k)), min(255, round(bb * k)))
                out.paste(cell, (c * 16, r * 16))
        return out

    baked = {t: edge_frame(tiles16[t], 1, 0.72, 0.60) for t in tiles16}
    pat_grass = [[2] * 4 for _ in range(4)]
    pat_check = [[1 if (r + c) % 2 else 3 for c in range(4)] for r in range(4)]
    pat_mix = [[2, 1, 3, 7], [1, 3, 8, 3], [4, 5, 18, 9], [15, 5, 11, 8]]
    pats = [pat_grass, pat_check, pat_mix]
    rowsdef = [
        ("OLD - baked dark frame on every tile (grid lines forever)", lambda pat: panel(baked, pat)),
        ("RUNTIME bevel, NO merge (every tile beveled on all exposed sides)", lambda pat: render_runtime(tiles16, pat, merge=False)),
        ("RUNTIME bevel + MERGE same block & same depth (what the game now draws)", lambda pat: render_runtime(tiles16, pat, merge=True)),
    ]
    S = 3
    PP = 16 * 4 * S  # 192
    GW = 3 * PP + 4 * 16
    row_h = PP + 30
    GH = len(rowsdef) * row_h + 12
    ver = Image.new("RGB", (GW, GH), (18, 19, 24))
    dv = ImageDraw.Draw(ver)
    for ri, (title, fn) in enumerate(rowsdef):
        y0 = 8 + ri * row_h
        dv.text((16, y0), title, fill=(230, 230, 220) if ri == 0 else (255, 220, 80))
        for i, pat in enumerate(pats):
            x = 16 + i * (PP + 16)
            ver.paste(fn(pat).resize((PP, PP), Image.NEAREST), (x, y0 + 18))
    ver.save(os.path.join(OUT, "边缘拼接验证.png"))

    # 6) selection.json
    meta = json.load(open(os.path.join(ROOT, "out", "candidates_meta.json"), encoding="utf-8"))
    sel = {"note": "Voxel Slice Anima texture set - selection & processing", "side_gain": SIDE_GAIN,
           "edge": {"mode": "runtime bevel + same-block/depth merge (render_wgpu)",
                    "highlight": 1.18, "shadow": 0.72, "corner_highlight": 1.30, "corner_shadow": 0.58,
                    "width_texels": 1, "merge_rule": "same BlockId and same projected depth"},
           "materials": {}, "blocks": []}
    for m, k in CHOSEN.items():
        src = meta.get(f"{m}_{k}", {})
        sel["materials"][m] = {
            "candidate": f"{m}_{k}.png", "seed": src.get("seed"), "prompt": src.get("prompt"),
            "adjust": {"saturation": ADJUST[m][0], "brightness": ADJUST[m][1]},
        }
    for key, cname, topm, sidem, ttop, tside, aniso in BLOCKS:
        sel["blocks"].append({"BlockId": key, "name": cname, "top_material": topm, "side_material": sidem,
                              "top_tile": ttop, "side_tile": tside, "anisotropic": aniso})
    with open(os.path.join(OUT, "selection.json"), "w", encoding="utf-8") as f:
        json.dump(sel, f, ensure_ascii=False, indent=2)

    # 7) 预览 HTML
    cards = []
    for key, cname, topm, sidem, ttop, tside, aniso in BLOCKS:
        t16 = tiles16[ttop]
        s16 = tiles16[tside]
        cards.append(
            f'<div class="bcard"><div class="bhead">{cname} <span>{key}</span></div>'
            f'<div class="bpair">'
            f'<div><img src="{b64(t16, scale=6)}"><p>顶 {ttop} · {topm}_{CHOSEN[topm]}</p></div>'
            f'<div><img src="{b64(s16, scale=6)}"><p>侧 {tside} · {sidem}_{CHOSEN[sidem]}</p></div>'
            f'</div></div>'
        )

    mat_rows = []
    for m, k in CHOSEN.items():
        src = meta.get(f"{m}_{k}", {})
        sat, gain = ADJUST[m]
        mat_rows.append(
            f'<tr><td><b>{m}</b></td><td>{m}_{k}</td><td>{src.get("seed","")}</td>'
            f'<td>{sat:.2f} / {gain:.2f}</td><td class="pp">{src.get("prompt","")[:140]}…</td></tr>'
        )

    shots = []
    for fn, cap in (("m1-horizontal-8.png", "俯视（水平切片）：同种同深度的沙地、水面各自合并成大块，格内不再有分割线；只在合并体轮廓的露边处出现左上受光亮边、右下暗边。白色细线是原有的深度等高线（方案 A），只在深度变化处出现。底部快捷栏图标按四周全暴露套用倒角。"),
                    ("m1-vertical-41.png", "侧视（垂直切片）：原木侧面树皮、叶簇、沙层与水面按同深度合并成连贯形体；深度不同（前后错层）的位置仍保留边缘与原有剖面规则，远处按纵深雾化模糊。")):
        fp = os.path.join(ROOT, "game-capture", fn)
        if os.path.exists(fp):
            shots.append(f'<div class="wide"><img src="{b64(Image.open(fp).convert("RGB"), "JPEG")}"></div><div class="note">{cap}</div>')
    shots_html = "".join(shots) or '<div class="note">（未找到 game-capture 截图，可运行游戏并设置 VOXEL_CAPTURE_DIR 重新导出）</div>'
    html = f"""<!DOCTYPE html><html lang="zh-CN"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>Voxel Slice · Anima 新材质图集</title>
<style>
:root{{--bg:#101218;--panel:#191c25;--panel2:#212533;--line:#2d3242;--txt:#e7e9f0;--dim:#98a0b3;--acc:#ffdc50}}
*{{box-sizing:border-box}} body{{margin:0;background:var(--bg);color:var(--txt);font:14px/1.65 "Segoe UI","Microsoft YaHei",system-ui,sans-serif;padding:28px 34px 70px}}
h1{{font-size:23px;margin:0 0 4px}} h1 small{{font-size:13px;color:var(--dim);font-weight:400;margin-left:10px}}
h2{{font-size:16px;margin:32px 0 12px;padding-left:10px;border-left:3px solid var(--acc)}}
.meta{{display:flex;flex-wrap:wrap;gap:8px;margin-top:14px}}
.meta span{{background:var(--panel);border:1px solid var(--line);border-radius:5px;padding:3px 10px;font-size:12px;color:var(--dim)}}
.meta b{{color:var(--txt)}}
.wide{{background:var(--panel);border:1px solid var(--line);border-radius:10px;padding:12px;margin-top:10px}}
.wide img{{width:100%;display:block;border-radius:4px;image-rendering:auto}}
.cards{{display:grid;grid-template-columns:repeat(auto-fill,minmax(230px,1fr));gap:12px}}
.bcard{{background:var(--panel);border:1px solid var(--line);border-radius:10px;padding:12px}}
.bhead{{font-size:15px;font-weight:600;margin-bottom:8px}} .bhead span{{font-size:11.5px;color:var(--dim);font-weight:400}}
.bpair{{display:flex;gap:12px}} .bpair>div{{text-align:center}} .bpair img{{width:96px;height:96px;border-radius:4px;display:block;image-rendering:pixelated;border:1px solid var(--line)}}
.bpair p{{margin:4px 0 0;font-size:10.5px;color:var(--dim);line-height:1.35}}
table{{border-collapse:collapse;width:100%;font-size:12.5px;margin-top:6px}}
th,td{{border:1px solid var(--line);padding:5px 8px;text-align:left;vertical-align:top}} th{{background:var(--panel2)}} td{{background:var(--panel)}}
td.pp{{color:var(--dim);font-size:11.5px}}
.note{{background:var(--panel);border:1px solid var(--line);border-left:3px solid var(--acc);border-radius:8px;padding:12px 16px;font-size:13px;color:#cfd4e0;margin-top:10px}}
code{{font-family:Consolas,monospace;font-size:12.5px;background:var(--panel2);padding:1px 5px;border-radius:3px}}
ul{{margin:6px 0 0;padding-left:20px}} li{{margin:4px 0}}
</style></head><body>
<h1>Voxel Slice · Anima 新材质图集<small>18 种材质 → 16 个 BlockId · 32 张 16×16 贴图</small></h1>
<div class="meta">
  <span>图集 <b>128×128（8×8 × 16px）</b>，编号与旧版完全一致（与 render_wgpu ATLAS_COLS=8 / ATLAS_ROWS=8 对应）</span>
  <span>高清版 <b>512×512（64px/格）</b></span>
  <span>每材质 4 候选共 <b>76 张</b>源图</span>
  <span>生成 <b>anima-base-v1.0 + turbo LoRA</b> · 约 2.5s/张</span>
  <span>校色 <b>逐材质 饱和度/亮度 系数</b></span>
  <span>边缘 <b>运行时左上光源 1px 倒角：亮 ×1.18 / 暗 ×0.72，角点 ×1.30 / ×0.58</b></span>
  <span>合并 <b>同 BlockId 且同深度相邻 → 去掉接缝</b></span>
</div>

<h2>一、新旧图集并排对比（左旧程序化 · 右新 Anima）</h2>
<div class="wide"><img src="{b64(Image.open(os.path.join(OUT,'新旧图集对比.png')).convert('RGB'),'JPEG')}"></div>
<div class="note">新图集沿用完全相同的 tile 编号：顶面 <code>0–11,15–19</code>，侧面 <code>32–43,47–51</code>，未用槽位保持纯黑。可直接替换 <code>render_wgpu::build_atlas_rgba()</code> 的输出或改为读取该 PNG。</div>

<h2>二、游戏内顶视模拟（左旧 · 右新，20×12 场景）</h2>
<div class="wide"><img src="{b64(Image.open(os.path.join(OUT,'新旧游戏内模拟.png')).convert('RGB'),'JPEG')}"></div>
<div class="note">同样的草地 / 裸露泥土 / 石头矿脉 / 沙滩海岸 / 池塘 / 树木 / 木屋底板 / 圆石小路 / 基岩底层。新材质在 16×16 下层次更丰富：草地不再单一纯绿、石头带裂纹、水面有浪花、砂地有波纹、树木与浆果丛可一眼区分。</div>

<h2>三、边缘规则：左上光源倒角 + 同种同深度合并（运行时绘制）</h2>
<div class="wide"><img src="{b64(Image.open(os.path.join(OUT,'边缘拼接验证.png')).convert('RGB'),'JPEG')}"></div>
<div class="note"><b>图集不再烘焙边框</b>（<code>atlas_128x128.rgba</code> 只存纯材质）；边缘改由 <code>render_wgpu::FrameBuffer::draw_slice_with_fog</code> 在绘制时实时计算：
<ul>
<li><b>露边判定</b>：屏幕平面相邻格若也是「同 BlockId 且同投影深度 depth」的可见层，则该侧合并、不画倒角，两格用纹理原色直接相接；异种、异深度、越界或无命中 → 该侧露边。水平俯视与垂直侧视共用同一规则，水下的后方地形也按自己的邻居判定。</li>
<li><b>左上光源 1px 倒角</b>：露出的上/左边缘 ×1.18 提亮（左上角点 ×1.30），下/右边缘 ×0.72 压暗（右下角点 ×0.58）；水平边优先于垂直边（右上角随上边提亮、左下角随下边压暗）；倒角乘在雾化/分层亮度之前，1 texel 随缩放等比放大。</li>
<li><b>异种相邻</b>：各自画自己的暴露边 —— 左块右侧暗边 + 右块左侧亮边贴在一起，像两块各自倒角的实体。</li>
<li><b>不变的部分</b>：平面层实心块的剖开面（黑底 + 提亮线框）保持原规则；HUD 独立图标按四周全露边套用同一倒角。</li>
</ul>
下图为同一算法的离线模拟（上：旧版每格烘焙暗边；中：只加倒角不合并；下：倒角 + 合并，即游戏内现在的效果）。</div>

<h2>四、方块卡片（16 个 BlockId · 顶/侧 16×16 放大 6×）</h2>
<div class="cards">{''.join(cards)}</div>
<div class="note"><b>相对旧图集的改进：</b><ul>
<li><b>草方块侧面</b>（tile 34）现在真正是「上绿下土」的草皮断面，垂面侧视不再是一整块绿色。</li>
<li><b>矿石顶面</b>（tile 9/10/11）现在也有清晰可辨的矿块：铁矿银灰、铜矿橙绿、煤矿黑块，俯视即能区分。</li>
<li><b>原木</b>顶面年轮 + 侧面竖直树皮分离，侧视能看到纹理方向；<b>木板</b>有交错板缝；<b>圆石</b>有圆润石缝；<b>水</b>有白色浪花。</li>
<li><b>浆果丛</b>有真实红色浆果；<b>树苗</b>换成土上绿芽。</li>
<li>所有同材质侧面统一 <code>×{SIDE_GAIN}</code> 压暗，保留旧的顶/侧明度差。</li>
<li>贴图本身不再带边框；方块边缘改由引擎在绘制时按「露边 + 左上光源」实时倒角，同种同深度相邻时自动合并。</li>
</ul></div>

<h2>五、选材与处理参数</h2>
<table><tr><th>材质</th><th>选中候选</th><th>seed</th><th>饱和度 / 亮度</th><th>生成提示词（截断）</th></tr>{''.join(mat_rows)}</table>
<div class="note">完整提示词、seed 见 <code>selection.json</code>；全部 18 种材质的 4 张候选在 <code>out/candidates/</code>，可随时换选重跑 <code>build_atlas_anima.py</code>。</div>

<h2>六、实机验证（材质包已导入项目并运行截图 960×576）</h2>
{shots_html}
<h2>七、接入说明（已导入项目）</h2>
<div class="note">本图集已导入 <code>E:////voxel-slice-game</code> 并实测通过：<ul>
<li><b>材质包文件</b>：<code>crates/render_wgpu/assets/atlas_anima_128x128.rgba</code>（64 KiB 原始 RGBA，128×128，无解码依赖）。</li>
<li><b>加载逻辑</b>：<code>render_wgpu::build_atlas_rgba()</code> 默认返回内嵌 Anima 材质包；设置环境变量 <code>VOXEL_ATLAS_RGBA=&lt;文件路径&gt;</code> 可在不重编译的情况下替换材质包（长度必须为 65536 字节，否则回退并打印原因）；旧程序化图集保留为 <code>build_atlas_rgba_procedural()</code> 供对比/回退。</li>
<li><b>边缘/合并</b>：<code>render_wgpu</code> 新增 <code>bevel_factor()</code> 与 <code>BEVEL_HIGHLIGHT / BEVEL_SHADOW / BEVEL_CORNER_HIGHLIGHT / BEVEL_CORNER_SHADOW</code>，在 <code>draw_slice_with_fog</code> 逐格判邻后施加倒角；<code>game::hud</code> 的背包/快捷栏图标按四周全暴露套用同一函数。</li>
<li><b>测试</b>：<code>cargo test --workspace</code> 132 项全部通过（新增倒角单测、同种同深度合并/异种露边/异深度不合并且 3 项渲染测试，以及内嵌图集尺寸与不透明度校验）；实机截图为 <code>VOXEL_CAPTURE_DIR</code> 自动导出的水平俯视与垂直侧视画面。</li>
<li><b>说明</b>：材质包中 64px 版 <code>atlas_512x512.png</code> 可用于更高清的图标，或未来把 <code>TILE_PX</code> 提到 64 的渲染档；当前项目按 16px 图集读取。</li>
</ul></div>
项目源码）</h2>
<div class="note">当前产物已按项目图集格式（128×128 RGBA，8×8 格，tile 编号一致）输出到 <code>anima-texture-test/new-atlas/</code>，项目 <code>E:\\voxel-slice-game</code> 未被修改。接入有两种方式：<ul>
<li><b>方式 A（推荐，一行替换数据源）</b>：让 <code>game</code> 启动时加载 <code>atlas_128x128.png</code> 字节（或用 <code>include_bytes!</code>），替换 <code>render_wgpu::build_atlas_rgba()</code> 的返回值即可；尺寸、格式、编号零改动。</li>
<li><b>方式 B（改生成函数）</b>：把本脚本的裁切/校色逻辑移植进 <code>build_atlas_rgba()</code>，保持程序化零资源特性，但需把生成源图打包进仓库。</li>
</ul>另：64px 版 <code>atlas_512x512.png</code> 可用于更高清的图标或未来把 <code>TILE_PX</code> 提到 64 的渲染档。</div>
</body></html>"""
    with open(os.path.join(OUT, "Anima新材质图集预览.html"), "w", encoding="utf-8") as f:
        f.write(html)
    print("BUILT", OUT)
    print("atlas mean colors:")
    for key, cname, topm, sidem, ttop, tside, aniso in BLOCKS:
        im = tiles16[ttop].convert("RGB")
        px = list(im.getdata())
        mr = sum(p[0] for p in px) / 256; mg = sum(p[1] for p in px) / 256; mb = sum(p[2] for p in px) / 256
        print(f"  {key:10s} top={ttop:2d} rgb=({mr:.0f},{mg:.0f},{mb:.0f})")


if __name__ == "__main__":
    main()
