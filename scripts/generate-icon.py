#!/usr/bin/env python3
"""Generate Remote Window brand icon assets for Windows (WinUI 3 & Rust) and ICO/PNG/RGBA outputs."""

from pathlib import Path
import shutil
from PIL import Image, ImageDraw, ImageFilter

ROOT = Path(__file__).resolve().parent.parent
ASSETS_DIR = ROOT / "assets"
WINUI_ASSETS_DIR = ROOT / "winui" / "RemoteWindow.WinUI" / "Assets"

SIZE = 1024
ICO_SIZES = [(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)]


def lerp(a: int, b: int, t: float) -> int:
    return int(round(a + (b - a) * t))


def make_vertical_gradient(w: int, h: int, top_rgb, bottom_rgb) -> Image.Image:
    grad = Image.new("RGBA", (w, h))
    px = grad.load()
    for y in range(h):
        t = y / max(1, h - 1)
        r = lerp(top_rgb[0], bottom_rgb[0], t)
        g = lerp(top_rgb[1], bottom_rgb[1], t)
        b = lerp(top_rgb[2], bottom_rgb[2], t)
        for x in range(w):
            px[x, y] = (r, g, b, 255)
    return grad


def rounded_mask(size: int, box, radius: int) -> Image.Image:
    mask = Image.new("L", (size, size), 0)
    d = ImageDraw.Draw(mask)
    d.rounded_rectangle(box, radius=radius, fill=255)
    return mask


def draw_icon() -> Image.Image:
    img = Image.new("RGBA", (SIZE, SIZE), (0, 0, 0, 0))

    # 1. Rounded dark-navy tile background with subtle gradient
    tile_box = (56, 56, SIZE - 56, SIZE - 56)
    tile_radius = 216
    tile_grad = make_vertical_gradient(SIZE, SIZE, (15, 25, 48), (9, 14, 28))
    tile_mask = rounded_mask(SIZE, tile_box, tile_radius)
    img.paste(tile_grad, (0, 0), tile_mask)

    # Subtle ambient radial glow behind monitor
    glow = Image.new("RGBA", (SIZE, SIZE), (0, 0, 0, 0))
    gd = ImageDraw.Draw(glow)
    gd.ellipse((170, 160, 854, 790), fill=(37, 99, 235, 95))
    gd.ellipse((320, 260, 760, 650), fill=(56, 189, 248, 55))
    glow = glow.filter(ImageFilter.GaussianBlur(70))
    glow_clipped = Image.new("RGBA", (SIZE, SIZE), (0, 0, 0, 0))
    glow_clipped.paste(glow, (0, 0), tile_mask)
    img = Image.alpha_composite(img, glow_clipped)

    # Tile crisp border (subtle blue-steel highlight)
    border_layer = Image.new("RGBA", (SIZE, SIZE), (0, 0, 0, 0))
    bd = ImageDraw.Draw(border_layer)
    bd.rounded_rectangle(tile_box, radius=tile_radius, outline=(59, 130, 246, 150), width=16)
    inner_box = (tile_box[0] + 10, tile_box[1] + 10, tile_box[2] - 10, tile_box[3] - 10)
    bd.rounded_rectangle(inner_box, radius=tile_radius - 10, outline=(148, 163, 184, 40), width=4)
    img = Image.alpha_composite(img, border_layer)

    # 2. Monitor outer bezel (gradient blue frame)
    mon_box = (176, 224, 848, 688)
    mon_radius = 68
    mon_grad = make_vertical_gradient(SIZE, SIZE, (96, 165, 250), (37, 99, 235))
    mon_shadow = Image.new("RGBA", (SIZE, SIZE), (0, 0, 0, 0))
    msd = ImageDraw.Draw(mon_shadow)
    msd.rounded_rectangle((176, 242, 848, 706), radius=mon_radius, fill=(2, 6, 23, 170))
    msd.rounded_rectangle((360, 744, 664, 816), radius=36, fill=(2, 6, 23, 150))
    mon_shadow = mon_shadow.filter(ImageFilter.GaussianBlur(22))
    img = Image.alpha_composite(img, mon_shadow)

    mon_mask = rounded_mask(SIZE, mon_box, mon_radius)
    img.paste(mon_grad, (0, 0), mon_mask)

    # Top specular edge on bezel
    draw = ImageDraw.Draw(img)
    draw.rounded_rectangle(mon_box, radius=mon_radius, outline=(186, 230, 253, 140), width=6)

    # 3. Inner display screen
    scr_box = (224, 272, 800, 640)
    scr_radius = 38
    scr_grad = make_vertical_gradient(SIZE, SIZE, (15, 23, 42), (10, 18, 36))
    scr_mask = rounded_mask(SIZE, scr_box, scr_radius)
    img.paste(scr_grad, (0, 0), scr_mask)

    # Screen content layer (clipped cleanly to screen)
    screen_art = Image.new("RGBA", (SIZE, SIZE), (0, 0, 0, 0))
    sd = ImageDraw.Draw(screen_art)

    # Back window hint (layered remote desktop feel)
    sd.rounded_rectangle((280, 326, 560, 520), radius=22, fill=(30, 41, 59, 220), outline=(71, 85, 105, 180), width=6)
    # Mini title dots on back window
    sd.ellipse((306, 350, 322, 366), fill=(100, 116, 139, 220))
    sd.ellipse((334, 350, 350, 366), fill=(100, 116, 139, 220))
    sd.ellipse((362, 350, 378, 366), fill=(100, 116, 139, 220))

    # Front active remote window card
    win_box = (376, 372, 738, 590)
    sd.rounded_rectangle(win_box, radius=24, fill=(17, 36, 70, 240), outline=(56, 189, 248, 235), width=8)
    # Front window top bar
    sd.rounded_rectangle((380, 376, 734, 428), radius=20, fill=(30, 64, 130, 235))
    sd.rectangle((380, 408, 734, 428), fill=(30, 64, 130, 235))
    sd.ellipse((406, 394, 424, 412), fill=(52, 211, 153, 255))
    sd.ellipse((438, 394, 456, 412), fill=(56, 189, 248, 255))
    sd.ellipse((470, 394, 488, 412), fill=(147, 197, 253, 220))

    # Subtle signal arcs in upper-right inside screen (representing low-latency UDP stream)
    arc_cx, arc_cy = 720, 336
    for r, alpha, w in ((38, 230, 10), (70, 165, 9), (102, 100, 8)):
        sd.arc(
            (arc_cx - r, arc_cy - r, arc_cx + r, arc_cy + r),
            start=190,
            end=265,
            fill=(56, 189, 248, alpha),
            width=w,
        )

    # Crisp remote pointer cursor overlapping the active window
    cursor_pts = [
        (522, 444),
        (522, 578),
        (556, 544),
        (586, 600),
        (612, 586),
        (582, 530),
        (628, 526),
    ]
    sd.polygon(
        [(x + 6, y + 8) for x, y in cursor_pts],
        fill=(2, 6, 23, 140),
    )
    sd.polygon(cursor_pts, fill=(248, 250, 252, 255))
    sd.line(cursor_pts + [cursor_pts[0]], fill=(14, 165, 233, 255), width=7, joint="curve")

    scr_clipped = Image.new("RGBA", (SIZE, SIZE), (0, 0, 0, 0))
    scr_clipped.paste(screen_art, (0, 0), scr_mask)
    img = Image.alpha_composite(img, scr_clipped)

    # 4. Monitor neck + emerald live-connection base bar
    draw = ImageDraw.Draw(img)
    draw.rounded_rectangle((468, 678, 556, 756), radius=14, fill=(59, 130, 246, 255))

    # Emerald base glow
    base_glow = Image.new("RGBA", (SIZE, SIZE), (0, 0, 0, 0))
    bgd = ImageDraw.Draw(base_glow)
    bgd.rounded_rectangle((340, 728, 684, 808), radius=40, fill=(16, 185, 129, 120))
    base_glow = base_glow.filter(ImageFilter.GaussianBlur(24))
    img = Image.alpha_composite(img, base_glow)

    base_box = (356, 738, 668, 796)
    base_grad = make_vertical_gradient(SIZE, SIZE, (52, 211, 153), (16, 185, 129))
    base_mask = rounded_mask(SIZE, base_box, 29)
    img.paste(base_grad, (0, 0), base_mask)

    draw = ImageDraw.Draw(img)
    draw.rounded_rectangle(base_box, radius=29, outline=(167, 243, 208, 170), width=5)

    return img


