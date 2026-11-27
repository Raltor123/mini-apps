#!/usr/bin/env python3
"""Sonde GPU : ONNX Runtime + plugin WebGPU (Dawn → Vulkan) sur un modèle de Grain.

Répond à trois questions avant d'écrire la moindre ligne de Rust :
  1. Dawn voit-il votre carte (RX 5700 XT) ?
  2. Le résultat est-il le même que sur le CPU ?
  3. Est-ce vraiment plus rapide ?

Installation, dans un venv jetable (rien à garder ensuite) :
    python -m venv /tmp/gpu && /tmp/gpu/bin/pip install onnxruntime onnxruntime-ep-webgpu numpy
    /tmp/gpu/bin/python probe_webgpu.py                      # modèle par défaut de Grain
    /tmp/gpu/bin/python probe_webgpu.py --model un_autre.onnx

Il faut le chargeur Vulkan (paquet `vulkan-icd-loader`) et le pilote RADV (`vulkan-radeon`).
Le script ne touche à aucune image : il envoie une tuile de bruit au modèle.
"""

import argparse
import os
import sys
import time


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument(
        "--model",
        default=os.path.join(
            os.environ.get("GRAIN_MODELS")
            or os.path.join(os.environ.get("XDG_DATA_HOME") or os.path.expanduser("~/.local/share"), "grain", "models"),
            "scunet_color_real_psnr_t512.onnx",
        ),
    )
    ap.add_argument("--runs", type=int, default=3, help="passages chronométrés après le premier (défaut 3)")
    ap.add_argument("--ep-name", default="webgpu", help="sous-chaîne du nom de l'EP à chercher (défaut webgpu)")
    ap.add_argument("--skip-cpu", action="store_true", help="ne mesure pas le CPU (compare seulement si possible)")
    args = ap.parse_args()

    try:
        import numpy as np
        import onnxruntime as ort
    except ImportError as e:
        print(f"Module manquant : {e}. Voir l'installation en tête de ce fichier.")
        return 2

    print(f"onnxruntime {ort.__version__}")
    if not os.path.isfile(args.model):
        print(f"Modèle introuvable : {args.model}")
        return 2

    if "webgpu" in args.ep_name.lower():
        try:
            import onnxruntime_ep_webgpu as wg
        except ImportError:
            print("Module `onnxruntime_ep_webgpu` absent : pip install onnxruntime-ep-webgpu")
            return 2
        ort.register_execution_provider_library("webgpu", wg.get_library_path())

    wanted = args.ep_name.lower()
    devices = [d for d in ort.get_ep_devices() if wanted in d.ep_name.lower()]
    print("Périphériques EP vus :", [d.ep_name for d in ort.get_ep_devices()])
    if not devices:
        print(
            "\nAucun périphérique WebGPU. Causes habituelles : chargeur Vulkan ou pilote absent "
            "(vérifiez `vulkaninfo --summary`), onnxruntime < 1.24.4, ou adaptateur logiciel "
            "(llvmpipe) ignoré par Dawn."
        )
        return 1
    d = devices[0]
    hw = getattr(d, "device", None)
    print(
        f"Périphérique retenu : {d.ep_name} — vendeur EP {getattr(d, 'ep_vendor', '?')}"
        + (f", matériel {getattr(hw, 'type', '?')} / {getattr(hw, 'vendor', '?')}" if hw is not None else "")
    )

    so_gpu = ort.SessionOptions()
    so_gpu.log_severity_level = 2  # avertissements : y figurent les nœuds repliés sur le CPU
    so_gpu.add_provider_for_devices([d], {})
    t = time.time()
    gpu = ort.InferenceSession(args.model, so_gpu)
    print(f"Chargement GPU : {time.time() - t:.1f} s (EP actifs : {gpu.get_providers()})")

    inp = gpu.get_inputs()[0]
    shape = [s if isinstance(s, int) else (512 if i >= 2 else 1) for i, s in enumerate(inp.shape)]
    print(f"Entrée : {inp.name} {shape}")
    rng = np.random.RandomState(0)
    x = (rng.rand(*shape).astype(np.float32) * 0.3).clip(0, 1)

    t = time.time()
    y_gpu = gpu.run(None, {inp.name: x})[0]
    first = time.time() - t
    times = []
    for _ in range(args.runs):
        t = time.time()
        gpu.run(None, {inp.name: x})
        times.append(time.time() - t)
    gpu_t = sum(times) / len(times)
    print(f"GPU : 1er passage {first:.2f} s (compilation des shaders), ensuite {gpu_t:.2f} s par tuile")

    if args.skip_cpu:
        return 0
    cpu = ort.InferenceSession(args.model, providers=["CPUExecutionProvider"])
    cpu.run(None, {inp.name: x})  # échauffement
    t = time.time()
    y_cpu = cpu.run(None, {inp.name: x})[0]
    cpu_t = time.time() - t
    diff = np.abs(y_gpu - y_cpu)
    print(f"CPU : {cpu_t:.2f} s par tuile")
    print(f"Écart GPU/CPU : max {diff.max():.2e}, moyen {diff.mean():.2e}  (≲ 1e-3 attendu ; au-delà, ne pas utiliser)")
    print(f"Accélération : × {cpu_t / gpu_t:.1f}")

    # Photo de téléphone typique 4000×3000, tuiles de 512 px recouvertes de 32 px.
    h, w = shape[2], shape[3]
    step = max(1, h - 32)
    tiles = -(-4000 // step) * -(-3000 // step)
    print(
        f"\nEstimation pour 4000×3000 ({tiles} tuiles) : GPU ≈ {tiles * gpu_t / 60:.1f} min, "
        f"CPU ≈ {tiles * cpu_t / 60:.1f} min"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
