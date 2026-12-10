#!/usr/bin/env python3
"""
Generate placeholder icons for DiskRipper.
Run: python scripts/generate_icons.py
For production, replace with real designed icons.
"""

import struct
import zlib
import os

def create_png(width, height, r, g, b):
    """Create a minimal PNG file with solid color."""
    def chunk(chunk_type, data):
        c = chunk_type + data
        return struct.pack('>I', len(data)) + c + struct.pack('>I', zlib.crc32(c) & 0xffffffff)
    
    header = b'\x89PNG\r\n\x1a\n'
    ihdr = chunk(b'IHDR', struct.pack('>IIBBBBB', width, height, 8, 2, 0, 0, 0))
    raw = b''
    for y in range(height):
        raw += b'\x00' + bytes([r, g, b]) * width
    idat = chunk(b'IDAT', zlib.compress(raw))
    iend = chunk(b'IEND', b'')
    return header + ihdr + idat + iend

def create_ico(png_by_size):
    """Wrap PNGs in a valid ICO container (Vista+ PNG-compressed entries)."""
    # png_by_size: list of (width, png_bytes)
    header = struct.pack('<HHH', 0, 1, len(png_by_size))
    entries = b''
    offset = 6 + 16 * len(png_by_size)
    body = b''
    for width, png in png_by_size:
        dim = 0 if width >= 256 else width  # 0 means 256
        entries += struct.pack('<BBBBHHII', dim, dim, 0, 0, 1, 32, len(png), offset)
        body += png
        offset += len(png)
    return header + entries + body

def create_icns(png_by_size):
    """Wrap PNGs in a valid ICNS container."""
    # OSType per size: ic07=128, ic08=256, ic09=512, ic10=1024
    type_for = {128: b'ic07', 256: b'ic08', 512: b'ic09', 1024: b'ic10'}
    chunks = b''
    for width, png in png_by_size:
        ostype = type_for[width]
        chunks += ostype + struct.pack('>I', len(png) + 8) + png
    return b'icns' + struct.pack('>I', len(chunks) + 8) + chunks

def main():
    icons_dir = os.path.join(os.path.dirname(os.path.dirname(__file__)), 'diskripper-app', 'icons')
    os.makedirs(icons_dir, exist_ok=True)

    # Blue color #3b82f6
    r, g, b = 59, 130, 246

    print(f"Generating placeholder icons in {icons_dir}...")

    # Generate PNG icons
    icons = [
        (32, '32x32.png'),
        (128, '128x128.png'),
        (256, '128x128@2x.png'),
        (512, 'icon.png'),
    ]

    pngs = {}
    for size, name in icons:
        png = create_png(size, size, r, g, b)
        pngs[size] = png
        path = os.path.join(icons_dir, name)
        with open(path, 'wb') as f:
            f.write(png)
        print(f"  Created {name} ({size}x{size})")

    # Valid ICO container wrapping the PNG sizes.
    ico_path = os.path.join(icons_dir, 'icon.ico')
    with open(ico_path, 'wb') as f:
        f.write(create_ico([(32, pngs[32]), (128, pngs[128]), (256, pngs[256])]))
    print("  Created icon.ico")

    # Valid ICNS container wrapping the PNG sizes.
    icns_path = os.path.join(icons_dir, 'icon.icns')
    with open(icns_path, 'wb') as f:
        f.write(create_icns([(128, pngs[128]), (256, pngs[256]), (512, pngs[512])]))
    print("  Created icon.icns")

    
    print("\nDone! Replace with real icons for production.")
    print(f"\nIcons in {icons_dir}:")
    for f in os.listdir(icons_dir):
        size = os.path.getsize(os.path.join(icons_dir, f))
        print(f"  {f} ({size} bytes)")

if __name__ == '__main__':
    main()
