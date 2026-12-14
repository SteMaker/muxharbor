#!/usr/bin/env python3
"""Generates the Muxharbor icon files in this folder (needs Pillow):
muxharbor.svg (scalable), muxharbor-<N>.png, muxharbor.ico (Windows) and
muxharbor-128.rgba (raw pixels for the window icon, embedded in the binary).

The design: a dark rounded square with tmux windows as tabs and three panes;
the active pane is framed in teal and shows a prompt.
"""
from pathlib import Path
from PIL import Image, ImageDraw

HERE = Path(__file__).parent
S = 1024  # design grid

BG_TOP, BG_BOTTOM = (36, 48, 66), (15, 21, 33)
RIM, RIM_W = (71, 85, 105), 10                     # keeps the edge visible on dark backgrounds
PANE, PANE_DIM = (10, 15, 26), (12, 18, 30)
TEAL, TAB, TEXT = (45, 212, 191), (71, 85, 105), (100, 116, 139)

BG = (64, 64, 960, 960, 200)                      # x0, y0, x1, y1, radius
TABS = [((160, 148, 340, 200), TEAL), ((364, 148, 544, 200), TAB), ((568, 148, 748, 200), TAB)]
PANES = [(160, 236, 508, 864), (532, 236, 864, 538), (532, 562, 864, 864)]
ACTIVE_STROKE = 22
LINES = [  # text lines in the inactive panes: (x0, y, x1)
    (572, 300, 800), (572, 356, 720), (572, 412, 830), (572, 468, 680),
    (572, 626, 780), (572, 682, 700), (572, 738, 820),
]
LINE_W = 24
CHEVRON = [(220, 330), (300, 400), (220, 470)]     # ">" polyline
CHEVRON_W = 40
CURSOR = (320, 446, 420, 486)                     # "_" block

# Small sizes (<= SMALL px): fewer, bolder shapes so the icon stays crisp.
SMALL = 32
SMALL_TABS = [((160, 136, 400, 208), TEAL), ((432, 136, 672, 208), TAB)]
SMALL_PANES = [(160, 248, 624, 864), (656, 248, 864, 864)]
SMALL_STROKE = 64
SMALL_CHEVRON = [(268, 380), (380, 492), (268, 604)]
SMALL_CHEVRON_W = 84
SMALL_CURSOR = (412, 560, 540, 624)


def render(size):
    small = size <= SMALL
    tabs = SMALL_TABS if small else TABS
    stroke = SMALL_STROKE if small else ACTIVE_STROKE
    chevron, chevron_w = (SMALL_CHEVRON, SMALL_CHEVRON_W) if small else (CHEVRON, CHEVRON_W)
    cursor = SMALL_CURSOR if small else CURSOR
    panes = SMALL_PANES if small else PANES
    k = 4 * size / S  # draw at 4x, then downsample for smooth edges
    W = round(4 * size)
    sc = lambda *v: [round(x * k) for x in v]
    img = Image.new("RGBA", (W, W), (0, 0, 0, 0))

    grad = Image.new("RGBA", (W, W))
    gd = ImageDraw.Draw(grad)
    for y in range(W):
        t = y / (W - 1)
        gd.line([(0, y), (W, y)], fill=tuple(round(a + (b - a) * t) for a, b in zip(BG_TOP, BG_BOTTOM)) + (255,))
    mask = Image.new("L", (W, W), 0)
    x0, y0, x1, y1, r = BG
    ImageDraw.Draw(mask).rounded_rectangle(sc(x0, y0, x1, y1), radius=round(r * k), fill=255)
    img.paste(grad, (0, 0), mask)

    d = ImageDraw.Draw(img)
    d.rounded_rectangle(sc(x0, y0, x1, y1), radius=round(r * k), outline=RIM, width=max(1, round(RIM_W * k)))
    for box, col in tabs:
        d.rounded_rectangle(sc(*box), radius=round(26 * k), fill=col)
    for i, box in enumerate(panes):
        d.rounded_rectangle(sc(*box), radius=round(36 * k), fill=PANE if i == 0 else PANE_DIM)
    a = panes[0]
    d.rounded_rectangle(sc(*a), radius=round(36 * k), outline=TEAL, width=round(stroke * k))
    for x0, y, x1 in [] if small else LINES:
        d.rounded_rectangle(sc(x0, y - LINE_W / 2, x1, y + LINE_W / 2), radius=round(LINE_W / 2 * k), fill=TEXT)
    d.line([tuple(sc(*p)) for p in chevron], fill=TEAL, width=round(chevron_w * k), joint="curve")
    for p in (chevron[0], chevron[2]):  # round caps
        cx, cy = sc(*p); rr = chevron_w * k / 2
        d.ellipse([cx - rr, cy - rr, cx + rr, cy + rr], fill=TEAL)
    d.rounded_rectangle(sc(*cursor), radius=round(8 * k), fill=TEAL)
    return img.resize((size, size), Image.LANCZOS)


