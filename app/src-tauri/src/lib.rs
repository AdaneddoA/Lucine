use tauri::{
    Manager, WebviewUrl, WebviewWindowBuilder,
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
};

pub mod autostart;
pub mod color;
pub mod diagnostics;
pub mod drivers;
pub mod elevation;
pub mod engine;
pub mod fans;
pub mod gpu;
pub mod lcd;
pub mod lcd_media;
pub mod lcd_render;
pub mod logging;
pub mod presets;
pub mod startup;

#[tauri::command(async)]
fn scan_devices() -> diagnostics::ScanReport {
    diagnostics::scan()
}

#[tauri::command(async)]
fn engine_state() -> Result<engine::EngineState, String> {
    engine::get_state().inspect_err(|e| tracing::error!("engine_state: {e}"))
}

#[tauri::command(async)]
fn engine_set(device: String, settings: engine::DeviceSettings) -> Result<engine::DeviceState, String> {
    engine::apply(&device, settings).inspect_err(|e| tracing::error!("engine_set({device}): {e}"))
}

#[tauri::command(async)]
fn fans_state() -> Result<fans::FanState, String> {
    fans::state().inspect_err(|e| tracing::error!("fans_state: {e}"))
}

#[tauri::command(async)]
fn fans_set(settings: fans::FanSettings) -> Result<fans::FanState, String> {
    tracing::info!("Ventole: profilo {:?}", settings.profile);
    fans::set(settings).inspect_err(|e| tracing::error!("fans_set: {e}"))
}

#[tauri::command(async)]
fn fans_identify(channel: usize) -> Result<(), String> {
    fans::identify(channel).inspect_err(|e| tracing::error!("fans_identify({channel}): {e}"))
}

#[tauri::command(async)]
fn startup_list() -> Vec<startup::Entry> {
    startup::list()
}

#[tauri::command(async)]
fn startup_set(id: String, enabled: bool) -> Result<startup::Entry, String> {
    startup::set_enabled(&id, enabled).inspect_err(|e| tracing::error!("startup_set({id}, {enabled}): {e}"))
}

#[tauri::command(async)]
fn presets_list() -> presets::PresetList {
    presets::list()
}

#[tauri::command(async)]
fn presets_save(name: String) -> Result<presets::PresetList, String> {
    presets::save_new(&name).inspect_err(|e| tracing::error!("presets_save: {e}"))
}

#[tauri::command(async)]
fn presets_overwrite(id: String) -> Result<presets::PresetList, String> {
    presets::overwrite(&id).inspect_err(|e| tracing::error!("presets_overwrite: {e}"))
}

#[tauri::command(async)]
fn presets_rename(id: String, name: String) -> Result<presets::PresetList, String> {
    presets::rename(&id, &name).inspect_err(|e| tracing::error!("presets_rename: {e}"))
}

#[tauri::command(async)]
fn presets_delete(id: String) -> Result<presets::PresetList, String> {
    presets::delete(&id).inspect_err(|e| tracing::error!("presets_delete: {e}"))
}

#[tauri::command(async)]
fn presets_apply(id: String) -> Result<presets::Applied, String> {
    presets::apply(&id).inspect_err(|e| tracing::error!("presets_apply: {e}"))
}

#[tauri::command(async)]
fn lcd_state() -> Result<lcd::LcdState, String> {
    lcd::state().inspect_err(|e| tracing::error!("lcd_state: {e}"))
}

#[tauri::command(async)]
fn lcd_set(settings: lcd::LcdSettings) -> Result<lcd::LcdState, String> {
    tracing::info!("Schermo: tema {:?}, luminosità {}%, rotazione {}°, {}", settings.theme, settings.brightness, settings.rotation, if settings.enabled { "acceso" } else { "spento" });
    lcd::set(settings).inspect_err(|e| tracing::error!("lcd_set: {e}"))
}

/// Carica l'immagine o la GIF scelta: il corpo della richiesta è il file, il nome è nell'intestazione `x-file-name`.
#[tauri::command(async)]
fn lcd_set_media(request: tauri::ipc::Request<'_>) -> Result<lcd::LcdState, String> {
    let tauri::ipc::InvokeBody::Raw(bytes) = request.body() else {
        return Err("file non ricevuto".into());
    };
    let name = request.headers().get("x-file-name").and_then(|v| v.to_str().ok()).map(lcd::decode_name).unwrap_or_else(|| "immagine".into());
    lcd::set_media(bytes, &name).inspect_err(|e| tracing::error!("lcd_set_media({name}): {e}"))
}

/// Riavvia lo schermo del dissipatore (se non risponde).
#[tauri::command(async)]
fn lcd_restart() -> Result<lcd::LcdState, String> {
    lcd::restart()
}

#[tauri::command(async)]
fn lcd_clear_media() -> Result<lcd::LcdState, String> {
    tracing::info!("Schermo: immagine rimossa");
    lcd::clear_media().inspect_err(|e| tracing::error!("lcd_clear_media: {e}"))
}

/// Il file dell'immagine caricata (per mostrarlo nell'editor).
#[tauri::command(async)]
fn lcd_media_file() -> tauri::ipc::Response {
    tauri::ipc::Response::new(lcd::media_file())
}

/// Immagine attuale dello schermo: 4 byte (larghezza e altezza) e poi i pixel RGB.
#[tauri::command(async)]
fn lcd_preview() -> tauri::ipc::Response {
    tauri::ipc::Response::new(lcd::preview())
}

