# Lucine

Un solo programma, leggero, per controllare luci, ventole, schermo e avvio del PC (Windows 11).
Non usa i software dei produttori: parla direttamente con l'hardware con driver propri.
Rust + Tauri 2 per il motore, TypeScript + Vite (senza framework) per l'interfaccia.

## Cosa fa

- **Luci RGB:** scheda madre MSI (Mystic Light), RAM Corsair (SMBus), tastiera Sinowealth, mouse Razer (solo luminosità). Effetti, colori e velocità, con anteprima dal vivo.
- **Preset:** salva l'aspetto di tutti i componenti e lo riapplica con un clic.
- **Schermo LCD** del dissipatore Thermalright (USB 87AD:70DB): temi (sistema, orologio, temperature, carico, anelli, più caldo) o una tua immagine/GIF, da spostare e ingrandire.
- **Ventole:** lettura e controllo con profili, tramite il chip NCT6687D (driver PawnIO incorporato).
- **Avvio:** elenco dei programmi che partono con Windows, con interruttore (non cancella niente).
- **Diagnostica e log** per capire cosa non va.

All'avvio di Windows parte solo il motore (icona nella tray): la finestra si apre su richiesta e, chiudendola, viene distrutta.

## Sviluppo

Servono Node.js, Rust e (per RAM e ventole) l'esecuzione come amministratore.

```powershell
npm install
npm run tauri dev      # sviluppo (come amministratore per RAM e ventole)
npm run tauri build    # eseguibile finale
```

Controlli di qualità:

```powershell
cd src-tauri
cargo test --lib
cargo clippy --all-targets
cd ..
npx tsc --noEmit
```

Gli esempi in `src-tauri/examples/` sono strumenti di prova per i singoli driver (ognuno parla con l'hardware vero: leggi il commento in cima prima di lanciarli).

## Dove stanno i dati

Tutto in `%LOCALAPPDATA%\Lucine\`:

| File | Contenuto |
| --- | --- |
| `settings.json` | effetti e colori dei componenti |
| `presets.json` | preset salvati |
| `fans.json` | profilo delle ventole |
| `lcd.json`, `lcd-media/` | impostazioni dello schermo e immagine caricata |
| `logs/` | log (7 giorni): **il primo posto dove guardare quando qualcosa non va** |

## Struttura

- `src-tauri/src/engine.rs`: motore degli effetti (~30 fps) e salvataggio delle impostazioni.
- `src-tauri/src/drivers/`: un driver per ogni dispositivo.
- `src-tauri/src/{fans,lcd,lcd_render,lcd_media,presets,startup}.rs`: ventole, schermo LCD, preset, avvio.
- `src/`: interfaccia (una classe per pagina, tutto il testo passa da `textContent`).