def svg():
    rgb = lambda c: "#%02x%02x%02x" % c
    x0, y0, x1, y1, r = BG
    out = [
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {S} {S}" width="{S}" height="{S}">',
        '<defs><linearGradient id="bg" x1="0" y1="0" x2="0" y2="1">'
        f'<stop offset="0" stop-color="{rgb(BG_TOP)}"/><stop offset="1" stop-color="{rgb(BG_BOTTOM)}"/></linearGradient></defs>',
        f'<rect x="{x0}" y="{y0}" width="{x1-x0}" height="{y1-y0}" rx="{r}" fill="url(#bg)"/>',
        f'<rect x="{x0+RIM_W/2}" y="{y0+RIM_W/2}" width="{x1-x0-RIM_W}" height="{y1-y0-RIM_W}" rx="{r-RIM_W/2}" fill="none" stroke="{rgb(RIM)}" stroke-width="{RIM_W}"/>',
    ]
    for (a, b, c, e), col in TABS:
        out.append(f'<rect x="{a}" y="{b}" width="{c-a}" height="{e-b}" rx="26" fill="{rgb(col)}"/>')
    for i, (a, b, c, e) in enumerate(PANES):
        out.append(f'<rect x="{a}" y="{b}" width="{c-a}" height="{e-b}" rx="36" fill="{rgb(PANE if i == 0 else PANE_DIM)}"/>')
    a, b, c, e = PANES[0]; h = ACTIVE_STROKE / 2
    out.append(f'<rect x="{a+h}" y="{b+h}" width="{c-a-2*h}" height="{e-b-2*h}" rx="{36-h}" fill="none" stroke="{rgb(TEAL)}" stroke-width="{ACTIVE_STROKE}"/>')
    for x0_, y, x1_ in LINES:
        out.append(f'<line x1="{x0_+LINE_W/2}" y1="{y}" x2="{x1_-LINE_W/2}" y2="{y}" stroke="{rgb(TEXT)}" stroke-width="{LINE_W}" stroke-linecap="round"/>')
    pts = " ".join(f"{x},{y}" for x, y in CHEVRON)
    out.append(f'<polyline points="{pts}" fill="none" stroke="{rgb(TEAL)}" stroke-width="{CHEVRON_W}" stroke-linecap="round" stroke-linejoin="round"/>')
    a, b, c, e = CURSOR
    out.append(f'<rect x="{a}" y="{b}" width="{c-a}" height="{e-b}" rx="8" fill="{rgb(TEAL)}"/>')
    out.append("</svg>\n")
    return "\n".join(out)


if __name__ == "__main__":
    (HERE / "muxharbor.svg").write_text(svg())
    for n in (16, 32, 48, 64, 128, 256, 512):
        render(n).save(HERE / f"muxharbor-{n}.png", optimize=True)
    ico = [render(n) for n in (16, 24, 32, 48, 64, 128, 256)]
    ico[-1].save(HERE / "muxharbor.ico", sizes=[i.size for i in ico], append_images=ico[:-1])
    (HERE / "muxharbor-128.rgba").write_bytes(render(128).tobytes())