def main() -> None:
    ASSETS_DIR.mkdir(parents=True, exist_ok=True)
    WINUI_ASSETS_DIR.mkdir(parents=True, exist_ok=True)

    master = draw_icon()

    # 256x256 PNG
    png_256 = master.resize((256, 256), Image.Resampling.LANCZOS)
    png_path = ASSETS_DIR / "app_icon.png"
    png_256.save(png_path, format="PNG")

    # Multi-size ICO (save from highest-res master so Pillow resamples cleanly)
    ico_path = ASSETS_DIR / "app_icon.ico"
    master.save(ico_path, format="ICO", sizes=ICO_SIZES)

    # 64x64 raw RGBA bytes for egui::IconData (zero runtime PNG decode dependency)
    rgba_64 = master.resize((64, 64), Image.Resampling.LANCZOS).convert("RGBA")
    rgba_bytes = rgba_64.tobytes()
    assert len(rgba_bytes) == 64 * 64 * 4, f"Unexpected RGBA size: {len(rgba_bytes)}"
    rgba_path = ASSETS_DIR / "app_icon_64.rgba"
    rgba_path.write_bytes(rgba_bytes)

    # Copy into WinUI Assets folder
    shutil.copy2(ico_path, WINUI_ASSETS_DIR / "app_icon.ico")
    shutil.copy2(png_path, WINUI_ASSETS_DIR / "app_icon.png")

    print(f"Generated {png_path} ({png_path.stat().st_size} bytes)")
    print(f"Generated {ico_path} ({ico_path.stat().st_size} bytes)")
    print(f"Generated {rgba_path} ({rgba_path.stat().st_size} bytes)")
    print(f"Copied assets into {WINUI_ASSETS_DIR}")


if __name__ == "__main__":
    main()
