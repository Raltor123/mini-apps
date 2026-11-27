import os, sys
import numpy as np, cv2
from evallib import *

CONFIGS = {
    "entrée seule": None,
    "cv2 NLM h=3": "cv2",
    "déblocage seul": ["--strength", "0", "--chroma", "0"],
    "luma seule": ["--deblock", "0", "--chroma", "0"],
    "chroma seule": ["--deblock", "0", "--strength", "0"],
    "léger": ["--preset", "light"],
    "équilibré": [],
    "fort": ["--preset", "strong"],
}

def run(variant):
    kw = dict(a=1e-4) if variant == "weak" else dict(a=4e-4, luma_blur=0.5)
    res = {k: [] for k in CONFIGS}
    for i, (name, img) in enumerate(scenes().items()):
        path, gt, ev = degrade(img, 100 + i, **kw)
        inp8 = read8(path)
        for k, cfg in CONFIGS.items():
            if cfg is None:
                out = inp8
            elif cfg == "cv2":
                bgr = cv2.cvtColor(to_u8(inp8), cv2.COLOR_RGB2BGR)
                d = cv2.fastNlMeansDenoisingColored(bgr, None, 3, 3, 7, 21)
                out = cv2.cvtColor(d, cv2.COLOR_BGR2RGB) / 255.0
            else:
                o = os.path.join(DATA, "out.png")
                grain_denoise(path, o, *cfg)
                out = read16(o)
            res[k].append(metrics(out, gt, ev))
    print(f"--- bruit {variant} ---")
    for k, v in res.items():
        v = np.array(v)
        print(f"{k:16s} PSNR {v[:,0].mean():6.2f} dB   SSIM {v[:,1].mean():.4f}")

for v in ("weak", "strong"):
    run(v)
