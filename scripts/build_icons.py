from __future__ import annotations

import io
import math
import struct
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET
from pathlib import Path


def render_svg_to_png_bytes(svg_path: Path, size: int) -> bytes:
    """优先使用本机渲染器输出高质量抗锯齿 PNG；若不可用则回退到纯 Python 光栅化。"""
    # 1. cairosvg
    try:
        import cairosvg  # type: ignore

        return cairosvg.svg2png(url=str(svg_path), output_width=size, output_height=size)
    except Exception:
        pass

    # 2. Inkscape CLI
    for exe in ("inkscape", "inkscape.exe"):
        try:
            with tempfile.NamedTemporaryFile(suffix=".png", delete=False) as tmp:
                tmp_path = Path(tmp.name)
            try:
                proc = subprocess.run(
                    [exe, str(svg_path), "--export-type=png", f"--export-filename={tmp_path}", "-w", str(size), "-h", str(size)],
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.DEVNULL,
                    check=False,
                )
                if proc.returncode == 0 and tmp_path.exists() and tmp_path.stat().st_size > 0:
                    return tmp_path.read_bytes()
            finally:
                tmp_path.unlink(missing_ok=True)
        except OSError:
            pass

    # 3. 纯 Python 回退（无需第三方库，按 logo.svg 几何绘制 2x 超采样抗锯齿）
    return render_fallback_png(svg_path, size)


def _clamp(v: float, lo: float = 0.0, hi: float = 1.0) -> float:
    return lo if v < lo else hi if v > hi else v


def _lerp(a: float, b: float, t: float) -> float:
    return a + (b - a) * t


def _dist_to_segment(px: float, py: float, ax: float, ay: float, bx: float, by: float) -> float:
    vx, vy = bx - ax, by - ay
    wx, wy = px - ax, py - ay
    denom = vx * vx + vy * vy
    t = 0.0 if denom == 0 else _clamp((wx * vx + wy * vy) / denom)
    dx, dy = px - (ax + t * vx), py - (ay + t * vy)
    return math.hypot(dx, dy)


def _sd_round_box(px: float, py: float, x0: float, y0: float, x1: float, y1: float, r: float) -> float:
    cx = (x0 + x1) * 0.5
    cy = (y0 + y1) * 0.5
    hx = (x1 - x0) * 0.5 - r
    hy = (y1 - y0) * 0.5 - r
    qx = abs(px - cx) - hx
    qy = abs(py - cy) - hy
    return math.hypot(max(qx, 0.0), max(qy, 0.0)) + min(max(qx, qy), 0.0) - r


