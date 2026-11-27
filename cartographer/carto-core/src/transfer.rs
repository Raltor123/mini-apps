//! Envoi de fichiers de l'ordinateur au téléphone par le réseau local
//! (Wi-Fi), sans adb ni mode développeur : l'appli du téléphone écoute sur
//! [`PORT`] tant qu'elle tourne, l'ordinateur la cherche sur son réseau et
//! s'y connecte (une connexion sortante : rien à ouvrir dans son pare-feu).
//!
//! Protocole, sur TCP :
//!
//! - téléphone → `CARTOGRAPHER 1\n` dès la connexion ;
//! - pour chaque fichier, ordinateur → `FILE <octets> <nom>\n` puis le
//!   contenu, et téléphone → `OK\n` ou `ERR <message>\n`.
//!
//! Le téléphone n'accepte que de simples noms de fichiers de plans, de
//! tuiles ou d'images, qu'il écrit dans son dossier des plans sous un nom
//! temporaire puis renomme : l'appli ne voit jamais un fichier à moitié reçu.

use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, UdpSocket};
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

/// Port TCP sur lequel le téléphone attend les envois.
pub const PORT: u16 = 38741;

/// Première ligne envoyée par le téléphone : reconnaît l'appli parmi les
/// autres services du réseau.
const HELLO: &str = "CARTOGRAPHER 1";

/// Suffixe des fichiers en cours de réception (supprimés au lancement s'il
/// en reste).
pub const PART_SUFFIX: &str = ".receiving";

/// Extensions acceptées par le téléphone.
const ALLOWED: &[&str] = &["cartograph", "cartotiles", "png", "jpg", "jpeg"];

/// Délai au-delà duquel une connexion silencieuse est abandonnée.
const IO_TIMEOUT: Duration = Duration::from_secs(30);

/// Taille des morceaux copiés (et pas de la progression).
const CHUNK: usize = 256 * 1024;

/// Nom acceptable pour un fichier reçu : un simple nom (pas de chemin, pas
/// de fichier caché) avec une extension connue.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && !name.starts_with('.')
        && !name.contains(['/', '\\', '\0', '\n', '\r'])
        && Path::new(name)
            .extension()
            .and_then(|x| x.to_str())
            .is_some_and(|x| ALLOWED.iter().any(|a| x.eq_ignore_ascii_case(a)))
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

// --- Côté téléphone ----------------------------------------------------------

/// Lit une ligne d'au plus 1 Ko, sans son retour à la ligne ; `None` en fin
/// de connexion.
fn read_line(reader: &mut impl BufRead) -> io::Result<Option<String>> {
    let mut line = String::new();
    if reader.take(1024).read_line(&mut line)? == 0 {
        return Ok(None);
    }
    if !line.ends_with('\n') {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "ligne trop longue"));
    }
    line.pop();
    Ok(Some(line))
}

