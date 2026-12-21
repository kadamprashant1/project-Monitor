from PIL import Image, ImageDraw, ImageFilter
import math

S = 1024
img = Image.new("RGBA", (S, S), (0, 0, 0, 0))

# diagonal gradient
grad = Image.new("RGBA", (S, S))
gp = grad.load()
for y in range(S):
    for x in range(S):
        t = (x + y) / (2 * (S - 1))
        if t < 0.5:
            u = t / 0.5
            c = (int(96 + (122 - 96) * u), int(216 + (140 - 216) * u), int(255 + (255 - 255) * u), 255)
        else:
            u = (t - 0.5) / 0.5
            c = (int(122 + (176 - 122) * u), int(140 + (124 - 140) * u), int(255 + (255 - 255) * u), 255)
        gp[x, y] = c

mask = Image.new("L", (S, S), 0)
md = ImageDraw.Draw(mask)
md.rounded_rectangle((48, 48, S - 48, S - 48), radius=232, fill=255)
img.paste(grad, (0, 0), mask)

# soft top-left glass sheen
sheen = Image.new("RGBA", (S, S), (0, 0, 0, 0))
sd = ImageDraw.Draw(sheen)
sd.ellipse((-180, -320, S + 120, S * 0.55), fill=(255, 255, 255, 46))
sheen = sheen.filter(ImageFilter.GaussianBlur(48))
img = Image.alpha_composite(img, Image.composite(sheen, Image.new("RGBA", (S, S), (0, 0, 0, 0)), mask))

d = ImageDraw.Draw(img)
# inner border
d.rounded_rectangle((60, 60, S - 60, S - 60), radius=222, outline=(255, 255, 255, 110), width=10)

# monitor
white = (255, 255, 255, 245)
d.rounded_rectangle((236, 292, 788, 648), radius=72, outline=white, width=48)
# stand
d.line((512, 652, 512, 742), fill=white, width=48)
d.line((392, 760, 632, 760), fill=white, width=48)
# rounded caps
for cx, cy in ((512, 760), (392, 760), (632, 760)):
    r = 24
    d.ellipse((cx - r, cy - r, cx + r, cy + r), fill=white)

# waveform inside monitor
pts = []
for i in range(0, 241):
    x = 300 + i * 1.7
    y = 470 - 78 * math.sin(i / 240 * math.pi * 2)
    pts.append((x, y))
d.line(pts, fill=white, width=44, joint="curve")
for p in (pts[0], pts[-1]):
    d.ellipse((p[0] - 22, p[1] - 22, p[0] + 22, p[1] + 22), fill=white)

# downscale
small = img.resize((256, 256), Image.LANCZOS)
small.save("assets/icon.png")
img.resize((512, 512), Image.LANCZOS).save("assets/icon-512.png")
small.save("assets/icon.ico", sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)])
print("icon written")
