//! Protocole entre le téléphone et l'ordinateur, sur TCP (par le Wi-Fi, ou
//! par `adb forward`).
//!
//! Poignée de main, en lignes de texte (champs séparés par des tabulations) :
//!
//! - téléphone → `DISTANTLENS 1 \t <nom du téléphone>` dès la connexion ;
//! - ordinateur → `CONNECT \t <identifiant de l'ordinateur> \t <son nom>`
//!   (ou rien : une simple recherche des téléphones se contente de
//!   l'annonce et raccroche) ;
//! - téléphone → `ACCEPT` ou `REFUSE`, une fois que la personne a répondu
//!   sur le téléphone (ou tout de suite pour un ordinateur qu'elle a choisi
//!   de toujours accepter) : rien ne part sans son accord.
//!
//! Ensuite, des trames dans les deux sens : un octet de type, la longueur
//! (u32, gros-boutiste), le contenu ([`Frame`]).

use std::io::{self, BufRead, Read, Write};
use std::time::Duration;

use crate::camera::CameraInfo;
use crate::settings::StreamSettings;

/// Port TCP sur lequel le téléphone attend l'ordinateur (celui de
/// cartographer, 38741, plus un).
pub const PORT: u16 = 38742;

/// Début de la première ligne envoyée par le téléphone : reconnaît l'appli
/// parmi les autres services du réseau, et la version du protocole.
pub const HELLO: &str = "DISTANTLENS 1";

/// Temps laissé pour accepter ou refuser une connexion sur le téléphone.
pub const DECIDE_TIMEOUT: Duration = Duration::from_secs(60);

/// Taille maximale d'une trame (une image 4K très détaillée tient dedans).
pub const MAX_FRAME: usize = 16 << 20;

/// Ligne d'annonce du téléphone.
pub fn hello_line(phone_name: &str) -> String {
    format!("{HELLO}\t{}\n", clean_name(phone_name))
}

/// Nom du téléphone lu dans sa ligne d'annonce ; `None` si ce n'est pas
/// Distantlens (ou pas cette version du protocole).
pub fn parse_hello(line: &str) -> Option<String> {
    let rest = line.trim_end_matches(['\r', '\n']).strip_prefix(HELLO)?;
    match rest.strip_prefix('\t') {
        Some(name) => Some(clean_name(name)),
        None if rest.is_empty() => Some(String::new()),
        None => None,
    }
}

/// Demande de connexion de l'ordinateur.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Connect {
    /// Identifiant tiré au hasard une fois pour toutes par l'ordinateur : le
    /// téléphone s'en sert pour « toujours accepter » cet ordinateur.
    pub id: String,
    pub name: String,
}

impl Connect {
    pub fn line(&self) -> String {
        format!("CONNECT\t{}\t{}\n", clean_name(&self.id), clean_name(&self.name))
    }

    pub fn parse(line: &str) -> Option<Connect> {
        let mut parts = line.trim_end_matches(['\r', '\n']).split('\t');
        if parts.next()? != "CONNECT" {
            return None;
        }
        let id = clean_name(parts.next()?);
        let name = clean_name(parts.next().unwrap_or(""));
        (!id.is_empty()).then_some(Connect { id, name })
    }
}

/// Nom montré à l'autre appareil : une ligne, sans tabulation, raisonnable.
pub fn clean_name(name: &str) -> String {
    let name: String = name.chars().map(|c| if c.is_control() { ' ' } else { c }).take(64).collect();
    name.trim().to_owned()
}

/// Lit une ligne d'au plus 1 Ko, sans son retour à la ligne ; `None` en fin
/// de connexion.
pub fn read_line(reader: &mut impl BufRead) -> io::Result<Option<String>> {
    let mut line = String::new();
    if reader.take(1024).read_line(&mut line)? == 0 {
        return Ok(None);
    }
    Ok(Some(line.trim_end_matches(['\r', '\n']).to_owned()))
}

pub fn invalid(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.into())
}

/// Morceau de vidéo H.264 (flux « Annex B », avec les codes de début).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Packet {
    /// Instant de l'image, en microsecondes (horloge du téléphone).
    pub pts_us: u64,
    /// Paramètres du flux (SPS/PPS) et non une image.
    pub config: bool,
    /// Image clé : on peut commencer à décoder ici.
    pub key: bool,
    pub data: Vec<u8>,
}

/// Trames échangées une fois la connexion acceptée.
#[derive(Clone, Debug, PartialEq)]
pub enum Frame {
    /// Téléphone → ordinateur : caméras disponibles et ce qu'elles savent faire.
    Cameras(Vec<CameraInfo>),
    /// Dans les deux sens : réglages du flux (appliqués par le téléphone, ou
    /// demandés par l'ordinateur).
    Settings(StreamSettings),
    /// Téléphone → ordinateur : vidéo.
    Video(Packet),
    /// Ordinateur → téléphone : envoyer une image clé dès que possible.
    KeyFrame,
    /// Téléphone → ordinateur : message à montrer (erreur de caméra…).
    Message(String),
    /// Téléphone → ordinateur : quarts de tour (sens horaire) à appliquer
    /// aux images pour qu'elles soient droites, selon la façon dont le
    /// téléphone est tenu.
    Rotation(u8),
}

const VIDEO: u8 = b'V';
const CAMERAS: u8 = b'C';
const SETTINGS: u8 = b'S';
const KEY_FRAME: u8 = b'K';
const MESSAGE: u8 = b'M';
const ROTATION: u8 = b'O';

const FLAG_CONFIG: u8 = 1;
const FLAG_KEY: u8 = 2;

