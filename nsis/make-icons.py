"""从 icon.ico 合成 NSIS 安装包与卸载程序要用的图标。

两枚图标都以程序的 icon.ico 为底，右下角叠一个徽标：

- installer.ico: 绿色徽标 + 白色向下箭头与托盘 (表示安装)
- uninstaller.ico: 红色徽标 + 白色叉 (表示卸载)

徽标是只有左上角圆角的矩形，白色描边只画在上边、左上圆角与左边；右边与下边
贴着图标边缘，由程序图标自身的圆角轮廓裁切，不会凸出到透明区域。徽标尺寸、
圆角半径与描边宽度都按图标边长取比例，输出 16 / 24 / 32 / 48 / 64 / 128 / 256
七个尺寸，帧格式为 BMP (NSIS 对 PNG 压缩帧支持不稳，这里不用)。

只在改了 icon.ico 或调整徽标样式时才需要运行：

    python nsis\\make-icons.py

依赖 Pillow。产物 nsis\\icons\\installer.ico 与 nsis\\icons\\uninstaller.ico
提交进仓库，日常跑 nsis\\build.ps1 不会重新生成。
"""

import math
from pathlib import Path

from PIL import Image, ImageChops, ImageDraw

PROJECT_ROOT = Path(__file__).resolve().parent.parent
SOURCE = PROJECT_ROOT / "icon.ico"
OUT_DIR = Path(__file__).resolve().parent / "icons"

ICON_SIZE = 256
# 超采样倍数：先按 1024x1024 画，再缩小到各尺寸，圆角与斜线才有平滑边缘
SUPERSAMPLE = 4

# 徽标几何，全部是相对图标边长的比例：边长 0.25 的方块贴住右下角。
# 程序图标里的白色键盘到 0.75 左右结束，再大徽标的顶边/左边就会压在白色上，
# 白描边在白色上看不见，圆角与直边的连接也会被误看成断层。
BADGE_SIDE = 0.25
BADGE_RADIUS = 0.38
BADGE_STROKE = 0.024
# 图标自身圆角约 0.22，徽标贴边放置会被图标轮廓裁掉右下角，所以不再额外内缩
BADGE_INSET = 0.0

GREEN = (46, 160, 67, 255)
RED = (198, 40, 40, 255)
WHITE = (255, 255, 255, 255)

SIZES = [16, 24, 32, 48, 64, 128, 256]


def load_base() -> Image.Image:
    """读取 icon.ico 的 256x256 帧，统一成 RGBA。"""
    if not SOURCE.is_file():
        raise SystemExit(f"找不到源图标：{SOURCE}")
    image = Image.open(SOURCE)
    image.size = (ICON_SIZE, ICON_SIZE)
    return image.convert("RGBA")


def draw_badge(canvas: Image.Image, color: tuple[int, int, int, int], kind: str) -> None:
    """在画布右下角画徽标与中间的白字。"""
    size = canvas.size[0]
    draw = ImageDraw.Draw(canvas)

    right = size * (1 - BADGE_INSET)
    bottom = size * (1 - BADGE_INSET)
    side = BADGE_SIDE * size
    left = right - side
    top = bottom - side
    radius = BADGE_RADIUS * side
    line_width = max(2, round(BADGE_STROKE * size))

    steps = 64
    center_x = left + radius
    center_y = top + radius

    def sample_arc(
        arc_radius: float, start_deg: float, end_deg: float
    ) -> list[tuple[float, float]]:
        points = []
        for i in range(steps + 1):
            angle = math.radians(start_deg + (end_deg - start_deg) * i / steps)
            points.append(
                (
                    center_x + arc_radius * math.cos(angle),
                    center_y + arc_radius * math.sin(angle),
                )
            )
        return points

    # 填充：只有左上角是圆角，其余三个角保持直角 (右下角稍后由图标轮廓裁切)
    arc_points = sample_arc(radius, 180, 270)
    outline = [(left + radius, top), (right, top), (right, bottom), (left, bottom)]
    outline.extend(arc_points)
    draw.polygon(outline, fill=color)

    # 描边只画上边、左上圆角与左边；右边和下边不画。
    # 直接用一条有宽度的折线会带线端/拐角处理, 这里按内外两条弧围成闭合
    # 多边形填充, 圆弧与直边严格共用端点, 不会有台阶或锯齿。
    half = line_width / 2
    outer_arc = sample_arc(radius + half, 180, 270)
    inner_arc = sample_arc(radius - half, 270, 180)
    stroke_polygon = [
        outer_arc[-1],
        (right, top - half),
        (right, top + half),
        inner_arc[0],
        *inner_arc[1:],
        (left + half, bottom),
        (left - half, bottom),
        (left - half, top + radius),
        *outer_arc[1:],
    ]
    draw.polygon(stroke_polygon, fill=WHITE)

    center_x = (left + right) / 2
    center_y = (top + bottom) / 2
    if kind == "install":
        draw_install_glyph(draw, center_x, center_y, side)
    else:
        draw_uninstall_glyph(draw, center_x, center_y, side)


