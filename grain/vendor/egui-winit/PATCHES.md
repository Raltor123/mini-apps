# Modification locale d'egui-winit 0.32.3

Seul changement (src/lib.rs, gestion de la commande « coller ») : quand le presse-papiers ne contient
pas de texte, la touche Ctrl+V est transmise à l'application au lieu d'être avalée. Sans cela, coller une
capture d'écran (image seule) ne produit aucun événement. Le reste du crate est inchangé ; licences
MIT et Apache-2.0 conservées. À retirer si egui transmet un jour un événement pour les images.
