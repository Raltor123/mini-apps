"""Banc d'essai synthétique : dégrade une image propre comme une photo de nuit recompressée,
puis compare, *après éclaircissement*, ce que donnent différents traitements."""
import subprocess, os, sys, json, time
import numpy as np, cv2
from PIL import Image
from skimage import data
from skimage.metrics import structural_similarity, peak_signal_noise_ratio

HERE = os.path.dirname(os.path.abspath(__file__))
DATA = os.path.join(HERE, "data")
os.makedirs(DATA, exist_ok=True)
GRAIN = os.environ.get("GRAIN_BIN", os.path.join(HERE, "..", "..", "target", "release", "grain"))

def srgb2lin(v):
    v = np.asarray(v, np.float64)
    return np.where(v <= 0.04045, v / 12.92, ((v + 0.055) / 1.055) ** 2.4)

def lin2srgb(l):
    l = np.maximum(np.asarray(l, np.float64), 0)
    return np.where(l <= 0.0031308, 12.92 * l, 1.055 * np.power(l, 1 / 2.4) - 0.055)

def lift(v01, ev):
    """Même courbe que grain-denoise::output::lift."""
    lin = srgb2lin(np.clip(v01, 0, 1)); y = lin * 2.0 ** ev; k = 0.6
    y = np.where(y <= k, y, k + (1 - k) * (1 - np.exp(-(y - k) / (1 - k))))
    return lin2srgb(y)

def scenes():
    out = {}
    a = data.astronaut()[:512, :512]
    c = data.coffee()[:384, :576]
    r = data.rocket()[:416, :624]
    ch = data.chelsea()[:288, :448]
    for name, im in [("astronaut", a), ("coffee", c), ("rocket", r), ("chelsea", ch)]:
        h, w = im.shape[:2]
        out[name] = np.ascontiguousarray(im[: h // 16 * 16, : w // 16 * 16])
    return out

def degrade(img_u8, seed, a=1e-4, b=9e-8, ev=None, luma_blur=0.7, chroma_blur=2.0, qf=75):
    rng = np.random.default_rng(seed)
    lin = srgb2lin(img_u8 / 255.0)
    if ev is None:  # exposition telle que la luminance médiane vaille ~8/255
        med = np.median(lin @ np.array([0.2126, 0.7152, 0.0722]))
        ev = float(np.round(np.log2(med / srgb2lin(8 / 255.0)), 1))
    dark = lin * 2.0 ** -ev
    noisy = dark + np.sqrt(a * dark + b) * rng.standard_normal(dark.shape)
    srgb = lin2srgb(noisy).astype(np.float32)
    ycc = cv2.cvtColor(srgb, cv2.COLOR_RGB2YCrCb)
    ycc[..., 0] = cv2.GaussianBlur(ycc[..., 0], (0, 0), luma_blur)
    for k in (1, 2):
        ycc[..., k] = cv2.GaussianBlur(ycc[..., k], (0, 0), chroma_blur)
    srgb2 = cv2.cvtColor(ycc, cv2.COLOR_YCrCb2RGB)
    u8 = np.clip(np.round(srgb2 * 255), 0, 255).astype(np.uint8)
    path = os.path.join(DATA, f"in_{seed}.jpg")
    Image.fromarray(u8).save(path, "JPEG", quality=qf, subsampling=2)
    return path, lin2srgb(dark), ev

def grain_denoise(inp, out, *args):
    t = time.time()
    r = subprocess.run([GRAIN, "denoise", inp, "-o", out, "--sixteen-bit", *args], capture_output=True, text=True)
    if r.returncode:
        raise RuntimeError(r.stderr)
    return time.time() - t

def read16(path):
    im = cv2.imread(path, cv2.IMREAD_UNCHANGED)
    return cv2.cvtColor(im, cv2.COLOR_BGR2RGB).astype(np.float64) / 65535.0

def read8(path):
    return np.asarray(Image.open(path).convert("RGB"), np.float64) / 255.0

def metrics(test01, gt01, ev):
    a, b = lift(test01, ev), lift(gt01, ev)
    psnr = peak_signal_noise_ratio(b, a, data_range=1.0)
    ssim = structural_similarity(b, a, channel_axis=2, data_range=1.0)
    return psnr, ssim

def to_u8(x):
    return np.clip(np.round(x * 255), 0, 255).astype(np.uint8)
