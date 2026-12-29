#!/usr/bin/env python3
"""v39.7：从仓库桌面图标（Alan 白底极简 ALAN 连字图标 public/logos/app-logo.png）生成 iOS AppIcon 全套尺寸。

iOS 要求 AppIcon 为不透明、无 alpha 的方形图；app-logo.png 是带圆角透明边的 512×512 图标，
这里把透明圆角补成纯白底色（Alan 图标本身就是白底），再按既有 Tauri iOS 图标文件名生成全部 PNG。

用法：python3 scripts/build-ios-icons.py
输出：src-tauri/icons/ios/AppIcon-*.png
"""
from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
SRC = ROOT / "public" / "logos" / "app-logo.png"
OUT_DIR = ROOT / "src-tauri" / "icons" / "ios"
# v39.7：Alan 图标是白底，透明圆角统一补纯白，导出不透明 RGB 方形图。
BG = (255, 255, 255)
# (文件名, 像素边长) —— 与 Tauri iOS AppIcon.appiconset 既有 18 个文件名一一对应。
TARGETS = [
    ("AppIcon-20x20@1x.png", 20),
    ("AppIcon-20x20@2x-1.png", 40),
    ("AppIcon-20x20@2x.png", 40),
    ("AppIcon-20x20@3x.png", 60),
    ("AppIcon-29x29@1x.png", 29),
    ("AppIcon-29x29@2x-1.png", 58),
    ("AppIcon-29x29@2x.png", 58),
    ("AppIcon-29x29@3x.png", 87),
    ("AppIcon-40x40@1x.png", 40),
    ("AppIcon-40x40@2x-1.png", 80),
    ("AppIcon-40x40@2x.png", 80),
    ("AppIcon-40x40@3x.png", 120),
    ("AppIcon-512@2x.png", 1024),
    ("AppIcon-60x60@2x.png", 120),
    ("AppIcon-60x60@3x.png", 180),
    ("AppIcon-76x76@1x.png", 76),
    ("AppIcon-76x76@2x.png", 152),
    ("AppIcon-83.5x83.5@2x.png", 167),
]


def main() -> None:
    logo = Image.open(SRC).convert("RGBA")
    big = 1024
    up = logo.resize((big, big), Image.Resampling.LANCZOS)
    canvas = Image.new("RGBA", (big, big), BG + (255,))
    canvas.alpha_composite(up)
    flat = canvas.convert("RGB")
    OUT_DIR.mkdir(parents=True, exist_ok=True)
    for name, size in TARGETS:
        img = flat.resize((size, size), Image.Resampling.LANCZOS) if size != big else flat
        img.convert("RGB").save(OUT_DIR / name, format="PNG", optimize=True)
    print(f"generated {len(TARGETS)} iOS icons from {SRC.relative_to(ROOT)} -> {OUT_DIR.relative_to(ROOT)}")


if __name__ == "__main__":
    main()
