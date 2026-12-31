"""Generate an embedded 12x12 CJK bitmap font (Rust source) from simhei.ttf.

Only characters actually used by the Chinese settings UI are rasterized, keeping
the generated Rust file small and dependency-free at runtime.
"""
from pathlib import Path
from PIL import Image, ImageDraw, ImageFont

ROOT = Path(__file__).resolve().parent.parent
CHARS = (
    "设置字体语言中文英文雾化曲线对数二次最大近色远模糊加载半径缩放"
    "自动跳上一格开关水平模式启用关闭按住方向键选择修改绑定按键回车"
    "取消保存新键冲突固定返回退出标题体积视图俯视侧视"
    "已为请深度颜界面前后左右跃互挖掘切换旋转朝剖下物品背包暂停读重小滚轮素片投影或"
    "仅限本平面世界亮度半个方块昼夜"
    "，。：（）/+-.0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz "
)
FONT_PATH = Path(r"C:\Windows\Fonts\simhei.ttf")
OUT = ROOT / "crates" / "game" / "src" / "cjk_font.rs"
RASTERIZE_ALL = False  # 仅把 CHARS 中缺失的字追加进现有字库，保持既有点阵字节不变

W, H, SCALE = 12, 12, 4


def rasterize(ch: str, font: ImageFont.FreeTypeFont) -> str:
    img = Image.new("L", (W * SCALE, H * SCALE), 0)
    draw = ImageDraw.Draw(img)
    draw.text((0, -2 * SCALE), ch, font=font, fill=255)
    rows = []
    for y in range(H):
        bits = 0
        for x in range(W):
            # 取 4×4 块平均亮度，阈值 96 产生清晰 1bit 像素
            box = img.crop((x * SCALE, y * SCALE, (x + 1) * SCALE, (y + 1) * SCALE))
            if sum(box.getdata()) / (SCALE * SCALE) >= 96:
                bits |= 1 << (W - 1 - x)
        rows.append(f"0x{bits:03X}")
    return f"    ('{ch}', [{', '.join(rows)}]),"


def main() -> None:
    font = ImageFont.truetype(str(FONT_PATH), 12 * SCALE)
    seen: set[str] = set()
    lines = [
        "//! 内置 12×12 中文点阵字库（由 tools/gen_cjk_font.py 从 simhei.ttf 生成）。",
        "//! 每项为 12 行 u16（bit11 为最左列），运行时零字体/系统依赖。",
        "pub(crate) const CJK_FONT: &[(char, [u16; 12])] = &[",
    ]
    if RASTERIZE_ALL:
        for ch in CHARS:
            if ch in seen or ch == " ":
                continue
            seen.add(ch)
            lines.append(rasterize(ch, font))
    else:
        # 增量模式：保留现有字库的点阵字节，仅追加 CHARS 中缺失的新字
        if OUT.exists():
            for line in OUT.read_text(encoding="utf-8").splitlines():
                if line.startswith("    ('") and line.endswith("),"):
                    ch = line[6]
                    if ch not in seen:
                        seen.add(ch)
                        lines.append(line)
        for ch in CHARS:
            if ch in seen or ch == " ":
                continue
            seen.add(ch)
            lines.append(rasterize(ch, font))
    lines.append("];")
    OUT.write_text("\n".join(lines) + "\n", encoding="utf-8")
    print(f"wrote {len(seen)} glyphs to {OUT} ({OUT.stat().st_size} bytes)")


if __name__ == "__main__":
    main()