/// Installa il driver PawnIO incorporato in Lucine (Windows chiede il permesso di amministratore).
#[tauri::command(async)]
fn install_pawnio() -> Result<(), String> {
    drivers::pawnio::install_driver().inspect_err(|e| tracing::error!("install_pawnio: {e}"))
}

/// Riapre Lucine con i permessi di amministratore (servono per la RAM) e chiude questa copia.
#[tauri::command(async)]
fn relaunch_as_admin(app: tauri::AppHandle) -> Result<(), String> {
    if elevation::is_elevated() {
        return Err("Lucine ha già i permessi di amministratore".into());
    }
    elevation::spawn_elevated_copy().inspect_err(|e| tracing::error!("relaunch_as_admin: {e}"))?;
    tracing::info!("Copia con permessi di amministratore avviata: chiudo questa");
    app.exit(0);
    Ok(())
}

/// Stato dell'avvio automatico con Windows.
#[tauri::command(async)]
fn autostart_status() -> bool {
    autostart::is_enabled()
}

#[tauri::command(async)]
fn set_autostart(enabled: bool) -> Result<(), String> {
    autostart::set_enabled(enabled).inspect_err(|e| tracing::error!("set_autostart({enabled}): {e}"))
}

/// Apre la finestra principale. La finestra (e con lei il browser che disegna l'interfaccia, che
/// pesa molto) esiste solo mentre la usi: chiudendola viene distrutta, gli effetti continuano.
/// Da chiamare dal thread principale.
fn show_main_window(app: &tauri::AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        if let Err(e) = w.show().and_then(|()| w.unminimize()).and_then(|()| w.set_focus()) {
            tracing::warn!("Finestra non mostrata: {e}");
        }
        return;
    }
    tracing::info!("Apro la finestra");
    let built = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
        .title("Lucine")
        .inner_size(1000.0, 700.0)
        .min_inner_size(640.0, 480.0)
        // i file trascinati sulla finestra li gestisce la pagina (anteprima dello schermo)
        .disable_drag_drop_handler()
        .build();
    if let Err(e) = built {
        tracing::error!("Finestra non creata: {e}");
    }
}

/// Icona nella tray: tiene Lucine (e gli effetti) attiva anche con la finestra chiusa.
fn build_tray(app: &tauri::App) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Apri Lucine", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Esci (le luci tornano come prima)", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &quit])?;
    let mut tray = TrayIconBuilder::new()
        .tooltip("Lucine")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "open" => show_main_window(app),
            "quit" => {
                tracing::info!("Uscita richiesta dalla tray");
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                show_main_window(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    logging::init();

    let relaunched = std::env::args().any(|a| a == "--relaunched");
    if !elevation::acquire_single_instance(relaunched) {
        let asked = elevation::signal_existing_instance();
        tracing::info!("Lucine è già in esecuzione: {}", if asked { "chiedo a quella di aprire la finestra" } else { "questa copia si chiude" });
        std::thread::sleep(std::time::Duration::from_millis(300));
        std::process::exit(0);
    }

    let built = tauri::Builder::default()
        .setup(|app| {
            tracing::info!("Permessi di amministratore: {}", if elevation::is_elevated() { "sì" } else { "no (la RAM non sarà pilotabile)" });
            if let Err(e) = build_tray(app) {
                tracing::error!("Icona nella tray non creata: {e}");
            }
            engine::start(app.handle().clone());
            fans::start();
            lcd::start();

            // Un'altra copia di Lucine (per esempio dal collegamento) ci chiede di mostrare la finestra.
            let handle = app.handle().clone();
            elevation::listen_for_activation(move || {
                let h = handle.clone();
                if let Err(e) = handle.run_on_main_thread(move || show_main_window(&h)) {
                    tracing::warn!("Richiesta di apertura non eseguita: {e}");
                }
            });

            if std::env::args().any(|a| a == "--minimized") {
                tracing::info!("Avvio in background: nessuna finestra, solo l'icona nella tray");
            } else {
                show_main_window(app.handle());
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            scan_devices,
            engine_state,
            engine_set,
            fans_state,
            fans_set,
            fans_identify,
            startup_list,
            startup_set,
            presets_list,
            presets_save,
            presets_overwrite,
            presets_rename,
            presets_delete,
            presets_apply,
            lcd_state,
            lcd_set,
            lcd_preview,
            lcd_set_media,
            lcd_clear_media,
            lcd_restart,
            lcd_media_file,
            relaunch_as_admin,
            install_pawnio,
            autostart_status,
            set_autostart,
            logging::log_frontend,
            logging::read_log,
            logging::open_log_dir,
        ])
        .build(tauri::generate_context!());

    let app = match built {
        Ok(app) => app,
        Err(e) => {
            tracing::error!("Errore fatale di Tauri: {e}");
            // Dà il tempo al writer asincrono di scrivere l'ultima riga prima di uscire.
            std::thread::sleep(std::time::Duration::from_millis(300));
            std::process::exit(1);
        }
    };

    app.run(|_handle, event| match event {
        // Chiudere l'ultima finestra non chiude Lucine: gli effetti restano attivi (icona nella tray).
        tauri::RunEvent::ExitRequested { api, code, .. } if code.is_none() => {
            tracing::info!("Finestra chiusa: Lucine resta attiva nella tray");
            api.prevent_exit();
        }
        tauri::RunEvent::Exit => {
            // Rimette hardware e luci come prima di chiudere.
            engine::shutdown();
            lcd::shutdown();
            fans::shutdown();
        }
        _ => {}
    });
    tracing::info!("Lucine chiuso normalmente");
    std::thread::sleep(std::time::Duration::from_millis(150));
}
