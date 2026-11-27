//! Envoi d'un plan de l'ordinateur au téléphone par le réseau local (Wi-Fi),
//! sans adb ni mode développeur. Quand il est « visible sur le réseau », le
//! téléphone écoute sur [`PORT`] ; l'ordinateur cherche les téléphones
//! visibles parmi ses voisins et se connecte à celui qu'on choisit (une
//! connexion sortante : rien à ouvrir dans son pare-feu).
//!
//! Protocole, sur TCP (champs séparés par des tabulations) :
//!
//! - téléphone → `CARTOGRAPHER 2 \t <nom du téléphone>` dès la connexion ;
//! - ordinateur → `OFFER \t <octets> \t <fichier du plan> \t <nom de l'ordinateur>` ;
//! - téléphone → `ACCEPT` ou `REFUSE`, une fois que la personne a répondu
//!   (remplacer le plan du même nom, ou en garder une copie) ;
//! - pour chaque fichier (la carte, puis le plan), ordinateur →
//!   `FILE <octets> <nom>` puis le contenu, et téléphone → `OK` ou `ERR <message>`.
//!
//! Le téléphone n'accepte que l'offre faite : le plan annoncé et une carte
//! (tuiles ou image), dans la limite de la taille annoncée. Il écrit chaque
//! fichier sous un nom temporaire puis le renomme : l'appli ne voit jamais un
//! fichier à moitié reçu.

use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, UdpSocket};
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use crate::Plan;
use crate::field::notes_path_for;
use crate::plan::EXTENSION;

/// Port TCP sur lequel le téléphone attend les envois.
pub const PORT: u16 = 38741;

/// Début de la première ligne envoyée par le téléphone : reconnaît l'appli
/// parmi les autres services du réseau (et la version du protocole).
const HELLO: &str = "CARTOGRAPHER 2";

/// Temps laissé pour accepter ou refuser un envoi sur le téléphone.
pub const DECIDE_TIMEOUT: Duration = Duration::from_secs(120);

/// Suffixe des fichiers en cours de réception (supprimés au lancement s'il
/// en reste).
pub const PART_SUFFIX: &str = ".receiving";

/// Suffixe des fichiers de tuiles (voir `carto-tiles`).
const TILES_SUFFIX: &str = ".cartotiles";

/// Extensions acceptées pour une carte.
const MAP_EXTENSIONS: &[&str] = &["cartotiles", "png", "jpg", "jpeg"];

/// Délai au-delà duquel une connexion silencieuse est abandonnée.
const IO_TIMEOUT: Duration = Duration::from_secs(30);

/// Taille des morceaux copiés (et pas de la progression).
const CHUNK: usize = 256 * 1024;

fn extension_in(name: &str, allowed: &[&str]) -> bool {
    Path::new(name)
        .extension()
        .and_then(|x| x.to_str())
        .is_some_and(|x| allowed.iter().any(|a| x.eq_ignore_ascii_case(a)))
}

/// Simple nom de fichier : pas de chemin, pas de fichier caché.
fn plain_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && !name.starts_with('.')
        && !name.contains(['/', '\\', '\0', '\n', '\r', '\t'])
}

/// Nom acceptable pour un plan reçu.
pub fn valid_plan_name(name: &str) -> bool {
    plain_name(name) && extension_in(name, &[EXTENSION])
}

/// Nom acceptable pour une carte reçue (tuiles ou image).
pub fn valid_map_name(name: &str) -> bool {
    plain_name(name) && extension_in(name, MAP_EXTENSIONS)
}

/// Texte d'un champ du protocole : sur une ligne, sans tabulation, borné.
pub fn field(text: &str) -> String {
    let s: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).take(64).collect();
    s.trim().to_owned()
}

/// Adresse IPv4 de cette machine sur le réseau local : celle de l'interface
/// qui mène à Internet (aucun paquet n'est envoyé).
pub fn local_ipv4() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect((Ipv4Addr::new(1, 1, 1, 1), 53)).ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_unspecified() => Some(ip),
        _ => None,
    }
}

