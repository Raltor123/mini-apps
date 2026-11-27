//! Essais du cœur en ligne de commande, sans interface :
//!
//! ```sh
//! cargo run -p glaneur-core --example probe -- search "stromae alors on danse"
//! cargo run -p glaneur-core --example probe -- resolve <lien>
//! cargo run -p glaneur-core --example probe -- meta <lien>
//! cargo run -p glaneur-core --example probe -- mp3 <lien> <dossier> [début fin]
//! cargo run -p glaneur-core --example probe -- deezer 'artist:"Stromae" track:"Formidable"'
//! ```

use std::sync::atomic::AtomicBool;

use glaneur_core::matching::{self, Target};
use glaneur_core::video::Resolved;
use glaneur_core::ytdlp::{Engine, Kind, Request};
use glaneur_core::{Tags, time};

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let engine = Engine::detect().ok_or("yt-dlp introuvable")?;
    eprintln!("yt-dlp {} {:?}", engine.version()?, engine.js_runtimes);
    let arg = |i: usize| args.get(i).cloned().ok_or("argument manquant");
    match arg(0)?.as_str() {
        "search" => {
            for v in engine.search(&arg(1)?, 10)? {
                println!(
                    "{} | {} | {:?} | {}",
                    v.id,
                    v.title,
                    v.channel,
                    v.duration.map(time::format).unwrap_or_default()
                );
            }
        }
        "resolve" => match engine.resolve(&arg(1)?)? {
            Resolved::Video(d) => println!("{d:#?}"),
            Resolved::Playlist(p) => {
                println!("{} ({} vidéos)", p.title, p.entries.len());
                for v in p.entries.iter().take(10) {
                    println!("  {} | {}", v.id, v.title);
                }
            }
        },
        "meta" => {
            let Resolved::Video(d) = engine.resolve(&arg(1)?)? else { return Err("pas une vidéo".into()) };
            let target = Target::of(&d.video, None);
            println!("{:?} music={}", matching::guess(&d.video.title, d.video.channel.as_deref()), d.is_music());
            println!("{:?}", matching::queries(&target));
            for c in matching::find(&target)?.iter().take(8) {
                println!(
                    "{:.2} {} — {} [{}] {}s",
                    c.score, c.track.artist.name, c.track.title, c.track.album.title, c.track.duration
                );
            }
        }
        "mp3" => {
            let Resolved::Video(d) = engine.resolve(&arg(1)?)? else { return Err("pas une vidéo".into()) };
            let range = match (args.get(3), args.get(4)) {
                (Some(a), Some(b)) => Some((time::parse(a).ok_or("début")?, time::parse(b).ok_or("fin")?)),
                _ => None,
            };
            let best = matching::find(&Target::of(&d.video, range))?.into_iter().next();
            let tags = match &best {
                Some(c) => {
                    let details = glaneur_core::deezer::details(&c.track).ok();
                    Tags::from_deezer(&c.track, details.as_ref(), &d.video.url)
                }
                None => Tags::from_video(&d.video, Some(&d)),
            };
            let req = Request {
                url: d.video.url.clone(),
                kind: Kind::Mp3,
                range,
                precise_cut: true,
                out_dir: arg(2)?.into(),
                file_stem: tags.file_stem(),
            };
            let path = engine.download(&req, &mut |p| eprintln!("{p:?}"), &AtomicBool::new(false))?;
            let cover = tags.cover_url.as_deref().and_then(|u| glaneur_core::deezer::fetch_bytes(u).ok());
            tags.write_mp3(&path, cover.as_deref())?;
            println!("{} {tags:#?}", path.display());
        }
        "deezer" => {
            for t in glaneur_core::deezer::search(&arg(1)?, 10)? {
                println!("{} — {} [{}] {}s", t.artist.name, t.title, t.album.title, t.duration);
            }
        }
        other => return Err(format!("commande inconnue : {other}")),
    }
    Ok(())
}
