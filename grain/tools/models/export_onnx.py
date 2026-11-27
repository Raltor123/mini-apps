#!/usr/bin/env python3
"""Exporte un modèle de débruitage en ONNX à taille fixe, pour la crate grain-nn.

    pip install torch onnx onnxruntime onnxscript timm einops numpy
    python3 tools/models/export_onnx.py scunet-real          # écrit dans ~/.local/share/grain/models

Pourquoi une taille fixe : SCUNet découpe l'image en fenêtres 8×8 avec des reshape à tailles
connues ; un graphe statique est plus sûr et plus rapide dans ONNX Runtime. Grain découpe de
toute façon l'image en tuiles de cette taille et recolle les recouvrements.

Le script télécharge les poids officiels (GitHub) et le code du réseau, exporte, puis compare la
sortie d'ONNX Runtime à celle de PyTorch sur une image bruitée : l'export n'est accepté que si
l'écart maximal reste sous 1e-3 (sur des valeurs dans [0, 1]).
"""
import argparse
import hashlib
import os
import sys
import urllib.request

MODELS = {
    # id Grain: (poids, code du réseau, constructeur)
    "scunet-real": dict(
        weights="https://github.com/cszn/KAIR/releases/download/v1.0/scunet_color_real_psnr.pth",
        source="https://raw.githubusercontent.com/cszn/SCUNet/main/models/network_scunet.py",
        module="network_scunet",
        build="SCUNet(in_nc=3, config=[4, 4, 4, 4, 4, 4, 4], dim=64)",
        stem="scunet_color_real_psnr",
        sha256="fa78899ba2caec9d235a900e91d96c689da71c42029230c2028b00f09f809c2e",
    ),
    "scunet-real-gan": dict(
        weights="https://github.com/cszn/KAIR/releases/download/v1.0/scunet_color_real_gan.pth",
        source="https://raw.githubusercontent.com/cszn/SCUNet/main/models/network_scunet.py",
        module="network_scunet",
        build="SCUNet(in_nc=3, config=[4, 4, 4, 4, 4, 4, 4], dim=64)",
        stem="scunet_color_real_gan",
        sha256="892c83f812c59173273b74f4f34a14ecaf57a2fdb68df056664589beb55c966e",
    ),
}


def fetch(url, dest):
    if not os.path.exists(dest):
        print("téléchargement", url)
        urllib.request.urlretrieve(url, dest)
    return dest


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("model", choices=sorted(MODELS))
    ap.add_argument("--tile", type=int, default=512, help="côté de la tuile (multiple de 64)")
    ap.add_argument("--out", default=os.path.expanduser("~/.local/share/grain/models"))
    ap.add_argument("--work", default=os.path.join(os.path.expanduser("~"), ".cache", "grain-export"))
    args = ap.parse_args()
    if args.tile % 64:
        sys.exit("la tuile doit être un multiple de 64")
    spec = MODELS[args.model]
    os.makedirs(args.out, exist_ok=True)
    os.makedirs(args.work, exist_ok=True)

    import numpy as np
    import onnx
    import onnxruntime as ort
    import torch

    weights = fetch(spec["weights"], os.path.join(args.work, spec["stem"] + ".pth"))
    got = hashlib.sha256(open(weights, "rb").read()).hexdigest()
    if got != spec["sha256"]:
        sys.exit(
            f"empreinte inattendue pour {weights}\n  attendu {spec['sha256']}\n  obtenu  {got}\n"
            "Le fichier a changé chez l'auteur ou le téléchargement est corrompu : supprimez-le et relancez, "
            "ou vérifiez la source avant de continuer."
        )
    src = fetch(spec["source"], os.path.join(args.work, spec["module"] + ".py"))
    # Le fichier d'origine importe `thop` (comptage de FLOPs) pour son bloc de test : inutile ici.
    text = open(src, encoding="utf-8").read().replace("from thop import profile", "")
    open(src, "w", encoding="utf-8").write(text)
    sys.path.insert(0, args.work)
    mod = __import__(spec["module"])
    net = eval(spec["build"], vars(mod))
    state = torch.load(weights, map_location="cpu", weights_only=True)
    net.load_state_dict(state, strict=True)
    net.eval()

    t = args.tile
    out_path = os.path.join(args.out, f"{spec['stem']}_t{t}.onnx")
    dummy = torch.rand(1, 3, t, t)
    with torch.no_grad():
        torch.onnx.export(
            net, dummy, out_path, input_names=["input"], output_names=["output"],
            opset_version=17, dynamo=False, do_constant_folding=True,
        )
    onnx.checker.check_model(onnx.load(out_path))

    # Vérification numérique contre PyTorch.
    g = torch.Generator().manual_seed(1)
    clean = torch.linspace(0.05, 0.9, t).view(1, 1, 1, t).repeat(1, 3, t, 1)
    noisy = (clean + 0.08 * torch.randn(clean.shape, generator=g)).clamp(0, 1)
    with torch.no_grad():
        ref = net(noisy).numpy()
    sess = ort.InferenceSession(out_path, providers=["CPUExecutionProvider"])
    got = sess.run(None, {"input": noisy.numpy()})[0]
    err = float(np.abs(ref - got).max())
    print(f"écart max PyTorch / ONNX Runtime : {err:.2e}")
    if err > 1e-3:
        os.remove(out_path)
        sys.exit("export refusé : écart trop grand")
    sha = hashlib.sha256(open(out_path, "rb").read()).hexdigest()
    print(out_path, os.path.getsize(out_path) // 1024 // 1024, "Mio, sha256", sha)


if __name__ == "__main__":
    main()