/// Lit une ligne d'au plus 1 Ko, sans son retour à la ligne ; `None` en fin
/// de connexion.
fn read_line(reader: &mut impl BufRead) -> io::Result<Option<String>> {
    let mut line = String::new();
    if reader.take(1024).read_line(&mut line)? == 0 {
        return Ok(None);
    }
    if !line.ends_with('\n') {
        return Err(invalid("ligne trop longue"));
    }
    line.pop();
    Ok(Some(line))
}

fn invalid(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.into())
}

// --- Côté téléphone ----------------------------------------------------------

/// Envoi proposé par un ordinateur.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    /// Nom de l'ordinateur.
    pub computer: String,
    /// Nom du fichier du plan.
    pub plan_file: String,
    /// Taille totale (carte comprise), en octets.
    pub bytes: u64,
    /// Un plan du même nom est déjà sur le téléphone.
    pub exists: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Refuse,
    /// Écraser le plan du même nom (ses notes de terrain sont gardées).
    Replace,
    /// Garder l'ancien plan : le nouveau prend un autre nom (sa carte aussi,
    /// si une carte du même nom est déjà là).
    Copy,
}

/// Ce que l'appli du téléphone fait d'un envoi.
pub trait Handler {
    /// Demande à la personne ; bloquant (au plus [`DECIDE_TIMEOUT`]).
    fn decide(&mut self, offer: &Offer) -> Decision;
    /// Octets reçus sur le total annoncé.
    fn progress(&mut self, done: u64, total: u64);
    /// Le plan est arrivé, sous ce nom de fichier.
    fn received(&mut self, plan_file: &str);
}

/// Premier nom libre « base N » (N ≥ 2) tel que `taken` soit faux.
fn free_name(base: &str, ext: &str, taken: impl Fn(&str) -> bool) -> (String, u32) {
    (2..).map(|n| (format!("{base} {n}{ext}"), n)).find(|(name, _)| !taken(name)).expect("un nom finit par être libre")
}

/// `nom.ext` → (`nom`, `.ext`) ; sans extension, (`nom`, ``).
fn split_ext(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(i) if i > 0 => name.split_at(i),
        _ => (name, ""),
    }
}

/// Noms des fichiers d'un envoi accepté.
struct Placement {
    /// Nom final du plan, et le numéro ajouté à son nom en cas de copie.
    plan_file: String,
    copy: Option<u32>,
    /// Carte renommée (copie) : image annoncée → image sur le téléphone.
    map_rename: Option<(String, String)>,
}

impl Placement {
    fn new(dir: &Path, offer: &Offer, decision: Decision) -> Placement {
        if decision == Decision::Copy && offer.exists {
            let (base, ext) = split_ext(&offer.plan_file);
            let (plan_file, n) = free_name(base, ext, |name| {
                let path = dir.join(name);
                path.exists() || notes_path_for(&path).exists()
            });
            Placement { plan_file, copy: Some(n), map_rename: None }
        } else {
            Placement { plan_file: offer.plan_file.clone(), copy: None, map_rename: None }
        }
    }

    /// Nom sur le téléphone de la carte `name` (tuiles ou image).
    fn map_target(&mut self, dir: &Path, name: &str) -> String {
        if self.copy.is_none() {
            return name.to_owned();
        }
        let (image, tiles) = match name.strip_suffix(TILES_SUFFIX) {
            Some(image) => (image, TILES_SUFFIX),
            None => (name, ""),
        };
        let taken = |image: &str| dir.join(image).exists() || dir.join(format!("{image}{TILES_SUFFIX}")).exists();
        if !taken(image) {
            return name.to_owned();
        }
        let (base, ext) = split_ext(image);
        let (new_image, _) = free_name(base, ext, taken);
        let target = format!("{new_image}{tiles}");
        self.map_rename = Some((image.to_owned(), new_image));
        target
    }

    /// Plan d'une copie : nom numéroté, et carte renommée s'il le faut.
    fn adjust_plan(&self, part: &Path) -> io::Result<()> {
        let Some(n) = self.copy else { return Ok(()) };
        let mut plan = Plan::from_json(&fs::read_to_string(part)?).map_err(|e| invalid(e.to_string()))?;
        plan.name = format!("{} {n}", plan.name);
        if let (Some(bg), Some((old, new))) = (&mut plan.background, &self.map_rename)
            && bg.file == *old
        {
            bg.file = new.clone();
        }
        fs::write(part, plan.to_json())
    }
}

