// Esegue la diagnostica da terminale, senza finestra: `cargo run --example scan`
fn main() {
    let report = app_lib::diagnostics::scan();
    println!("{}", serde_json::to_string_pretty(&report).unwrap());
}
