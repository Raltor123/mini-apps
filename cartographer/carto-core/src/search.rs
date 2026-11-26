//! Recherche de sa position dans le plan à partir des angles des couloirs
//! observés sur place.
//!
//! À un carrefour, on relève la direction de chaque couloir (à la boussole,
//! ou à vue). Chaque nœud du plan est comparé : on cherche la meilleure
//! façon d'associer les angles observés à ses sorties. On peut ensuite
//! prendre un couloir et décrire le carrefour suivant : seuls restent les
//! endroits qui expliquent toute la séquence.
//!
//! Deux modes :
//! - **absolu** : les angles sont des caps magnétiques (boussole fiable) ;
//! - **relatif** : seule compte la disposition des couloirs entre eux
//!   (boussole absente ou perturbée) ; l'orientation est inconnue à chaque
//!   carrefour.

use crate::geom::delta_deg;
use crate::{Edge, NodeId, Plan};

/// Ce qu'on relève à un endroit.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Observation {
    /// Directions des couloirs, en degrés (caps magnétiques en mode absolu).
    pub bearings: Vec<f32>,
    /// Couloir pris pour aller à l'observation suivante (indice dans
    /// `bearings`).
    pub taken: Option<usize>,
    /// Couloir par lequel on est arrivé (indice dans `bearings`) : il doit
    /// être le passage effectivement emprunté, quel que soit son angle (le
    /// couloir a pu tourner en chemin). En mode relatif, il fixe aussi
    /// l'orientation du carrefour.
    pub arrival: Option<usize>,
    /// Tous les couloirs de ce carrefour ont été relevés : l'endroit doit en
    /// avoir exactement autant. Sinon il peut en avoir plus (pas encore vus).
    pub complete: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Absolute,
    Relative,
}

/// Une explication possible des observations.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    /// Nœud de chaque observation ; le dernier est l'endroit où l'on est.
    pub nodes: Vec<NodeId>,
    /// Tous les nœuds traversés, du premier carrefour au dernier (coudes
    /// compris) : le chemin parcouru, à surligner.
    pub path: Vec<NodeId>,
    /// Coût total (degrés d'écart cumulés) : plus bas = mieux.
    pub cost: f32,
    /// Écart angulaire moyen entre angles observés et sorties du plan.
    pub mean_error_deg: f32,
    /// Plus grand écart d'un angle relevé.
    pub max_error_deg: f32,
    /// Passages qui correspondent aux couloirs relevés, à chaque carrefour
    /// (y compris ceux d'arrivée).
    pub corridors: Vec<(NodeId, NodeId)>,
}

impl Candidate {
    pub fn here(&self) -> NodeId {
        *self.nodes.last().expect("au moins une observation")
    }
}

/// Un endroit n'est retenu que si aucun angle relevé n'est à plus de ce
/// nombre de degrés de son couloir...
pub const MAX_ANGLE_ERROR_DEG: f32 = 30.0;
/// ... et si l'écart moyen ne dépasse pas celui-ci.
pub const MAX_MEAN_ERROR_DEG: f32 = 18.0;
/// Coût d'une sortie en plus des couloirs relevés (carrefour pas encore
/// validé) : départage en faveur des endroits qui ont juste ce qu'on a vu.
const EXTRA_EXIT_COST: f32 = 3.0;
/// Nombre de séquences gardées d'une observation à la suivante.
const BEAM: usize = 400;
/// Au-delà de ce nombre de sorties, l'affectation exacte coûte trop : on
/// procède de proche en proche.
const EXACT_MAX_EXITS: usize = 7;
/// Longueur maximale d'un couloir suivi d'un carrefour au suivant (nœuds).
const MAX_WALK: usize = 200;

/// Une sortie d'un nœud : le passage et son cap depuis ce nœud.
struct Exit<'a> {
    edge: &'a Edge,
    bearing: f32,
}