/// Reçoit sur `stream` un envoi dans `dir`, en se présentant sous le nom
/// `name`. Une connexion fermée sans offre (recherche des téléphones) n'est
/// pas une erreur.
pub fn receive(stream: TcpStream, dir: &Path, name: &str, handler: &mut dyn Handler) -> io::Result<()> {
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    let mut writer = stream.try_clone()?;
    let mut reader = BufReader::new(stream);
    writer.write_all(format!("{HELLO}\t{}\n", field(name)).as_bytes())?;

    let Some(line) = read_line(&mut reader)? else { return Ok(()) };
    let offer = match line.split('\t').collect::<Vec<_>>()[..] {
        ["OFFER", bytes, plan_file, computer] if valid_plan_name(plan_file) => Offer {
            computer: field(computer),
            plan_file: plan_file.to_owned(),
            bytes: bytes.parse().map_err(|_| invalid(format!("taille : {bytes}")))?,
            exists: dir.join(plan_file).exists(),
        },
        _ => {
            let _ = writer.write_all(b"ERR offre attendue\n");
            return Err(invalid(format!("offre attendue : {line}")));
        }
    };
    let decision = handler.decide(&offer);
    if decision == Decision::Refuse {
        writer.write_all(b"REFUSE\n")?;
        return Ok(());
    }
    writer.write_all(b"ACCEPT\n")?;

    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let mut placement = Placement::new(dir, &offer, decision);
    let mut received = 0u64;
    while let Some(line) = read_line(&mut reader)? {
        let mut parts = line.splitn(3, ' ');
        let (Some("FILE"), Some(size), Some(name)) = (parts.next(), parts.next(), parts.next()) else {
            return Err(invalid(format!("commande inconnue : {line}")));
        };
        let size: u64 = size.parse().map_err(|_| invalid(format!("taille : {size}")))?;
        if received + size > offer.bytes {
            let _ = writer.write_all(b"ERR plus gros qu'annonce\n");
            return Err(invalid("envoi plus gros qu'annoncé"));
        }
        let is_plan = name == offer.plan_file;
        let target = if is_plan {
            Some(placement.plan_file.clone())
        } else if valid_map_name(name) {
            Some(placement.map_target(dir, name))
        } else {
            None
        };

        // En cas d'erreur, le contenu est tout de même lu (et jeté) pour
        // pouvoir répondre : l'ordinateur attend la réponse après l'envoi.
        let part = dir.join(format!(".{}{PART_SUFFIX}", COUNTER.fetch_add(1, Ordering::Relaxed)));
        let mut error = None;
        let mut file = match &target {
            Some(_) => File::create(&part).map_err(|e| error = Some(e.to_string())).ok(),
            None => {
                error = Some(format!("fichier non annoncé : {name}"));
                None
            }
        };
        let mut buf = vec![0u8; CHUNK];
        let mut left = size;
        while left > 0 {
            let n = reader.read(&mut buf[..CHUNK.min(left as usize)])?;
            if n == 0 {
                drop(file);
                let _ = fs::remove_file(&part);
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            left -= n as u64;
            received += n as u64;
            handler.progress(received, offer.bytes);
            if let Some(f) = &mut file
                && let Err(e) = f.write_all(&buf[..n])
            {
                error = Some(e.to_string());
                file = None;
            }
        }
        if let (Some(f), Some(target), None) = (file, &target, &error) {
            let done = f
                .sync_all()
                .and_then(|()| if is_plan { placement.adjust_plan(&part) } else { Ok(()) })
                .and_then(|()| fs::rename(&part, dir.join(target)));
            if let Err(e) = done {
                error = Some(e.to_string());
            }
        }
        match error {
            None => {
                writer.write_all(b"OK\n")?;
                if is_plan {
                    handler.received(&placement.plan_file);
                }
            }
            Some(e) => {
                let _ = fs::remove_file(&part);
                writer.write_all(format!("ERR {}\n", field(&e)).as_bytes())?;
            }
        }
    }
    Ok(())
}

/// Supprime les fichiers dont la réception a été interrompue.
pub fn remove_leftovers(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for path in entries.filter_map(|e| e.ok().map(|e| e.path())) {
        if path.to_str().is_some_and(|p| p.ends_with(PART_SUFFIX)) {
            let _ = fs::remove_file(path);
        }
    }
}

// --- Côté ordinateur ---------------------------------------------------------

/// Téléphone visible sur le réseau.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub addr: SocketAddr,
    /// Nom choisi dans les réglages de l'appli.
    pub name: String,
}

