//! Distantlens : ce que partagent le téléphone et l'ordinateur — le
//! protocole réseau et les réglages du flux vidéo.
//!
//! Le téléphone, quand il est « visible sur le réseau », écoute sur [`PORT`]
//! et s'annonce sous son nom ; l'ordinateur se connecte à celui qu'on
//! choisit, et le téléphone demande d'accepter la connexion avant d'envoyer
//! quoi que ce soit (protocole détaillé dans [`protocol`]).

pub mod protocol;
pub mod settings;

pub use protocol::{HELLO, PORT};
pub use settings::{Facing, StreamSettings};
