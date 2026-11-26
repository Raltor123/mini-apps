//! Écrit le plan d'exemple sur la sortie standard :
//!
//!     cargo run -p carto-core --example sample > exemple.cartograph

fn main() {
    println!("{}", carto_core::Plan::sample().to_json());
}