/// Cherche les téléphones visibles parmi les 254 voisins de `local` (en
/// /24), et aux adresses `extra` ; triés par nom.
pub fn scan(local: Option<Ipv4Addr>, extra: &[SocketAddr], timeout: Duration) -> Vec<Found> {
    let mut addrs: Vec<SocketAddr> = extra.to_vec();
    if let Some(local) = local {
        let [a, b, c, _] = local.octets();
        addrs.extend((1..=254).map(|d| SocketAddr::from((Ipv4Addr::new(a, b, c, d), PORT))));
    }
    addrs.sort();
    addrs.dedup();
    let found = std::sync::Mutex::new(vec![]);
    std::thread::scope(|s| {
        for addr in addrs {
            let found = &found;
            s.spawn(move || {
                if let Ok(phone) = Phone::connect(addr, timeout) {
                    found.lock().unwrap().push(Found { addr, name: phone.name });
                }
            });
        }
    });
    let mut found = found.into_inner().unwrap();
    found.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.addr.cmp(&b.addr)));
    found
}

/// Connexion à l'appli d'un téléphone.
pub struct Phone {
    pub addr: SocketAddr,
    pub name: String,
    writer: TcpStream,
    reader: BufReader<TcpStream>,
}

impl Phone {
    /// Se connecte à `addr` et vérifie que c'est bien l'appli qui répond.
    pub fn connect(addr: SocketAddr, timeout: Duration) -> io::Result<Phone> {
        let stream = TcpStream::connect_timeout(&addr, timeout)?;
        stream.set_read_timeout(Some(timeout))?;
        let mut reader = BufReader::new(stream.try_clone()?);
        let line = read_line(&mut reader)?.unwrap_or_default();
        let Some(name) = line.strip_prefix(HELLO).and_then(|r| r.strip_prefix('\t')) else {
            return Err(invalid("pas Cartographer"));
        };
        let name = field(name);
        stream.set_read_timeout(Some(IO_TIMEOUT))?;
        stream.set_write_timeout(Some(IO_TIMEOUT))?;
        Ok(Phone { addr, name, writer: stream, reader })
    }