fn exits<'a>(plan: &'a Plan, id: NodeId) -> Vec<Exit<'a>> {
    plan.edges
        .iter()
        .filter(|e| e.touches(id) && e.a != e.b)
        .filter_map(|edge| Some(Exit { edge, bearing: plan.edge_bearing(edge, id)? }))
        .collect()
}

/// Meilleure affectation des angles observés (décalés de `offset`) aux
/// sorties : (somme des écarts, sortie de chaque observation).
fn assign(observed: &[f32], exits: &[f32], offset: f32) -> Option<(f32, Vec<usize>)> {
    let (k, n) = (observed.len(), exits.len());
    if k > n {
        return None;
    }
    let err = |o: usize, e: usize| delta_deg(observed[o] + offset, exits[e]).abs();
    if n <= EXACT_MAX_EXITS {
        // Toutes les affectations injectives (au plus 7!/0! = 5040).
        #[allow(clippy::too_many_arguments)]
        fn rec(
            o: usize,
            k: usize,
            n: usize,
            used: &mut [bool],
            cur: &mut Vec<usize>,
            sum: f32,
            best: &mut Option<(f32, Vec<usize>)>,
            err: &dyn Fn(usize, usize) -> f32,
        ) {
            if best.as_ref().is_some_and(|b| sum >= b.0) {
                return;
            }
            if o == k {
                *best = Some((sum, cur.clone()));
                return;
            }
            for e in 0..n {
                if !used[e] {
                    used[e] = true;
                    cur.push(e);
                    rec(o + 1, k, n, used, cur, sum + err(o, e), best, err);
                    cur.pop();
                    used[e] = false;
                }
            }
        }
        let mut best = None;
        rec(0, k, n, &mut vec![false; n], &mut Vec::with_capacity(k), 0.0, &mut best, &err);
        best
    } else {
        // De proche en proche : la paire la plus proche d'abord.
        let mut pairs: Vec<(f32, usize, usize)> =
            (0..k).flat_map(|o| (0..n).map(move |e| (o, e))).map(|(o, e)| (err(o, e), o, e)).collect();
        pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut map = vec![usize::MAX; k];
        let (mut used, mut sum) = (vec![false; n], 0.0);
        for (d, o, e) in pairs {
            if map[o] == usize::MAX && !used[e] {
                map[o] = e;
                used[e] = true;
                sum += d;
            }
        }
        Some((sum, map))
    }
}

/// Résultat de la comparaison d'un nœud à une observation.
struct Match {
    /// Écarts cumulés : plus bas = mieux.
    cost: f32,
    /// Somme des écarts d'angle (angles relevés seulement).
    error_sum: f32,
    /// Plus grand écart d'un angle relevé.
    max_error: f32,
    /// Sortie du nœud de chaque angle observé.
    assignment: Vec<usize>,
}

