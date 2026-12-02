"""Regenerate the bundled Windows document icons (Pillow, bold sans-serif TTF)."""
import argparse
import io
from pathlib import Path
import struct

from PIL import Image, ImageDraw, ImageFont


ROOT = Path(__file__).resolve().parents[1]
SIZES = (16, 20, 24, 32, 40, 48, 64, 96, 128, 256)
PALETTES = (
    ("zip zipx", "#116459", "#DFF5EB"),
    ("rar", "#873D65", "#F7E8F1"),
    ("7z", "#335E95", "#E6EFFA"),
    ("tar tgz tbz2 txz tzst cpio ar", "#874C28", "#FAEDDB"),
    ("gz bz2 xz zst lz4 lz", "#54498A", "#EFECFA"),
    ("iso dmg wim", "#3B6577", "#E6F2F5"),
)


def draw_icon(label, size, font_file):
    ink, paper = next(((ink, paper) for names, ink, paper in PALETTES
                       if label in names.split()), ("#41615F", "#E7F1EF"))
    # Draw at four times the largest output size for smooth corners and folds.
    scale = 4
    im = Image.new("RGBA", (256 * scale, 256 * scale))
    draw = ImageDraw.Draw(im)

    def box(points):
        return tuple(value * scale for value in points)

    def rounded(bounds, radius, fill):
        draw.rounded_rectangle(box(bounds), radius * scale, fill)

    def sheet(left, top, right, bottom, corner, fold, fill):
        rounded((left, top, right, bottom), corner, fill)
        # Clip the upper-right corner along the diagonal.
        draw.polygon([box((right - fold, top)), box((right, top)),
                      box((right, top + fold))], fill=(0, 0, 0, 0))

    sheet(33, 8, 221, 247, 17, 51, ink)
    # The inner cutout shares the diagonal with the outer silhouette.
    sheet(39, 14, 215, 241, 12, 47, paper)
    draw.polygon([box((167, 9)), box((220, 62)), box((179, 62)),
                  box((167, 51))], fill=ink)
    small = size < 32
    track_bottom = 181 if small else 127
    for i, y in enumerate(range(14, track_bottom - 23, 11)):
        x = 109 if i % 2 else 123
        draw.rectangle(box((x, y, x + 16, y + 10)), fill=ink)
    rounded((108, track_bottom - 24, 140, track_bottom + 19), 10, ink)
    rounded((118, track_bottom - 6, 130, track_bottom + 9), 5, paper)
    if small:
        rounded((35, 207, 219, 237), 7, ink)
    else:
        rounded((22, 159, 230, 225), 11, ink)
        font = ImageFont.truetype(font_file, (51 if len(label) <= 3 else 47) * scale)
        draw.text(box((126, 192)), label.upper(), font=font, fill="white", anchor="mm",
                  stroke_width=0)
    return im.resize((size, size), Image.Resampling.LANCZOS)


def write_icon(path, label, font):
    images = []
    for size in SIZES:
        stream = io.BytesIO()
        draw_icon(label, size, font).save(stream, format="PNG")
        images.append(stream.getvalue())
    offset = 6 + 16 * len(images)
    with path.open("wb") as out:
        out.write(struct.pack("<HHH", 0, 1, len(images)))
        for size, image in zip(SIZES, images):
            out.write(struct.pack("<BBBBHHII", size % 256, size % 256, 0, 0,
                                  1, 32, len(image), offset))
            offset += len(image)
        out.writelines(images)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("font", help="Path to Arial Bold or equivalent")
    args = parser.parse_args()
    out = ROOT / "icons/archive"
    out.mkdir(exist_ok=True)
    extensions = (ROOT / "packaging/windows/extensions.txt").read_text().split()
    for name in ["arc", *(ext[1:] for ext in extensions)]:
        write_icon(out / (name + ".ico"), name, args.font)
