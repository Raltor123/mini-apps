import sys, numpy as np, os
from evallib import *
CONFIGS = {
 "équilibré (réf.)": [],
 "shifts 8": ["--shifts", "8"],
 "shifts 2": ["--shifts", "2"],
 "deblock 0.5": ["--deblock", "0.5"],
 "strength 0.8": ["--strength", "0.8"],
 "strength 1.3": ["--strength", "1.3"],
 "detail 0": ["--detail", "0"],
 "detail 0.3": ["--detail", "0.3"],
 "chroma 0.6": ["--chroma", "0.6"],
 "chroma 1.5": ["--chroma", "1.5"],
 "chroma 2.0": ["--chroma", "2.0"],
}
res = {k: [] for k in CONFIGS}
for variant, kw in (("weak", dict(a=1e-4)), ("strong", dict(a=4e-4, luma_blur=0.5))):
    for i, (name, img) in enumerate(scenes().items()):
        path, gt, ev = degrade(img, 200 + i, **kw)
        for k, cfg in CONFIGS.items():
            o = os.path.join(DATA, "o.png"); grain_denoise(path, o, *cfg)
            res[k].append(metrics(read16(o), gt, ev))
for k, v in res.items():
    v = np.array(v); print(f"{k:18s} PSNR {v[:,0].mean():6.2f}  SSIM {v[:,1].mean():.4f}")