/// Compare un nœud (caps de ses sorties) à une observation. Si le carrefour
/// est validé (`complete`), le nœud doit avoir exactement autant de sorties
/// que de couloirs relevés (couloir d'arrivée compris) ; sinon au moins
/// autant, chaque sortie en plus coûtant un peu.
///
/// `arrival` : (angle observé, sortie) imposés — le couloir d'arrivée est
/// forcément le passage emprunté ; il ne compte pas dans l'écart.
fn match_node(
    observed: &[f32],
    exit_bearings: &[f32],
    mode: Mode,
    arrival: Option<(usize, usize)>,
    complete: bool,
) -> Option<Match> {
    if observed.len() > exit_bearings.len() || (complete && observed.len() != exit_bearings.len()) {
        return None;
    }
    let (offset, assignment) = match arrival {
        Some((ao, ae)) => {
            if ao >= observed.len() || ae >= exit_bearings.len() {
                return None;
            }
            let obs_idx: Vec<usize> = (0..observed.len()).filter(|&i| i != ao).collect();
            let ex_idx: Vec<usize> = (0..exit_bearings.len()).filter(|&j| j != ae).collect();
            let obs_rest: Vec<f32> = obs_idx.iter().map(|&i| observed[i]).collect();
            let ex_rest: Vec<f32> = ex_idx.iter().map(|&j| exit_bearings[j]).collect();
            // Relatif : le couloir d'arrivée donne l'orientation.
            let offset = match mode {
                Mode::Absolute => 0.0,
                Mode::Relative => exit_bearings[ae] - observed[ao],
            };
            let map = if obs_rest.is_empty() { vec![] } else { assign(&obs_rest, &ex_rest, offset)?.1 };
            let mut full = vec![ae; observed.len()];
            for (k, &i) in obs_idx.iter().enumerate() {
                full[i] = ex_idx[map[k]];
            }
            (offset, full)
        }
        None if observed.is_empty() => (0.0, vec![]),
        None => match mode {
            Mode::Absolute => (0.0, assign(observed, exit_bearings, 0.0)?.1),
            Mode::Relative => {
                // Orientation inconnue : on essaie d'aligner le premier angle
                // observé sur chaque sortie, et on garde le meilleur décalage.
                exit_bearings
                    .iter()
                    .map(|e| e - observed[0])
                    .filter_map(|off| assign(observed, exit_bearings, off).map(|(sum, map)| (sum, off, map)))
                    .min_by(|a, b| a.0.total_cmp(&b.0))
                    .map(|(_, off, map)| (off, map))?
            }
        },
    };
    let errors: Vec<f32> = (0..observed.len())
        .filter(|&i| arrival.is_none_or(|(ao, _)| ao != i))
        .map(|i| delta_deg(observed[i] + offset, exit_bearings[assignment[i]]).abs())
        .collect();
    let error_sum: f32 = errors.iter().sum();
    let max_error = errors.iter().copied().fold(0.0, f32::max);
    let extra = (exit_bearings.len() - observed.len()) as f32 * EXTRA_EXIT_COST;
    Some(Match { cost: error_sum + extra, error_sum, max_error, assignment })
}

/// Une séquence en cours d'évaluation.
#[derive(Clone)]
struct Partial {
    nodes: Vec<NodeId>,
    path: Vec<NodeId>,
    cost: f32,
    error_sum: f32,
    /// Plus grand écart d'angle sur toute la séquence.
    max_error: f32,
    /// Sortie de chaque angle de la dernière observation.
    assignment: Vec<usize>,
    /// Passages correspondant aux couloirs relevés, à tous les carrefours.
    corridors: Vec<(NodeId, NodeId)>,
}

/// Passages d'un nœud correspondant aux angles relevés (affectation).
fn matched_corridors(plan: &Plan, node: NodeId, assignment: &[usize]) -> Vec<(NodeId, NodeId)> {
    let ex = exits(plan, node);
    assignment.iter().filter_map(|&i| ex.get(i)).map(|e| (e.edge.a, e.edge.b)).collect()
}

/// Passages d'un chemin, chacun sous une forme unique (petit nœud d'abord).
fn path_edges(path: &[NodeId]) -> Vec<(NodeId, NodeId)> {
    path.windows(2).map(|w| (w[0].min(w[1]), w[0].max(w[1]))).collect()
}

/// Nœuds atteignables en prenant le passage `edge` depuis `from` : le voisin,
/// puis, tant qu'on traverse un simple coude (nœud à deux passages, pas une
/// salle), les nœuds suivants. Chacun peut être l'endroit suivant.
fn walk(plan: &Plan, from: NodeId, edge: &Edge) -> Vec<NodeId> {
    let mut out = vec![];
    let (mut prev, mut at) = (from, edge.other(from));
    while let Some(node) = at {
        if out.contains(&node) || node == from || out.len() >= MAX_WALK {
            break;
        }
        out.push(node);
        let n = plan.node(node);
        let next: Vec<NodeId> = plan.edges.iter().filter_map(|e| e.other(node)).collect();
        if n.is_none_or(|n| n.area.is_some()) || next.len() != 2 {
            break;
        }
        let following = if next[0] == prev { next[1] } else { next[0] };
        (prev, at) = (node, Some(following));
    }
    out
}