def render_fallback_png(svg_path: Path, size: int) -> bytes:
    """零依赖回退渲染器，对齐 icons/logo.svg 的构图与配色。"""
    _ = ET.parse(svg_path)  # 校验 SVG 合法性
    scale = 64.0 / size
    rgba = bytearray(size * size * 4)

    # 2x2 网格超采样
    offsets = (-0.25, 0.25)

    for y in range(size):
        for x in range(size):
            r_acc = g_acc = b_acc = a_acc = 0.0
            for oy in offsets:
                for ox in offsets:
                    px = (x + 0.5 + ox) * scale
                    py = (y + 0.5 + oy) * scale

                    # 背景渐变 (#1d4ed8 -> #2563eb -> #0284c7)
                    t_bg = _clamp((px + py - 10.0) / 104.0)
                    if t_bg < 0.55:
                        k = t_bg / 0.55
                        bg_r = _lerp(0x1D, 0x25, k)
                        bg_g = _lerp(0x4E, 0x63, k)
                        bg_b = _lerp(0xD8, 0xEB, k)
                    else:
                        k = (t_bg - 0.55) / 0.45
                        bg_r = _lerp(0x25, 0x02, k)
                        bg_g = _lerp(0x63, 0x84, k)
                        bg_b = _lerp(0xEB, 0xC7, k)

                    # 顶部轻微高光
                    shine = _clamp(1.0 - math.hypot(px - 14.0, py - 10.0) / 38.0) * 0.20
                    bg_r = _lerp(bg_r, 255.0, shine)
                    bg_g = _lerp(bg_g, 255.0, shine)
                    bg_b = _lerp(bg_b, 255.0, shine)

                    cr, cg, cb, ca = bg_r, bg_g, bg_b, 1.0

                    # 文件夹背板（含左上标签）
                    d_tab = _sd_round_box(px, py, 14.0, 17.0, 33.5, 28.0, 4.0)
                    d_back = _sd_round_box(px, py, 14.0, 20.5, 50.0, 47.5, 4.5)
                    d_folder = min(d_tab, d_back)
                    if d_folder < 0.6:
                        alpha = _clamp(0.5 - d_folder)
                        cr = _lerp(cr, 0xBA, alpha)
                        cg = _lerp(cg, 0xE6, alpha)
                        cb = _lerp(cb, 0xFD, alpha)

                    # 前景白卡
                    d_card = _sd_round_box(px, py, 14.0, 23.0, 50.0, 47.5, 4.5)
                    if d_card < 0.6:
                        alpha = _clamp(0.5 - d_card)
                        cr = _lerp(cr, 255.0, alpha)
                        cg = _lerp(cg, 255.0, alpha)
                        cb = _lerp(cb, 255.0, alpha)

                    # 蓝色上箭头 (26.5, 41.5 -> 26.5, 29.5)
                    d_up = min(
                        _dist_to_segment(px, py, 26.5, 41.5, 26.5, 29.5),
                        min(
                            _dist_to_segment(px, py, 26.5, 29.5, 22.3, 33.7),
                            _dist_to_segment(px, py, 26.5, 29.5, 30.7, 33.7),
                        ),
                    ) - 1.5
                    if d_up < 0.6:
                        alpha = _clamp(0.5 - d_up)
                        cr = _lerp(cr, 0x25, alpha)
                        cg = _lerp(cg, 0x63, alpha)
                        cb = _lerp(cb, 0xEB, alpha)

                    # 橙色下箭头 (37.5, 29.0 -> 37.5, 41.0)
                    d_dn = min(
                        _dist_to_segment(px, py, 37.5, 29.0, 37.5, 41.0),
                        min(
                            _dist_to_segment(px, py, 37.5, 41.0, 33.3, 36.8),
                            _dist_to_segment(px, py, 37.5, 41.0, 41.7, 36.8),
                        ),
                    ) - 1.5
                    if d_dn < 0.6:
                        alpha = _clamp(0.5 - d_dn)
                        cr = _lerp(cr, 0xF5, alpha)
                        cg = _lerp(cg, 0x9E, alpha)
                        cb = _lerp(cb, 0x0B, alpha)

                    # 外框圆角遮罩
                    d_outer = _sd_round_box(px, py, 3.0, 3.0, 61.0, 61.0, 14.0)
                    mask = _clamp(0.5 - d_outer)

                    r_acc += cr * mask
                    g_acc += cg * mask
                    b_acc += cb * mask
                    a_acc += ca * mask

            inv = 1.0 / 4.0
            idx = (y * size + x) * 4
            rgba[idx] = int(_clamp(r_acc * inv, 0.0, 255.0))
            rgba[idx + 1] = int(_clamp(g_acc * inv, 0.0, 255.0))
            rgba[idx + 2] = int(_clamp(b_acc * inv, 0.0, 255.0))
            rgba[idx + 3] = int(_clamp(a_acc * inv * 255.0, 0.0, 255.0))

    return _encode_rgba_png(size, size, bytes(rgba))


def _encode_rgba_png(width: int, height: int, rgba: bytes) -> bytes:
    import zlib

    raw = bytearray()
    stride = width * 4
    for y in range(height):
        raw.append(0)  # filter type 0
        raw.extend(rgba[y * stride : (y + 1) * stride])

    def chunk(tag: bytes, data: bytes) -> bytes:
        import binascii

        crc = binascii.crc32(tag + data) & 0xFFFFFFFF
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", crc)

    ihdr = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
    idat = zlib.compress(bytes(raw), level=9)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", idat) + chunk(b"IEND", b"")


def _png_size(png: bytes) -> tuple[int, int]:
    w, h = struct.unpack(">II", png[16:24])
    return w, h


def build_ico(png_list: list[bytes]) -> bytes:
    """将多张 PNG 封装为标准 Windows ICO（Vista/Win10/11 均原生支持 PNG 条目）。"""
    count = len(png_list)
    header = struct.pack("<HHH", 0, 1, count)
    offset = 6 + 16 * count
    entries = bytearray()
    blobs = bytearray()
    for png in png_list:
        w, h = _png_size(png)
        bw = 0 if w >= 256 else w
        bh = 0 if h >= 256 else h
        entries.extend(struct.pack("<BBBBHHII", bw, bh, 0, 0, 1, 32, len(png), offset))
        blobs.extend(png)
        offset += len(png)
    return header + bytes(entries) + bytes(blobs)


def main() -> int:
    root = Path(__file__).resolve().parent.parent
    svg_path = root / "icons" / "logo.svg"
    if not svg_path.exists():
        print(f"未找到 {svg_path}", file=sys.stderr)
        return 1

    # 1. 托盘图标 (32x32 PNG)
    tray_png = render_svg_to_png_bytes(svg_path, 32)
    (root / "icons" / "tray.png").write_bytes(tray_png)

    # 2. 应用图标 (256, 64, 48, 32, 16)
    app_ico = build_ico([render_svg_to_png_bytes(svg_path, s) for s in (256, 64, 48, 32, 16)])
    (root / "icons" / "icon.ico").write_bytes(app_ico)

    # 3. 网页回退图标 (32, 16)
    fav_ico = build_ico([render_svg_to_png_bytes(svg_path, s) for s in (32, 16)])
    (root / "icons" / "favicon.ico").write_bytes(fav_ico)

    print("已生成：icons/tray.png, icons/icon.ico, icons/favicon.ico")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())