def draw_install_glyph(
    draw: ImageDraw.ImageDraw, center_x: float, center_y: float, side: float
) -> None:
    """白色向下箭头 + 托盘横线。"""
    width = max(3, round(0.055 * side))
    head = 0.13 * side
    shaft_bottom = center_y + 0.04 * side
    draw.line(
        [(center_x, center_y - 0.20 * side), (center_x, shaft_bottom)],
        fill=WHITE,
        width=width,
    )
    draw.polygon(
        [
            (center_x - head, shaft_bottom - 0.01 * side),
            (center_x + head, shaft_bottom - 0.01 * side),
            (center_x, shaft_bottom + head),
        ],
        fill=WHITE,
    )
    tray_y = center_y + 0.17 * side
    draw.line(
        [(center_x - 0.22 * side, tray_y), (center_x + 0.22 * side, tray_y)],
        fill=WHITE,
        width=width,
    )


def draw_uninstall_glyph(
    draw: ImageDraw.ImageDraw, center_x: float, center_y: float, side: float
) -> None:
    """白色叉，线端补圆点当作圆头。"""
    width = max(3, round(0.060 * side))
    arm = 0.13 * side
    for dx, dy in ((-1, -1), (-1, 1)):
        start = (center_x + dx * arm, center_y + dy * arm)
        end = (center_x - dx * arm, center_y - dy * arm)
        draw.line([start, end], fill=WHITE, width=width)
        for point in (start, end):
            draw.ellipse(
                [
                    point[0] - width / 2,
                    point[1] - width / 2,
                    point[0] + width / 2,
                    point[1] + width / 2,
                ],
                fill=WHITE,
            )


def compose(kind: str) -> Image.Image:
    """底图 + 徽标，并用底图自身的 alpha 裁掉图标圆角之外的部分。"""
    base = load_base()
    canvas = base.resize(
        (ICON_SIZE * SUPERSAMPLE, ICON_SIZE * SUPERSAMPLE), Image.LANCZOS
    )
    draw_badge(canvas, GREEN if kind == "install" else RED, kind)

    mask = base.resize(canvas.size, Image.LANCZOS).getchannel("A")
    canvas.putalpha(ImageChops.multiply(canvas.getchannel("A"), mask))
    return canvas


def write_ico(kind: str, path: Path) -> None:
    image = compose(kind)
    image.save(
        path,
        format="ICO",
        sizes=[(size, size) for size in SIZES],
        bitmap_format="bmp",
    )
    print(f"已生成 {path} ({path.stat().st_size} 字节，共 {len(SIZES)} 个尺寸)")


def main() -> None:
    OUT_DIR.mkdir(parents=True, exist_ok=True)
    write_ico("install", OUT_DIR / "installer.ico")
    write_ico("uninstall", OUT_DIR / "uninstaller.ico")


if __name__ == "__main__":
    main()