/// Cherche les endroits du plan qui expliquent les observations, du plus
/// au moins probable ; au plus `max` résultats, un par endroit final.
pub fn search(plan: &Plan, observations: &[Observation], mode: Mode, max: usize) -> Vec<Candidate> {
    let Some(first) = observations.first() else { return vec![] };
    let mut beam: Vec<Partial> = plan
        .nodes
        .iter()
        .filter_map(|n| {
            let ex: Vec<f32> = exits(plan, n.id).iter().map(|e| e.bearing).collect();
            let m = match_node(&first.bearings, &ex, mode, None, first.complete)?;
            Some(Partial {
                nodes: vec![n.id],
                path: vec![n.id],
                cost: m.cost,
                error_sum: m.error_sum,
                max_error: m.max_error,
                corridors: matched_corridors(plan, n.id, &m.assignment),
                assignment: m.assignment,
            })
        })
        .collect();
    prune(&mut beam);

    for pair in observations.windows(2) {
        let (prev_obs, obs) = (&pair[0], &pair[1]);
        let Some(taken) = prev_obs.taken.filter(|t| *t < prev_obs.bearings.len()) else {
            // Sans couloir pris, les observations ne se relient pas.
            return vec![];
        };
        let mut next = vec![];
        for p in &beam {
            let here = *p.nodes.last().unwrap();
            let ex = exits(plan, here);
            let Some(exit) = p.assignment.get(taken).and_then(|&i| ex.get(i)) else { continue };
            let walked = walk(plan, here, exit.edge);
            for (k, &node) in walked.iter().enumerate() {
                let node_exits = exits(plan, node);
                let bearings: Vec<f32> = node_exits.iter().map(|e| e.bearing).collect();
                // Sortie par laquelle on arrive : le passage venant du nœud précédent.
                let prev = if k == 0 { here } else { walked[k - 1] };
                let arrival = match obs.arrival {
                    Some(a) => match node_exits.iter().position(|e| e.edge.other(node) == Some(prev)) {
                        Some(j) => Some((a, j)),
                        None => continue,
                    },
                    None => None,
                };
                if let Some(m) = match_node(&obs.bearings, &bearings, mode, arrival, obs.complete) {
                    let mut nodes = p.nodes.clone();
                    nodes.push(node);
                    let mut path = p.path.clone();
                    path.extend_from_slice(&walked[..=k]);
                    let mut corridors = p.corridors.clone();
                    corridors.extend(matched_corridors(plan, node, &m.assignment));
                    next.push(Partial {
                        nodes,
                        path,
                        cost: p.cost + m.cost,
                        error_sum: p.error_sum + m.error_sum,
                        max_error: p.max_error.max(m.max_error),
                        corridors,
                        assignment: m.assignment,
                    });
                }
            }
        }
        beam = next;
        prune(&mut beam);
    }

    // L'écart moyen porte sur les angles relevés (pas les couloirs d'arrivée).
    let observed: usize = observations
        .iter()
        .map(|o| o.bearings.len() - usize::from(o.arrival.is_some_and(|a| a < o.bearings.len())))
        .sum::<usize>()
        .max(1);
    // Une seule fois chaque possibilité (le faisceau est trié) :
    // - un seul carrefour décrit : un endroit voisin d'un endroit déjà vu est
    //   le même (carrefour dessiné par plusieurs nœuds proches, suite de
    //   coudes) ;
    // - plusieurs : deux trajets différents qui finissent sur des nœuds
    //   voisins sont deux possibilités ; on n'écarte que le même nœud final,
    //   ou un chemin qui recouvre pour moitié celui d'un résultat retenu.
    let single = observations.len() == 1;
    let mut out: Vec<Candidate> = vec![];
    let mut covered: Vec<NodeId> = vec![];
    let mut kept_edges: Vec<Vec<(NodeId, NodeId)>> = vec![];
    for p in beam {
        let mean = p.error_sum / observed as f32;
        // Trop loin de ce qui a été relevé : ce n'est pas cet endroit.
        if p.max_error > MAX_ANGLE_ERROR_DEG || mean > MAX_MEAN_ERROR_DEG {
            continue;
        }
        let here = *p.nodes.last().unwrap();
        let near = if single {
            covered.iter().any(|&c| c == here || plan.has_edge(c, here))
        } else {
            out.iter().any(|c| c.here() == here)
        };
        let edges = path_edges(&p.path);
        let overlapping = !edges.is_empty()
            && kept_edges.iter().any(|k| edges.iter().filter(|e| k.contains(e)).count() * 2 >= edges.len());
        covered.push(here);
        if near || overlapping {
            continue;
        }
        kept_edges.push(edges);
        out.push(Candidate {
            nodes: p.nodes,
            path: p.path,
            cost: p.cost,
            mean_error_deg: mean,
            max_error_deg: p.max_error,
            corridors: p.corridors,
        });
        if out.len() >= max {
            break;
        }
    }
    out
}