    fn reply(&mut self) -> Result<String, String> {
        match read_line(&mut self.reader) {
            Ok(Some(line)) => Ok(line),
            Ok(None) => Err("connexion fermée par le téléphone".into()),
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                Err("pas de réponse du téléphone".into())
            }
            Err(e) => Err(e.to_string()),
        }
    }

    /// Propose le plan `plan_file` (`bytes` octets en tout, carte comprise)
    /// et attend la réponse de la personne : `Ok(false)` si elle refuse.
    pub fn offer(&mut self, plan_file: &str, bytes: u64, computer: &str) -> Result<bool, String> {
        let line = format!("OFFER\t{bytes}\t{plan_file}\t{}\n", field(computer));
        self.writer.write_all(line.as_bytes()).map_err(|e| e.to_string())?;
        let stream = self.reader.get_ref();
        stream.set_read_timeout(Some(DECIDE_TIMEOUT + Duration::from_secs(5))).map_err(|e| e.to_string())?;
        let answer = self.reply();
        self.reader.get_ref().set_read_timeout(Some(IO_TIMEOUT)).map_err(|e| e.to_string())?;
        match answer?.as_str() {
            "ACCEPT" => Ok(true),
            "REFUSE" => Ok(false),
            other => Err(other.strip_prefix("ERR ").unwrap_or(other).to_owned()),
        }
    }

    /// Envoie un fichier de `size` octets lu dans `content`, sous le nom
    /// `name`. `progress` reçoit le nombre d'octets déjà partis.
    pub fn send(
        &mut self,
        name: &str,
        size: u64,
        content: &mut dyn Read,
        progress: &mut dyn FnMut(u64),
    ) -> Result<(), String> {
        let io = |e: io::Error| e.to_string();
        self.writer.write_all(format!("FILE {size} {name}\n").as_bytes()).map_err(io)?;
        let mut buf = vec![0u8; CHUNK];
        let mut sent = 0;
        while sent < size {
            let n = content.read(&mut buf[..CHUNK.min((size - sent) as usize)]).map_err(io)?;
            if n == 0 {
                return Err(format!("{name} : fichier raccourci pendant l'envoi"));
            }
            self.writer.write_all(&buf[..n]).map_err(io)?;
            sent += n as u64;
            progress(sent);
        }
        match self.reply()?.as_str() {
            "OK" => Ok(()),
            other => Err(other.strip_prefix("ERR ").unwrap_or(other).to_owned()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn names() {
        assert!(valid_plan_name("Égout.cartograph"));
        assert!(valid_map_name("carte.png.cartotiles"));
        assert!(valid_map_name("Carte.JPG"));
        assert!(!valid_map_name("x.cartograph"));
        for bad in ["", ".cache.cartograph", "../x.cartograph", "a/b.cartograph", "x.sh", "x", "a\tb.cartograph"] {
            assert!(!valid_plan_name(bad), "{bad:?}");
        }
        assert_eq!(field(" Pixel\t7\n "), "Pixel 7");
    }

    struct Answer {
        decision: Decision,
        offers: Vec<Offer>,
        received: Vec<String>,
        last_progress: u64,
    }

    impl Handler for Answer {
        fn decide(&mut self, offer: &Offer) -> Decision {
            self.offers.push(offer.clone());
            self.decision
        }
        fn progress(&mut self, done: u64, _total: u64) {
            self.last_progress = done;
        }
        fn received(&mut self, plan_file: &str) {
            self.received.push(plan_file.to_owned());
        }
    }

    /// Un « téléphone » qui reçoit une connexion dans `dir` et répond `decision`.
    fn phone(dir: &Path, decision: Decision) -> (SocketAddr, std::thread::JoinHandle<Answer>) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let dir = dir.to_owned();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut answer = Answer { decision, offers: vec![], received: vec![], last_progress: 0 };
            receive(stream, &dir, "Pixel\t7", &mut answer).unwrap();
            answer
        });
        (addr, server)
    }

    fn plan_json(name: &str, image: &str) -> String {
        let mut plan = Plan::new(name);
        plan.background = Some(crate::Background { file: image.into(), size: [1, 1], offset: [0.0, 0.0], scale: 1.0 });
        plan.to_json()
    }

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("carto-transfer-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Envoie le plan (et ses tuiles) comme le fait l'ordinateur.
    fn send(addr: SocketAddr, plan: &str, tiles: &[u8]) -> Result<bool, String> {
        let mut phone = Phone::connect(addr, Duration::from_secs(2)).unwrap();
        assert_eq!(phone.name, "Pixel 7");
        if !phone.offer("plan.cartograph", (plan.len() + tiles.len()) as u64, "PC")? {
            return Ok(false);
        }
        phone.send("carte.png.cartotiles", tiles.len() as u64, &mut &tiles[..], &mut |_| {})?;
        phone.send("plan.cartograph", plan.len() as u64, &mut plan.as_bytes(), &mut |_| {})?;
        Ok(true)
    }

    #[test]
    fn accept_and_replace() {
        let dir = temp_dir("replace");
        let tiles: Vec<u8> = (0..CHUNK * 2 + 17).map(|i| i as u8).collect();
        let plan = plan_json("Plan", "carte.png");
        let (addr, server) = phone(&dir, Decision::Replace);
        assert_eq!(send(addr, &plan, &tiles), Ok(true));
        let answer = server.join().unwrap();
        assert_eq!(
            answer.offers,
            [Offer {
                computer: "PC".into(),
                plan_file: "plan.cartograph".into(),
                bytes: (plan.len() + tiles.len()) as u64,
                exists: false
            }]
        );
        assert_eq!(answer.received, ["plan.cartograph"]);
        assert_eq!(answer.last_progress, (plan.len() + tiles.len()) as u64);
        assert_eq!(fs::read(dir.join("carte.png.cartotiles")).unwrap(), tiles);
        assert_eq!(fs::read_to_string(dir.join("plan.cartograph")).unwrap(), plan);

        // Deuxième envoi : le plan existe, il est remplacé.
        let plan2 = plan_json("Plan modifié", "carte.png");
        let (addr, server) = phone(&dir, Decision::Replace);
        assert_eq!(send(addr, &plan2, b"t"), Ok(true));
        assert!(server.join().unwrap().offers[0].exists);
        assert_eq!(fs::read_to_string(dir.join("plan.cartograph")).unwrap(), plan2);
        assert_eq!(fs::read(dir.join("carte.png.cartotiles")).unwrap(), b"t");
        let leftovers = fs::read_dir(&dir)
            .unwrap()
            .filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().ends_with(PART_SUFFIX));
        assert_eq!(leftovers.count(), 0);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn keep_both() {
        let dir = temp_dir("copy");
        fs::write(dir.join("plan.cartograph"), plan_json("Plan", "carte.png")).unwrap();
        fs::write(dir.join("carte.png.cartotiles"), b"ancienne").unwrap();
        // Des notes orphelines « plan 2 » : ce nom n'est pas libre.
        fs::write(dir.join("plan 2.cartograph.notes"), "{}").unwrap();
        let (addr, server) = phone(&dir, Decision::Copy);
        assert_eq!(send(addr, &plan_json("Plan", "carte.png"), b"nouvelle"), Ok(true));
        assert_eq!(server.join().unwrap().received, ["plan 3.cartograph"]);
        // L'ancien plan et sa carte sont intacts.
        assert_eq!(Plan::load(&dir.join("plan.cartograph")).unwrap().background.unwrap().file, "carte.png");
        assert_eq!(fs::read(dir.join("carte.png.cartotiles")).unwrap(), b"ancienne");
        // La copie a son nom et sa carte.
        let copy = Plan::load(&dir.join("plan 3.cartograph")).unwrap();
        assert_eq!(copy.name, "Plan 3");
        assert_eq!(copy.background.unwrap().file, "carte 2.png");
        assert_eq!(fs::read(dir.join("carte 2.png.cartotiles")).unwrap(), b"nouvelle");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn refuse() {
        let dir = temp_dir("refuse");
        let (addr, server) = phone(&dir, Decision::Refuse);
        assert_eq!(send(addr, &plan_json("Plan", "carte.png"), b"t"), Ok(false));
        assert!(server.join().unwrap().received.is_empty());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_what_was_offered() {
        let dir = temp_dir("offered");
        let (addr, server) = phone(&dir, Decision::Replace);
        let mut phone = Phone::connect(addr, Duration::from_secs(2)).unwrap();
        assert!(phone.offer("plan.cartograph", 10, "PC").unwrap());
        let err = phone.send("autre.cartograph", 2, &mut &b"{}"[..], &mut |_| {}).unwrap_err();
        assert!(err.contains("non annoncé"), "{err}");
        let err = phone.send("../x.png", 1, &mut &b"x"[..], &mut |_| {}).unwrap_err();
        assert!(err.contains("non annoncé"), "{err}");
        // Au-delà de la taille annoncée, le téléphone coupe.
        assert!(phone.send("carte.png", 20, &mut &[0u8; 20][..], &mut |_| {}).is_err());
        drop(phone);
        let _ = server.join();
        assert!(!dir.join("autre.cartograph").exists() && !dir.parent().unwrap().join("x.png").exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn scan_finds_phones() {
        let dir = temp_dir("scan");
        let (addr, server) = phone(&dir, Decision::Refuse);
        // Une simple recherche ne dérange pas le téléphone.
        assert_eq!(scan(None, &[addr], Duration::from_secs(2)), [Found { addr, name: "Pixel 7".into() }]);
        assert!(server.join().unwrap().offers.is_empty());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn not_cartographer() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            s.write_all(b"SSH-2.0-OpenSSH\n").unwrap();
        });
        assert!(Phone::connect(addr, Duration::from_secs(2)).is_err());
    }
}
