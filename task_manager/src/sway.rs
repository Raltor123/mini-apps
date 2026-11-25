//! Client minimal pour l'IPC de sway (protocole compatible i3).

use crate::i18n::tr;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

const MAGIC: &[u8; 6] = b"i3-ipc";
const RUN_COMMAND: u32 = 0;
const GET_TREE: u32 = 4;

#[derive(Clone, Debug)]
pub struct Window {
    pub pid: i32,
    pub app_id: String,
    pub title: String,
}

fn socket_path() -> Option<String> {
    std::env::var("SWAYSOCK").ok().filter(|s| !s.is_empty())
}

pub fn available() -> bool {
    socket_path().is_some()
}

fn request(kind: u32, payload: &str) -> std::io::Result<Vec<u8>> {
    let path = socket_path().ok_or_else(|| std::io::Error::other(tr!("SWAYSOCK not set", "SWAYSOCK absent")))?;
    let mut s = UnixStream::connect(path)?;
    s.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut msg = Vec::with_capacity(14 + payload.len());
    msg.extend_from_slice(MAGIC);
    msg.extend_from_slice(&(payload.len() as u32).to_ne_bytes());
    msg.extend_from_slice(&kind.to_ne_bytes());
    msg.extend_from_slice(payload.as_bytes());
    s.write_all(&msg)?;
    let mut header = [0u8; 14];
    s.read_exact(&mut header)?;
    if &header[..6] != MAGIC {
        return Err(std::io::Error::other(tr!("invalid IPC reply", "réponse IPC invalide")));
    }
    let len = u32::from_ne_bytes(header[6..10].try_into().unwrap()) as usize;
    let mut body = vec![0u8; len];
    s.read_exact(&mut body)?;
    Ok(body)
}

pub fn run_command(cmd: &str) -> std::io::Result<()> {
    request(RUN_COMMAND, cmd).map(|_| ())
}

/// Liste toutes les fenêtres (tiling + flottantes) avec leur PID.
pub fn windows() -> Vec<Window> {
    let Ok(body) = request(GET_TREE, "") else {
        return Vec::new();
    };
    let Ok(tree) = serde_json::from_slice::<serde_json::Value>(&body) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    walk(&tree, &mut out);
    out
}

fn walk(node: &serde_json::Value, out: &mut Vec<Window>) {
    let ty = node["type"].as_str().unwrap_or("");
    if (ty == "con" || ty == "floating_con")
        && let Some(pid) = node["pid"].as_i64()
        && pid > 0
    {
        let app_id = node["app_id"]
            .as_str()
            .map(str::to_owned)
            .or_else(|| node["window_properties"]["class"].as_str().map(str::to_owned))
            .unwrap_or_default();
        out.push(Window { pid: pid as i32, app_id, title: node["name"].as_str().unwrap_or("").to_owned() });
    }
    for key in ["nodes", "floating_nodes"] {
        if let Some(children) = node[key].as_array() {
            for c in children {
                walk(c, out);
            }
        }
    }
}

/// Demande à sway de rendre notre fenêtre flottante dès son apparition.
pub fn make_self_floating(width: u32, height: u32) {
    if !available() {
        return;
    }
    let pid = std::process::id();
    let rule = format!(
        "for_window [pid={pid}] floating enable, resize set width {width} px height {height} px, move position center"
    );
    let _ = run_command(&rule);
    // Filet de sécurité si la fenêtre était déjà mappée avant la règle.
    std::thread::spawn(move || {
        for _ in 0..10 {
            std::thread::sleep(Duration::from_millis(300));
            if windows().iter().any(|w| w.pid == pid as i32) {
                let _ = run_command(&format!("[pid={pid}] floating enable"));
                break;
            }
        }
    });
}
