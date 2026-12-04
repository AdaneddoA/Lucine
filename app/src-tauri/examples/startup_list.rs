// Elenca le voci di avvio come le vede Lucine (non cambia niente): `cargo run --example startup_list`
fn main() {
    for e in app_lib::startup::list() {
        println!("{} {:<40} {:?} {}", if e.enabled { "ON " } else { "off" }, e.name, e.kind, e.command);
    }
}
