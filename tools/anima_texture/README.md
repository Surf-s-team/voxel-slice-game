# Anima 材质生成流水线（`tools/anima_texture/`）

用本地部署的 **Anima**（ComfyUI，默认 `http://127.0.0.1:8188`，模型 `anima-base-v1.0` + `anima-turbo-lora-v0.1`）生成 18 种方块材质，再裁切 / 校色 / 缩采样成 16×16，按项目 tile 编号拼成 `128×128` 图集。

## 文件

| 文件 | 作用 |
|---|---|
| `anima_test.py` | ComfyUI HTTP 驱动：提交 prompt 图、轮询 `/history`、下载 `/view` 结果并写 JSON 元数据；也是 `gen_materials.py` 的公共库 |
| `gen_materials.py` | 批量生成候选：18 种材质 × 4 候选（turbo LoRA 512×512，约 3 分钟），输出 `out/candidates/<材质>_<k>.png` 与 `out/candidates_meta.json` |
| `build_atlas_anima.py` | 按 `CHOSEN` 选材 → 校色(`ADJUST`) → 裁切(草方块侧面去天空) → BOX 缩到 16×16 → 按 `BLOCKS` 的 tile 编号拼 `new-atlas/atlas_128x128.png`（另出 512×512 高清版、单块 tiles16、对比图与预览 HTML） |
| `selection.json` | 本次采用的 18 个候选编号、seed、完整提示词、校色与边缘参数（仅供追溯，脚本本身用内置常量） |

## 复现步骤

```bash
# 1) 启动本地 Anima/ComfyUI（默认 127.0.0.1:8188，可用 ANIMA_SERVER 覆盖）
# 2) 生成候选（约 3 分钟，可重复执行；已有同名文件会跳过或覆盖）
python gen_materials.py
# 3) 组装图集 → new-atlas/atlas_128x128.png
python build_atlas_anima.py
# 4) 导出为游戏直接读取的原始 RGBA（128×128×4 = 65536 字节）
python -c "from PIL import Image; Image.open('new-atlas/atlas_128x128.png').convert('RGBA').save('../../crates/render_wgpu/assets/atlas_anima_128x128.rgba')"
```

不重新编译也可换包：`VOXEL_ATLAS_RGBA=<raw rgba 路径>`（字节数必须为 65536，否则打印原因并回退到内嵌材质包）。

## 约定

- 图集 **只存纯材质，不烘焙任何边框 / 描边**；方块边缘的左上光源倒角与「同种同深度相邻合并」由 `render_wgpu` 运行时计算（见根目录 `UPDATE.md`）。
- tile 编号与程序化图集一致：顶面 tile 0–31、侧面 tile 32–63，`ATLAS_COLS = ATLAS_ROWS = 8`，每格 16×16。
- 候选原图（约 29 MB）不随仓库提交，需要时用 `gen_materials.py` 重新生成；`selection.json` 里的 seed 与提示词可精确复现本次选中的 18 张。
