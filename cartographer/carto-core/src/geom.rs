//! Angles et orientation.
//!
//! Conventions :
//! - un **cap** (bearing) est un angle en degrés, dans `[0, 360)`, compté dans
//!   le sens horaire depuis le nord magnétique, comme sur une boussole ;
//! - sur le plan, `y` pointe vers le bas : le « haut » du plan est `-y` ;
//! - `north_deg` d'un plan est la direction du nord magnétique sur le plan,
//!   comptée dans le sens horaire depuis le haut du plan (0 = le nord est en haut).

/// Ramène un angle en degrés dans `[0, 360)`.
pub fn normalize_deg(deg: f32) -> f32 {
    let d = deg.rem_euclid(360.0);
    // `rem_euclid` peut rendre exactement 360.0 pour de très petits négatifs.
    if d >= 360.0 { 0.0 } else { d }
}

/// Écart signé le plus court de `from` vers `to`, dans `(-180, 180]`.
pub fn delta_deg(from: f32, to: f32) -> f32 {
    let d = normalize_deg(to - from);
    if d > 180.0 { d - 360.0 } else { d }
}

/// Direction du segment `a → b` sur le plan, en degrés dans le sens horaire
/// depuis le haut du plan. `None` si les points sont confondus.
pub fn plan_angle(a: [f32; 2], b: [f32; 2]) -> Option<f32> {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    if dx == 0.0 && dy == 0.0 {
        return None;
    }
    Some(normalize_deg(dx.atan2(-dy).to_degrees()))
}

/// Cap magnétique du segment `a → b`, sachant où est le nord sur le plan.
pub fn bearing(a: [f32; 2], b: [f32; 2], north_deg: f32) -> Option<f32> {
    plan_angle(a, b).map(|t| normalize_deg(t - north_deg))
}

