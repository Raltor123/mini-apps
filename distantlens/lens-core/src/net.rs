//! Connexion entre le téléphone et l'ordinateur : recherche des téléphones
//! sur le réseau local, poignée de main des deux côtés (voir [`crate::protocol`]).

use std::io::{self, BufReader, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, UdpSocket};
use std::time::Duration;

use crate::protocol::{Connect, DECIDE_TIMEOUT, PORT, hello_line, invalid, parse_hello, read_line};

/// Délai pour qu'un téléphone réponde (annonce, trames).
pub const IO_TIMEOUT: Duration = Duration::from_secs(10);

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

/// Se connecte à `addr` et lit l'annonce : le nom du téléphone, et la
/// connexion prête pour la suite.
fn open(addr: SocketAddr, timeout: Duration) -> io::Result<(String, TcpStream, BufReader<TcpStream>)> {
    let stream = TcpStream::connect_timeout(&addr, timeout)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_nodelay(true)?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let line = read_line(&mut reader)?.unwrap_or_default();
    let name = parse_hello(&line).ok_or_else(|| invalid("pas Distantlens"))?;
    Ok((name, stream, reader))
}

/// Nom du téléphone qui écoute à `addr`, s'il y en a un.
pub fn probe(addr: SocketAddr, timeout: Duration) -> io::Result<String> {
    open(addr, timeout).map(|(name, ..)| name)
}

/// Téléphone trouvé sur le réseau.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub addr: SocketAddr,
    pub name: String,
}

/// Cherche les téléphones visibles parmi les 254 voisins de `local` (en
/// /24) et aux adresses `extra` ; triés par nom.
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
                if let Ok(name) = probe(addr, timeout) {
                    found.lock().unwrap().push(Found { addr, name });
                }
            });
        }
    });
    let mut found = found.into_inner().unwrap();
    found.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.addr.cmp(&b.addr)));
    found
}

/// Pourquoi une connexion n'a pas abouti.
#[derive(Debug)]
pub enum ConnectError {
    /// La personne a refusé sur le téléphone (ou n'a pas répondu à temps).
    Refused,
    Io(io::Error),
}

impl From<io::Error> for ConnectError {
    fn from(e: io::Error) -> Self {
        ConnectError::Io(e)
    }
}

/// Connexion acceptée par le téléphone.
pub struct Session {
    pub phone_name: String,
    /// Pour écrire des trames.
    pub stream: TcpStream,
    /// Pour lire les trames (tamponné).
    pub reader: BufReader<TcpStream>,
}

/// Côté ordinateur : se connecte au téléphone à `addr` et attend que la
/// personne accepte (au plus [`DECIDE_TIMEOUT`]).
pub fn connect(addr: SocketAddr, me: &Connect) -> Result<Session, ConnectError> {
    let (phone_name, mut stream, mut reader) = open(addr, IO_TIMEOUT)?;
    stream.write_all(me.line().as_bytes())?;
    stream.set_read_timeout(Some(DECIDE_TIMEOUT + Duration::from_secs(5)))?;
    let answer = read_line(&mut reader)?;
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    match answer.as_deref() {
        Some("ACCEPT") => Ok(Session { phone_name, stream, reader }),
        Some("REFUSE") | None => Err(ConnectError::Refused),
        Some(other) => Err(invalid(format!("réponse inattendue : {other}")).into()),
    }
}

/// Côté téléphone : s'annonce sous `name` sur la connexion entrante, lit la
/// demande de l'ordinateur et la soumet à `decide`. Renvoie l'ordinateur
/// accepté, ou `None` (simple recherche, ou refus).
pub fn answer(
    stream: &TcpStream,
    name: &str,
    decide: impl FnOnce(&Connect) -> bool,
) -> io::Result<Option<(Connect, BufReader<TcpStream>)>> {
    stream.set_nodelay(true)?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    let mut w = stream;
    w.write_all(hello_line(name).as_bytes())?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let Some(line) = read_line(&mut reader)? else { return Ok(None) };
    let Some(computer) = Connect::parse(&line) else { return Err(invalid("demande illisible")) };
    let accepted = decide(&computer);
    w.write_all(if accepted { b"ACCEPT\n" } else { b"REFUSE\n" })?;
    Ok(accepted.then_some((computer, reader)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::Frame;
    use crate::settings::StreamSettings;
    use std::net::TcpListener;

    fn phone(accept: bool) -> (SocketAddr, std::thread::JoinHandle<Option<String>>) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            // Première connexion : une recherche, qui raccroche après l'annonce.
            let (probe, _) = listener.accept().unwrap();
            assert!(answer(&probe, "Téléphone", |_| panic!("pas de demande")).unwrap().is_none());
            let (stream, _) = listener.accept().unwrap();
            let (computer, mut reader) = answer(&stream, "Téléphone", |_| accept).unwrap()?;
            Frame::Settings(StreamSettings::default()).write(&mut &stream).unwrap();
            assert_eq!(Frame::read(&mut reader).unwrap(), Some(Frame::KeyFrame));
            Some(computer.name)
        });
        (addr, handle)
    }

    #[test]
    fn handshake_then_frames() {
        let (addr, handle) = phone(true);
        assert_eq!(probe(addr, IO_TIMEOUT).unwrap(), "Téléphone");
        let me = Connect { id: "abc".into(), name: "bureau".into() };
        let mut session = connect(addr, &me).ok().unwrap();
        assert_eq!(session.phone_name, "Téléphone");
        assert_eq!(Frame::read(&mut session.reader).unwrap(), Some(Frame::Settings(StreamSettings::default())));
        Frame::KeyFrame.write(&mut session.stream).unwrap();
        assert_eq!(handle.join().unwrap().as_deref(), Some("bureau"));
    }

    #[test]
    fn refusal() {
        let (addr, handle) = phone(false);
        probe(addr, IO_TIMEOUT).unwrap();
        let me = Connect { id: "abc".into(), name: "bureau".into() };
        assert!(matches!(connect(addr, &me), Err(ConnectError::Refused)));
        assert_eq!(handle.join().unwrap(), None);
    }
}
