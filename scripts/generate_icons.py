"""Icon generation utility for ControllerStats.

Processes the generated artwork into multiple required formats:
- High-resolution PNG for documentation
- Multi-resolution Windows ICO (16x16 up to 256x256), embedded into the EXE by build.rs
"""

from __future__ import annotations

import sys
from pathlib import Path
from PIL import Image


def generate_icons(source_path: Path, assets_dir: Path) -> None:
    """Generate all application icon assets from a high-resolution source image.

    Args:
        source_path: Path to the input square image.
        assets_dir: Destination folder for application assets (e.g. ./assets).
    """
    if not source_path.is_file():
        raise FileNotFoundError(f"Source icon not found at: {source_path}")

    assets_dir.mkdir(parents=True, exist_ok=True)

    print(f"[+] Loading source icon from: {source_path}")
    with Image.open(source_path) as img:
        # Convert to RGBA for clean alpha-channel handling
        rgba_img = img.convert("RGBA")

        # 1. High-resolution 512x512 master PNG
        master_png = assets_dir / "app_icon.png"
        img_512 = rgba_img.resize((512, 512), Image.Resampling.LANCZOS)
        img_512.save(master_png, format="PNG", optimize=True)
        print(f"[OK] Saved master PNG: {master_png} (512x512)")

        # 2. Multi-resolution Windows ICO file
        # Standard Windows icon sizes: 16, 24, 32, 48, 64, 128, 256
        ico_sizes: list[tuple[int, int]] = [
            (16, 16),
            (24, 24),
            (32, 32),
            (48, 48),
            (64, 64),
            (128, 128),
            (256, 256),
        ]
        master_ico = assets_dir / "app.ico"
        rgba_img.save(
            master_ico,
            format="ICO",
            sizes=ico_sizes,
        )
        print(f"[OK] Saved Windows ICO: {master_ico} (layers: {ico_sizes})")


if __name__ == "__main__":
    project_root = Path(__file__).resolve().parent.parent
    # Quellbild als Argument, sonst das vorhandene PNG im assets-Ordner
    source_candidate = (
        Path(sys.argv[1]) if len(sys.argv) > 1 else project_root / "assets" / "app_icon.png"
    )
    dest_assets = project_root / "assets"

    try:
        generate_icons(source_candidate, dest_assets)
        print("[*] All application icons successfully generated.")
    except Exception as exc:
        print(f"[!] Error generating icons: {exc}", file=sys.stderr)
        sys.exit(1)