fn prune(beam: &mut Vec<Partial>) {
    beam.sort_by(|a, b| a.cost.total_cmp(&b.cost));
    beam.truncate(BEAM);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(plan: &Plan, name: &str) -> NodeId {
        plan.nodes.iter().find(|n| n.name == name).unwrap().id
    }

    /// Carrefour validé (tous ses couloirs relevés).
    fn obs(bearings: &[f32], taken: Option<usize>) -> Observation {
        Observation { bearings: bearings.to_vec(), taken, arrival: None, complete: true }
    }

    /// Carrefour validé où l'on arrive par le couloir `bearings[0]`.
    fn arrived(bearings: &[f32], taken: Option<usize>) -> Observation {
        Observation { bearings: bearings.to_vec(), taken, arrival: Some(0), complete: true }
    }

    #[test]
    fn absolute_match_finds_the_crossing() {
        // Plan d'exemple : sorties du carrefour à 70°, 160° et 250°.
        let plan = Plan::sample();
        let found = search(&plan, &[obs(&[72.0, 158.0, 251.0], None)], Mode::Absolute, 3);
        assert_eq!(found[0].here(), node(&plan, "Carrefour"));
        assert!(found[0].mean_error_deg < 2.0, "{:?}", found[0]);
        // L'ordre des angles saisis n'importe pas.
        let found = search(&plan, &[obs(&[251.0, 72.0, 158.0], None)], Mode::Absolute, 1);
        assert_eq!(found[0].here(), node(&plan, "Carrefour"));
    }

    #[test]
    fn relative_match_ignores_orientation() {
        let plan = Plan::sample();
        // Même disposition (90° entre les couloirs), orientation inconnue.
        let found = search(&plan, &[obs(&[0.0, 90.0, 180.0], None)], Mode::Relative, 3);
        assert_eq!(found[0].here(), node(&plan, "Carrefour"));
        assert!(found[0].mean_error_deg < 1.0);
        // En absolu, ces angles-là (20° de décalage partout) ne collent pas :
        // aucun endroit n'est proposé.
        let found = search(&plan, &[obs(&[0.0, 90.0, 180.0], None)], Mode::Absolute, 3);
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn more_corridors_than_exits_is_impossible() {
        let plan = Plan::sample();
        let found = search(&plan, &[obs(&[0.0, 90.0, 180.0, 270.0], None)], Mode::Relative, 10);
        assert!(found.is_empty());
    }

    #[test]
    fn sequence_of_two_crossings() {
        let plan = Plan::sample();
        // À l'entrée : un seul couloir, vers 340° ; on le prend.
        // Au carrefour suivant : 70°, 160°, 250°.
        let seq = [obs(&[340.0], Some(0)), obs(&[70.0, 160.0, 250.0], None)];
        let found = search(&plan, &seq, Mode::Absolute, 3);
        assert_eq!(found[0].nodes, vec![node(&plan, "Entrée"), node(&plan, "Carrefour")]);
        // Le couloir pris doit exister : sans indication, pas de résultat.
        let seq = [obs(&[340.0], None), obs(&[70.0, 160.0, 250.0], None)];
        assert!(search(&plan, &seq, Mode::Absolute, 3).is_empty());
    }

    #[test]
    fn sequence_disambiguates_lookalikes() {
        // Deux carrefours en T identiques ; seul le second a, au bout de son
        // couloir nord, un cul-de-sac (une seule sortie).
        let mut p = Plan::new("t");
        let t1 = p.add_node([0.0, 0.0]);
        let t2 = p.add_node([1000.0, 0.0]);
        for (t, dead_end) in [(t1, false), (t2, true)] {
            let c = p.node(t).unwrap().pos;
            let w = p.add_node([c[0] - 100.0, c[1]]);
            let e = p.add_node([c[0] + 100.0, c[1]]);
            let n = p.add_node([c[0], c[1] - 100.0]);
            p.add_edge(t, w);
            p.add_edge(t, e);
            p.add_edge(t, n);
            if !dead_end {
                // Au nord du premier T, un autre carrefour à trois sorties.
                let a = p.add_node([c[0] - 50.0, c[1] - 200.0]);
                let b = p.add_node([c[0] + 50.0, c[1] - 200.0]);
                p.add_edge(n, a);
                p.add_edge(n, b);
            }
        }
        let one = [obs(&[90.0, 270.0, 0.0], None)];
        let found = search(&p, &one, Mode::Absolute, 5);
        assert!(found.len() >= 2 && (found[0].cost - found[1].cost).abs() < 1e-3, "ambigu");
        // On prend le couloir nord (indice 2) et on arrive dans un cul-de-sac.
        let two = [obs(&[90.0, 270.0, 0.0], Some(2)), obs(&[180.0], None)];
        let found = search(&p, &two, Mode::Absolute, 5);
        assert_eq!(found[0].nodes[0], t2);
    }

    #[test]
    fn arrival_corridor_is_the_one_walked() {
        let plan = Plan::sample();
        // On part de l'entrée vers le nord (340°) ; au carrefour, le couloir
        // d'arrivée est à 160°, les autres à 70° et 250°.
        let seq = [obs(&[340.0], Some(0)), arrived(&[160.0, 70.0, 250.0], None)];
        let found = search(&plan, &seq, Mode::Absolute, 3);
        assert_eq!(found[0].nodes, vec![node(&plan, "Entrée"), node(&plan, "Carrefour")]);
        assert!(found[0].mean_error_deg < 1.0, "{:?}", found[0]);
        // Relatif : le carrefour est dessiné dans le repère du marcheur (il
        // croit aller « au nord ») ; le couloir d'arrivée donne l'orientation.
        let seq = [obs(&[0.0], Some(0)), arrived(&[180.0, 90.0, 270.0], None)];
        let found = search(&plan, &seq, Mode::Relative, 3);
        assert_eq!(found[0].here(), node(&plan, "Carrefour"));
        assert!(found[0].mean_error_deg < 1.0, "{:?}", found[0]);
        // ... alors qu'en absolu ces angles sont décalés de 20°.
        let found = search(&plan, &seq, Mode::Absolute, 3);
        assert!(found.iter().all(|c| c.mean_error_deg > 5.0));
    }

    #[test]
    fn arrival_ignores_bends_angle() {
        // Le couloir tourne : on part vers le nord, on arrive au carrefour
        // par l'ouest. Le couloir d'arrivée reste le passage emprunté.
        let mut p = Plan::new("t");
        let start = p.add_node([0.0, 0.0]);
        let bend = p.add_node([0.0, -100.0]);
        let x = p.add_node([100.0, -100.0]);
        let n = p.add_node([100.0, -200.0]);
        let s = p.add_node([100.0, 0.0]);
        p.add_edge(start, bend);
        p.add_edge(bend, x);
        p.add_edge(x, n);
        p.add_edge(x, s);
        // Dessiné naïvement : arrivée à 180° (demi-tour du cap de départ) ;
        // en réalité elle est à 270°. Les autres couloirs : 0° et 180°.
        let seq = [obs(&[0.0], Some(0)), arrived(&[180.0, 0.0, 180.0], None)];
        let found = search(&p, &seq, Mode::Absolute, 3);
        assert_eq!(found[0].nodes, vec![start, x]);
        assert!(found[0].mean_error_deg < 1.0);
    }

    #[test]
    fn far_off_places_are_not_proposed() {
        let plan = Plan::sample();
        // Carrefour : 70°, 160°, 250°. Un angle à 40° de son couloir suffit
        // à l'écarter, même si les autres collent.
        let found = search(&plan, &[obs(&[70.0, 160.0, 210.0], None)], Mode::Absolute, 5);
        assert!(found.iter().all(|c| c.here() != node(&plan, "Carrefour")), "{found:?}");
        // Tous les résultats proposés respectent les seuils.
        for c in search(&plan, &[obs(&[75.0, 165.0], None)], Mode::Absolute, 5) {
            assert!(c.max_error_deg <= MAX_ANGLE_ERROR_DEG && c.mean_error_deg <= MAX_MEAN_ERROR_DEG);
        }
    }

    #[test]
    fn corridors_of_the_match_are_reported() {
        let plan = Plan::sample();
        let carrefour = node(&plan, "Carrefour");
        let found = search(&plan, &[obs(&[72.0, 158.0, 250.0], None)], Mode::Absolute, 1);
        assert_eq!(found[0].here(), carrefour);
        // Trois couloirs relevés : les trois passages correspondants.
        assert_eq!(found[0].corridors.len(), 3);
        for (a, b) in &found[0].corridors {
            assert!(*a == carrefour || *b == carrefour);
        }
    }

    #[test]
    fn one_result_per_possibility() {
        // Un couloir droit fait de plusieurs nœuds : relever « est-ouest »
        // correspond à chacun, mais c'est une seule possibilité.
        let mut p = Plan::new("t");
        let ids: Vec<NodeId> = (0..6).map(|i| p.add_node([i as f32 * 100.0, 0.0])).collect();
        for w in ids.windows(2) {
            p.add_edge(w[0], w[1]);
        }
        let found = search(&p, &[obs(&[90.0, 270.0], None)], Mode::Absolute, 5);
        assert_eq!(found.len(), 1, "{found:?}");
        // Deux couloirs séparés : deux possibilités.
        let a = p.add_node([0.0, 500.0]);
        let b = p.add_node([100.0, 500.0]);
        let c = p.add_node([200.0, 500.0]);
        p.add_edge(a, b);
        p.add_edge(b, c);
        let found = search(&p, &[obs(&[90.0, 270.0], None)], Mode::Absolute, 5);
        assert_eq!(found.len(), 2, "{found:?}");
    }

    #[test]
    fn corridors_of_every_crossing_are_reported() {
        let plan = Plan::sample();
        let entree = node(&plan, "Entrée");
        let seq = [obs(&[340.0], Some(0)), arrived(&[160.0, 70.0, 250.0], None)];
        let found = search(&plan, &seq, Mode::Absolute, 1);
        // Le couloir de l'entrée et les trois du carrefour.
        assert!(found[0].corridors.iter().any(|(a, b)| *a == entree || *b == entree));
        assert_eq!(found[0].corridors.len(), 4);
    }

    #[test]
    fn number_of_corridors_must_match() {
        let plan = Plan::sample();
        // Une seule direction : seuls les culs-de-sac (une sortie) comptent,
        // pas le carrefour, même si l'un de ses couloirs a ce cap.
        let found = search(&plan, &[obs(&[70.0], None)], Mode::Absolute, 5);
        assert!(found.iter().all(|c| plan.exits(c.here()).len() == 1), "{found:?}");
        assert!(found.iter().all(|c| c.here() != node(&plan, "Carrefour")));
        // Deux directions qui collent à deux couloirs du carrefour : pas lui
        // non plus (il en a trois).
        let found = search(&plan, &[obs(&[70.0, 160.0], None)], Mode::Absolute, 5);
        assert!(found.iter().all(|c| c.here() != node(&plan, "Carrefour")));
    }

    #[test]
    fn unvalidated_crossings_allow_more_corridors() {
        let plan = Plan::sample();
        let carrefour = node(&plan, "Carrefour");
        // Pas encore validé : deux couloirs relevés suffisent pour proposer
        // le carrefour (qui en a trois).
        let partial = Observation { bearings: vec![70.0, 160.0], taken: None, arrival: None, complete: false };
        let found = search(&plan, std::slice::from_ref(&partial), Mode::Absolute, 5);
        assert_eq!(found[0].here(), carrefour);
        // Validé : plus du tout.
        let done = Observation { complete: true, ..partial };
        assert!(search(&plan, &[done], Mode::Absolute, 5).iter().all(|c| c.here() != carrefour));
        // « Y aller » : au carrefour suivant, seul le couloir d'arrivée est
        // connu ; la recherche ne s'annule pas.
        let seq = [
            obs(&[340.0], Some(0)),
            Observation { bearings: vec![160.0], taken: None, arrival: Some(0), complete: false },
        ];
        let found = search(&plan, &seq, Mode::Absolute, 5);
        assert_eq!(found[0].here(), carrefour);
    }

    #[test]
    fn neighbouring_ends_of_different_routes_are_both_kept() {
        // Deux culs-de-sac identiques (couloir vers 146°) menant chacun à un
        // carrefour ; les deux carrefours sont voisins. Prendre le couloir
        // donne deux possibilités, pas une.
        let mut p = Plan::new("t");
        let x = p.add_node([100.0, 100.0]);
        let y = p.add_node([300.0, 100.0]);
        p.add_edge(x, y);
        let dir = [146f32.to_radians().sin() * 50.0, -146f32.to_radians().cos() * 50.0];
        for c in [x, y] {
            let at = p.node(c).unwrap().pos;
            let dead_end = p.add_node([at[0] - dir[0], at[1] - dir[1]]);
            p.add_edge(dead_end, c);
            let other = p.add_node([at[0], at[1] + 100.0]);
            p.add_edge(c, other);
        }
        let seq = [
            Observation { bearings: vec![146.0], taken: Some(0), arrival: None, complete: false },
            Observation { bearings: vec![326.0], taken: None, arrival: Some(0), complete: false },
        ];
        let found = search(&p, &seq, Mode::Absolute, 5);
        let ends: Vec<NodeId> = found.iter().map(|c| c.here()).collect();
        assert!(ends.contains(&x) && ends.contains(&y), "{found:?}");
    }

    #[test]
    fn walking_goes_through_bends() {
        // Entrée → coude → coude → carrefour : on prend le couloir à l'entrée,
        // le carrefour est trouvé même s'il est à plusieurs nœuds.
        let mut p = Plan::new("t");
        let start = p.add_node([0.0, 0.0]);
        let b1 = p.add_node([0.0, -100.0]);
        let b2 = p.add_node([100.0, -150.0]);
        let x = p.add_node([200.0, -150.0]);
        let y1 = p.add_node([200.0, -250.0]);
        let y2 = p.add_node([200.0, -50.0]);
        p.add_edge(start, b1);
        p.add_edge(b1, b2);
        p.add_edge(b2, x);
        p.add_edge(x, y1);
        p.add_edge(x, y2);
        let seq = [obs(&[0.0], Some(0)), obs(&[270.0, 0.0, 180.0], None)];
        let found = search(&p, &seq, Mode::Absolute, 3);
        assert_eq!(found[0].nodes, vec![start, x]);
        // Le chemin parcouru passe par les coudes.
        assert_eq!(found[0].path, vec![start, b1, b2, x]);
    }
}