/// Reçoit les fichiers envoyés sur `stream` dans `dir`, jusqu'à la fin de la
/// connexion. `received` est appelé avec le nom de chaque fichier arrivé.
pub fn receive(stream: TcpStream, dir: &Path, received: &mut dyn FnMut(&str)) -> io::Result<()> {
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    let mut writer = stream.try_clone()?;
    let mut reader = BufReader::new(stream);
    writer.write_all(format!("{HELLO}\n").as_bytes())?;

    static COUNTER: AtomicU32 = AtomicU32::new(0);
    while let Some(line) = read_line(&mut reader)? {
        let mut parts = line.splitn(3, ' ');
        let (Some("FILE"), Some(size), Some(name)) = (parts.next(), parts.next(), parts.next()) else {
            return Err(io::Error::new(io::ErrorKind::InvalidData, format!("commande inconnue : {line}")));
        };
        let size: u64 =
            size.parse().map_err(|_| io::Error::new(io::ErrorKind::InvalidData, format!("taille : {size}")))?;

        // En cas d'erreur, le contenu est tout de même lu (et jeté) pour
        // pouvoir répondre : l'ordinateur attend la réponse après l'envoi.
        let part = dir.join(format!(".{}{PART_SUFFIX}", COUNTER.fetch_add(1, Ordering::Relaxed)));
        let mut error = None;
        let mut file = if valid_name(name) {
            File::create(&part).map_err(|e| error = Some(e.to_string())).ok()
        } else {
            error = Some(format!("nom refusé : {name}"));
            None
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
            if let Some(f) = &mut file
                && let Err(e) = f.write_all(&buf[..n])
            {
                error = Some(e.to_string());
                file = None;
            }
        }
        if let Some(f) = file
            && error.is_none()
            && let Err(e) = f.sync_all().and_then(|()| fs::rename(&part, dir.join(name)))
        {
            error = Some(e.to_string());
        }
        match error {
            None => {
                writer.write_all(b"OK\n")?;
                received(name);
            }
            Some(e) => {
                let _ = fs::remove_file(&part);
                writer.write_all(format!("ERR {}\n", e.replace('\n', " ")).as_bytes())?;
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

/// Connexion à l'appli d'un téléphone.
pub struct Phone {
    pub addr: SocketAddr,
    writer: TcpStream,
    reader: BufReader<TcpStream>,
}

impl Phone {
    /// Se connecte à `addr` et vérifie que c'est bien l'appli qui répond.
    pub fn connect(addr: SocketAddr, timeout: Duration) -> io::Result<Phone> {
        let stream = TcpStream::connect_timeout(&addr, timeout)?;
        stream.set_read_timeout(Some(timeout))?;
        let mut reader = BufReader::new(stream.try_clone()?);
        if read_line(&mut reader)?.as_deref() != Some(HELLO) {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "pas Cartographer"));
        }
        stream.set_read_timeout(Some(IO_TIMEOUT))?;
        stream.set_write_timeout(Some(IO_TIMEOUT))?;
        Ok(Phone { addr, writer: stream, reader })
    }

    /// Cherche l'appli sur le réseau local (les 254 adresses voisines de
    /// `local`, en /24), en parallèle ; la première qui répond.
    pub fn scan(local: Ipv4Addr, timeout: Duration) -> Option<Phone> {
        let [a, b, c, _] = local.octets();
        let found = std::sync::Mutex::new(None);
        std::thread::scope(|s| {
            for d in 1..=254 {
                let found = &found;
                s.spawn(move || {
                    let addr = SocketAddr::from((Ipv4Addr::new(a, b, c, d), PORT));
                    if let Ok(phone) = Phone::connect(addr, timeout) {
                        found.lock().unwrap().get_or_insert(phone);
                    }
                });
            }
        });
        found.into_inner().unwrap()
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
        match read_line(&mut self.reader).map_err(io)? {
            Some(line) if line == "OK" => Ok(()),
            Some(line) => Err(line.strip_prefix("ERR ").unwrap_or(&line).to_owned()),
            None => Err("connexion fermée par le téléphone".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn names() {
        assert!(valid_name("Égout.cartograph"));
        assert!(valid_name("carte.png.cartotiles"));
        assert!(valid_name("Carte.JPG"));
        for bad in ["", ".cache.cartograph", "../x.cartograph", "a/b.png", "x.sh", "x", "x.cartograph\n"] {
            assert!(!valid_name(bad), "{bad:?}");
        }
    }

    #[test]
    fn round_trip() {
        let dir = std::env::temp_dir().join(format!("carto-transfer-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let server_dir = dir.clone();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut names = vec![];
            receive(stream, &server_dir, &mut |n| names.push(n.to_owned())).unwrap();
            names
        });

        let mut phone = Phone::connect(addr, Duration::from_secs(2)).unwrap();
        let big: Vec<u8> = (0..CHUNK * 2 + 17).map(|i| i as u8).collect();
        let mut last = 0;
        phone.send("carte.png.cartotiles", big.len() as u64, &mut &big[..], &mut |n| last = n).unwrap();
        assert_eq!(last, big.len() as u64);
        phone.send("plan.cartograph", 2, &mut &b"{}"[..], &mut |_| {}).unwrap();
        let err = phone.send("../evil.cartograph", 3, &mut &b"abc"[..], &mut |_| {}).unwrap_err();
        assert!(err.contains("refusé"), "{err}");
        // Après un refus, la connexion sert encore.
        phone.send("vide.png", 0, &mut &b""[..], &mut |_| {}).unwrap();
        drop(phone);

        assert_eq!(server.join().unwrap(), ["carte.png.cartotiles", "plan.cartograph", "vide.png"]);
        assert_eq!(fs::read(dir.join("carte.png.cartotiles")).unwrap(), big);
        assert_eq!(fs::read(dir.join("plan.cartograph")).unwrap(), b"{}");
        assert!(!dir.parent().unwrap().join("evil.cartograph").exists());
        let leftovers = fs::read_dir(&dir)
            .unwrap()
            .filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().ends_with(PART_SUFFIX));
        assert_eq!(leftovers.count(), 0);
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