impl Frame {
    /// Écrit la trame (en un seul appel à `write_all`).
    pub fn write(&self, w: &mut impl Write) -> io::Result<()> {
        let (kind, body): (u8, Vec<u8>) = match self {
            Frame::Cameras(cams) => (CAMERAS, crate::camera::to_text(cams).into_bytes()),
            Frame::Settings(s) => (SETTINGS, s.to_text().into_bytes()),
            Frame::Message(m) => (MESSAGE, m.as_bytes().to_vec()),
            Frame::KeyFrame => (KEY_FRAME, vec![]),
            Frame::Rotation(q) => (ROTATION, vec![q % 4]),
            Frame::Video(p) => {
                let mut body = Vec::with_capacity(9 + p.data.len());
                body.push(if p.config { FLAG_CONFIG } else { 0 } | if p.key { FLAG_KEY } else { 0 });
                body.extend_from_slice(&p.pts_us.to_be_bytes());
                body.extend_from_slice(&p.data);
                (VIDEO, body)
            }
        };
        if body.len() > MAX_FRAME {
            return Err(invalid("trame trop grande"));
        }
        let mut buf = Vec::with_capacity(5 + body.len());
        buf.push(kind);
        buf.extend_from_slice(&(body.len() as u32).to_be_bytes());
        buf.extend_from_slice(&body);
        w.write_all(&buf)
    }

    /// Lit la trame suivante ; `None` en fin de connexion. Les types
    /// inconnus (version plus récente de l'autre côté) sont sautés.
    pub fn read(r: &mut impl Read) -> io::Result<Option<Frame>> {
        loop {
            let mut head = [0u8; 5];
            match r.read_exact(&mut head[..1]) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
                Err(e) => return Err(e),
            }
            r.read_exact(&mut head[1..])?;
            let len = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize;
            if len > MAX_FRAME {
                return Err(invalid("trame trop grande"));
            }
            let mut body = vec![0u8; len];
            r.read_exact(&mut body)?;
            let text = || String::from_utf8_lossy(&body).into_owned();
            return Ok(Some(match head[0] {
                VIDEO => {
                    if body.len() < 9 {
                        return Err(invalid("trame vidéo trop courte"));
                    }
                    let flags = body[0];
                    let pts_us = u64::from_be_bytes(body[1..9].try_into().unwrap());
                    body.drain(..9);
                    Frame::Video(Packet {
                        pts_us,
                        config: flags & FLAG_CONFIG != 0,
                        key: flags & FLAG_KEY != 0,
                        data: body,
                    })
                }
                CAMERAS => Frame::Cameras(crate::camera::parse_text(&text())),
                SETTINGS => Frame::Settings(StreamSettings::parse(&text())),
                KEY_FRAME => Frame::KeyFrame,
                MESSAGE => Frame::Message(text()),
                ROTATION if !body.is_empty() => Frame::Rotation(body[0] % 4),
                _ => continue,
            }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::Facing;

    #[test]
    fn hello_round_trip() {
        let line = hello_line("Pixel 9 du salon");
        assert_eq!(line, "DISTANTLENS 1\tPixel 9 du salon\n");
        assert_eq!(parse_hello(&line).as_deref(), Some("Pixel 9 du salon"));
    }

    #[test]
    fn hello_rejects_other_services() {
        assert_eq!(parse_hello("SSH-2.0-OpenSSH_9.9"), None);
        assert_eq!(parse_hello("DISTANTLENS 10\tx"), None);
        assert_eq!(parse_hello("DISTANTLENS 1").as_deref(), Some(""));
    }

    #[test]
    fn names_stay_on_one_line() {
        assert_eq!(clean_name(" a\tb\nc "), "a b c");
        assert_eq!(clean_name(&"x".repeat(100)).len(), 64);
    }

    #[test]
    fn connect_round_trip() {
        let c = Connect { id: "3f9a".into(), name: "bureau".into() };
        assert_eq!(Connect::parse(&c.line()), Some(c));
        assert_eq!(Connect::parse("CONNECT\t\tx"), None);
        assert_eq!(Connect::parse("OFFER\t1\tx"), None);
    }

    #[test]
    fn frames_round_trip() {
        let frames = vec![
            Frame::Cameras(vec![CameraInfo {
                id: "0".into(),
                facing: Facing::Back,
                focal_mm: 5.4,
                orientation: 90,
                sizes: vec![(1920, 1080), (1280, 720)],
                fps_ranges: vec![(15, 30), (30, 30)],
            }]),
            Frame::Settings(StreamSettings { camera: "2".into(), ..Default::default() }),
            Frame::Video(Packet { pts_us: 123_456, config: false, key: true, data: vec![0, 0, 0, 1, 0x65, 9] }),
            Frame::KeyFrame,
            Frame::Message("caméra occupée".into()),
            Frame::Rotation(3),
        ];
        let mut buf = vec![];
        for f in &frames {
            f.write(&mut buf).unwrap();
        }
        // Un type inconnu au milieu est sauté.
        buf.splice(0..0, [b'Z', 0, 0, 0, 2, 7, 7]);
        let mut r = &buf[..];
        let mut read = vec![];
        while let Some(f) = Frame::read(&mut r).unwrap() {
            read.push(f);
        }
        assert_eq!(read, frames);
    }

    #[test]
    fn oversized_frame_is_refused() {
        let mut buf = vec![b'V'];
        buf.extend_from_slice(&(MAX_FRAME as u32 + 1).to_be_bytes());
        assert!(Frame::read(&mut &buf[..]).is_err());
    }
}
