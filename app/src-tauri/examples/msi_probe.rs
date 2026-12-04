// Sola lettura: apre la scheda MSI e stampa ciò che la scheda dichiara.
// `cargo run --example msi_probe`
fn main() {
    app_lib::logging::init();
    match app_lib::drivers::msi_mystic::MsiMystic::open() {
        Ok(board) => println!("{:#?}", board.info),
        Err(e) => {
            eprintln!("ERRORE: {e}");
            std::process::exit(1);
        }
    }
    std::thread::sleep(std::time::Duration::from_millis(300));
}