/// Le point `p` est-il dans le polygone (règle pair-impair) ?
pub fn point_in_polygon(p: [f32; 2], poly: &[[f32; 2]]) -> bool {
    let mut inside = false;
    let mut j = poly.len().wrapping_sub(1);
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[j]);
        if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0] {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Aire d'un polygone simple (formule du lacet).
pub fn polygon_area(poly: &[[f32; 2]]) -> f32 {
    let n = poly.len();
    (0..n).map(|i| poly[i][0] * poly[(i + 1) % n][1] - poly[(i + 1) % n][0] * poly[i][1]).sum::<f32>().abs() / 2.0
}

/// Centre de gravité d'un polygone simple (moyenne des sommets s'il est plat).
pub fn polygon_centroid(poly: &[[f32; 2]]) -> Option<[f32; 2]> {
    let n = poly.len();
    if n == 0 {
        return None;
    }
    let a = signed_area(poly);
    if a.abs() < 1e-6 {
        let (sx, sy) = poly.iter().fold((0.0, 0.0), |(x, y), p| (x + p[0], y + p[1]));
        return Some([sx / n as f32, sy / n as f32]);
    }
    let (mut cx, mut cy) = (0.0, 0.0);
    for i in 0..n {
        let (p, q) = (poly[i], poly[(i + 1) % n]);
        let c = p[0] * q[1] - q[0] * p[1];
        cx += (p[0] + q[0]) * c;
        cy += (p[1] + q[1]) * c;
    }
    Some([cx / (6.0 * a), cy / (6.0 * a)])
}

fn signed_area(poly: &[[f32; 2]]) -> f32 {
    let n = poly.len();
    (0..n).map(|i| poly[i][0] * poly[(i + 1) % n][1] - poly[(i + 1) % n][0] * poly[i][1]).sum::<f32>() / 2.0
}

fn cross(o: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
}

/// Découpe un polygone simple (convexe ou non) en triangles, par la méthode
/// des oreilles. Renvoie des triplets d'indices dans `poly`. Pour un contour
/// dégénéré (qui se croise), termine en éventail plutôt que d'échouer.
pub fn triangulate(poly: &[[f32; 2]]) -> Vec<[usize; 3]> {
    let n = poly.len();
    if n < 3 {
        return vec![];
    }
    let mut idx: Vec<usize> = (0..n).collect();
    if signed_area(poly) < 0.0 {
        idx.reverse();
    }
    let mut tris = Vec::with_capacity(n - 2);
    while idx.len() > 3 {
        let m = idx.len();
        let ear = (0..m).find(|&i| {
            let (a, b, c) = (poly[idx[(i + m - 1) % m]], poly[idx[i]], poly[idx[(i + 1) % m]]);
            if cross(a, b, c) <= 0.0 {
                return false; // sommet rentrant (ou plat)
            }
            idx.iter().all(|&j| {
                let p = poly[j];
                p == a || p == b || p == c || !(cross(a, b, p) >= 0.0 && cross(b, c, p) >= 0.0 && cross(c, a, p) >= 0.0)
            })
        });
        match ear {
            Some(i) => {
                tris.push([idx[(i + m - 1) % m], idx[i], idx[(i + 1) % m]]);
                idx.remove(i);
            }
            None => {
                for k in 1..m - 1 {
                    tris.push([idx[0], idx[k], idx[k + 1]]);
                }
                return tris;
            }
        }
    }
    tris.push([idx[0], idx[1], idx[2]]);
    tris
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn normalize() {
        assert!(close(normalize_deg(370.0), 10.0));
        assert!(close(normalize_deg(-90.0), 270.0));
        assert_eq!(normalize_deg(-1e-9), 0.0);
        assert!(close(delta_deg(350.0, 10.0), 20.0));
        assert!(close(delta_deg(10.0, 350.0), -20.0));
        assert!(close(delta_deg(0.0, 180.0), 180.0));
    }

    #[test]
    fn plan_angles() {
        let o = [0.0, 0.0];
        assert!(close(plan_angle(o, [0.0, -1.0]).unwrap(), 0.0)); // haut
        assert!(close(plan_angle(o, [1.0, 0.0]).unwrap(), 90.0)); // droite
        assert!(close(plan_angle(o, [0.0, 1.0]).unwrap(), 180.0)); // bas
        assert!(close(plan_angle(o, [-1.0, 0.0]).unwrap(), 270.0)); // gauche
        assert_eq!(plan_angle(o, o), None);
    }

    #[test]
    fn polygons() {
        let square = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        assert!(point_in_polygon([5.0, 5.0], &square));
        assert!(!point_in_polygon([15.0, 5.0], &square));
        assert!(!point_in_polygon([5.0, 5.0], &square[..2]));
        assert!(close(polygon_area(&square), 100.0));
        // Forme en L : le creux n'est pas dedans.
        let l = [[0.0, 0.0], [10.0, 0.0], [10.0, 4.0], [4.0, 4.0], [4.0, 10.0], [0.0, 10.0]];
        assert!(!point_in_polygon([7.0, 7.0], &l));
        assert!(point_in_polygon([2.0, 7.0], &l));
    }

    #[test]
    fn centroids() {
        let square = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        assert_eq!(polygon_centroid(&square), Some([5.0, 5.0]));
        let rev: Vec<_> = square.iter().rev().copied().collect();
        let c = polygon_centroid(&rev).unwrap();
        assert!(close(c[0], 5.0) && close(c[1], 5.0));
        // L : le centre de gravité se décale vers la partie la plus massive.
        let l = [[0.0, 0.0], [10.0, 0.0], [10.0, 2.0], [2.0, 2.0], [2.0, 10.0], [0.0, 10.0]];
        let c = polygon_centroid(&l).unwrap();
        assert!(c[0] < 5.0 && c[1] < 5.0);
        assert_eq!(polygon_centroid(&[]), None);
    }

    #[test]
    fn triangulation_covers_the_polygon() {
        let l = [[0.0, 0.0], [10.0, 0.0], [10.0, 4.0], [4.0, 4.0], [4.0, 10.0], [0.0, 10.0]];
        for poly in [l.to_vec(), l.iter().rev().copied().collect()] {
            let tris = triangulate(&poly);
            assert_eq!(tris.len(), poly.len() - 2);
            let total: f32 = tris.iter().map(|t| polygon_area(&[poly[t[0]], poly[t[1]], poly[t[2]]])).sum();
            assert!(close(total, polygon_area(&poly)), "{total}");
            // Aucun triangle dans le creux du L.
            for t in &tris {
                assert!(!point_in_polygon([7.0, 7.0], &[poly[t[0]], poly[t[1]], poly[t[2]]]));
            }
        }
        assert!(triangulate(&l[..2]).is_empty());
    }

    #[test]
    fn bearings_follow_north() {
        let o = [0.0, 0.0];
        // Nord en haut : aller vers la droite, c'est l'est.
        assert!(close(bearing(o, [1.0, 0.0], 0.0).unwrap(), 90.0));
        // Nord à droite du plan : aller vers la droite, c'est le nord.
        assert!(close(bearing(o, [1.0, 0.0], 90.0).unwrap(), 0.0));
        // ... et aller vers le haut, c'est l'ouest.
        assert!(close(bearing(o, [0.0, -1.0], 90.0).unwrap(), 270.0));
    }
}
