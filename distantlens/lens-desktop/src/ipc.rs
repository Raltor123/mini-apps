//! Dialogue entre la fenêtre et le service, sur un socket Unix
//! (`$XDG_RUNTIME_DIR/distantlens.sock`) : des messages faits d'un octet de
//! type, de la longueur (u32, gros-boutiste) et du contenu.
//!
//! Service → fenêtre : [`STATE`] (lignes `clé=valeur`), [`PHONES`],
//! [`CAMERAS`], [`SETTINGS`], [`PREVIEW`] (largeur et hauteur en u16, puis
//! l'image I420), [`RAISE`], [`QUIT`] (le service s'arrête : la fenêtre aussi).
//!
//! Fenêtre → service : [`DISCOVER`], [`CONNECT`] (`clé \t nom`),
//! [`DISCONNECT`], [`SETTINGS`], [`OUTPUT`] (`rotation=…`, `mirror=…`),
//! [`WANT_PREVIEW`] (`1` ou `0`), [`QUIT`].

use std::env;
use std::io::{self, Read, Write};
use std::path::PathBuf;

pub const STATE: u8 = b'T';
pub const PHONES: u8 = b'P';
pub const CAMERAS: u8 = b'C';
pub const SETTINGS: u8 = b'S';
pub const PREVIEW: u8 = b'F';
pub const DISCOVER: u8 = b'D';
pub const CONNECT: u8 = b'O';
pub const DISCONNECT: u8 = b'X';
pub const OUTPUT: u8 = b'R';
pub const WANT_PREVIEW: u8 = b'V';
pub const QUIT: u8 = b'Q';
/// Service → fenêtre : se montrer (clic sur l'icône).
pub const RAISE: u8 = b'W';

const MAX_MESSAGE: usize = 32 << 20;

/// Type et contenu d'un message.
pub type Message = (u8, Vec<u8>);

/// Chemin du socket du service.
pub fn socket_path() -> PathBuf {
    let dir = env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(format!("/tmp/distantlens-{}", unsafe { libc::getuid() })));
    dir.join("distantlens.sock")
}

pub fn write(w: &mut impl Write, kind: u8, body: &[u8]) -> io::Result<()> {
    let mut buf = Vec::with_capacity(5 + body.len());
    buf.push(kind);
    buf.extend_from_slice(&(body.len() as u32).to_be_bytes());
    buf.extend_from_slice(body);
    w.write_all(&buf)
}

/// Message suivant ; `None` en fin de connexion.
pub fn read(r: &mut impl Read) -> io::Result<Option<(u8, Vec<u8>)>> {
    let mut head = [0u8; 5];
    match r.read_exact(&mut head) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let len = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize;
    if len > MAX_MESSAGE {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "message trop grand"));
    }
    let mut body = vec![0u8; len];
    r.read_exact(&mut body)?;
    Ok(Some((head[0], body)))
}

/// Lignes `clé=valeur`.
pub fn key_values(text: &str) -> impl Iterator<Item = (&str, &str)> {
    text.lines().filter_map(|l| l.split_once('='))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_round_trip() {
        let mut buf = vec![];
        write(&mut buf, STATE, b"phase=idle\n").unwrap();
        write(&mut buf, QUIT, b"").unwrap();
        let mut r = &buf[..];
        assert_eq!(read(&mut r).unwrap(), Some((STATE, b"phase=idle\n".to_vec())));
        assert_eq!(read(&mut r).unwrap(), Some((QUIT, vec![])));
        assert_eq!(read(&mut r).unwrap(), None);
        assert_eq!(key_values("a=1\nb\nc=x=y").collect::<Vec<_>>(), vec![("a", "1"), ("c", "x=y")]);
    }
}
