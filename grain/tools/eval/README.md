# Banc d'essai synthétique

Dégrade des photos propres (celles livrées avec scikit-image, aucune photo personnelle) comme une
photo de nuit : très sombre, bruit de Poisson-Gauss, lissage de type ISP de téléphone, JPEG qualité
75 en 4:2:0. Les traitements sont comparés **après éclaircissement** (PSNR / SSIM contre la scène
propre éclaircie de la même façon), car c'est là que les défauts se voient.

    cargo build --release -p grain-cli
    pip install numpy opencv-python pillow scikit-image
    python3 tools/eval/compare.py     # entrée brute, NLM d'OpenCV, étapes isolées, préréglages
    python3 tools/eval/sweep.py       # balayage de paramètres

Limites : le bruit simulé est blanc et gaussien, celui d'un téléphone ne l'est pas ; les métriques
guident le réglage, elles ne remplacent pas le jugement à l'œil sur de vraies photos.
