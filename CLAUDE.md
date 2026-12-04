# Lucine: istruzioni per Claude

App Windows 11 (Rust + Tauri 2, TypeScript + Vite senza framework) che sostituisce tutti i software dei produttori (MSI Center, iCUE, Razer Synapse, TRCC…) con driver propri: luci RGB, ventole, schermo LCD del dissipatore, preset, programmi in avvio. Il progetto sta nella cartella `app/`; il README spiega struttura e comandi.

## Come lavorare con l'utente

- Parla **italiano**, informale. Risposte e testi dell'interfaccia **brevi**. Prima di un lavoro lungo dì in una riga cosa stai facendo: odia il silenzio.
- **Niente calibrazioni, prove a occhio o test manuali** da fargli fare: ricava i numeri da fonti o dai log.
- **Non fare cose non richieste** (avviare l'app, chiudere programmi, cancellare, installare). Chiedi prima di azioni distruttive o che toccano software dei produttori.
- Quando finisci di modificare: `cargo clippy --all-targets`, `cargo test --lib`, `npx tsc --noEmit`, poi riassumi cosa è cambiato e cosa NON hai verificato.
- Quando qualcosa non va, **leggi prima il log**: `%LOCALAPPDATA%\Lucine\logs\lucine.AAAA-MM-GG.log` (orari in UTC). Ogni errore deve finire nel log (`tracing`, o `reportToLog` dal frontend).

## Regole di progetto

- **Standalone**: tutto dentro l'exe (driver PawnIO, moduli, installer con hash controllato). Nessuna dipendenza da installare a mano.
- **Leggera**: all'avvio di Windows girano solo il motore e l'icona nella tray (~26 MB). La finestra (WebView2) esiste solo quando l'utente la apre e viene distrutta chiudendola. Ogni funzione di fondo va nel motore Rust, mai nella UI.
- **Sicurezza hardware**: si scrive solo a dispositivi riconosciuti; modello sconosciuto = non si tocca. Alla chiusura tutto torna come prima (luci, ventole, luminosità mouse). Ventole: pompa mai sotto 50%, ventole mai sotto 20%, da 90 °C tutto al massimo.
- **Build finale solo se l'utente dice che è pronta.** Nel frattempo `npm run tauri dev` come amministratore. Exe finale: `npx tauri build --no-bundle` dalla cartella `app`, risultato in `app/src-tauri/target/release/app.exe` (da rinominare `Lucine.exe`); l'utente lo tiene in `C:\Lucine\` e lo pubblica come Release su GitHub (non committare l'exe).
- Il manifest «requireAdministrator» si applica solo al profilo release (vedi `build.rs`); l'avvio automatico con Windows (attività pianificata «Lucine») si crea solo nella versione release, da amministratore.
- Licenza: i protocolli vengono da OpenRGB (GPL-2.0-or-later) e il driver PawnIO è GPL con eccezione: il progetto resta privato o GPL.

## Trappole tecniche

- I sorgenti sono **UTF-8 con righe CRLF**. Se modifichi con Python: `open(p, encoding='utf-8', newline='')`, converti CRLF→LF per cercare, rimetti CRLF, e `assert old in s` prima di ogni sostituzione. Meglio lo strumento Edit.
- Ordine dei lock nel motore: impostazioni → errori.
- Rust edition 2024 (let-chains, `c""`, `const { assert!() }`).
- Lo schermo LCD (USB 87AD:70DB, PM 32 = 320×320 RGB565 big-endian) si blocca se l'app viene uccisa a metà di un'immagine: rimedio `pnputil /restart-device` (già automatico, e c'è il pulsante «Riavvia schermo»). Chiudere Lucine dalla tray per non incontrarlo.
- Se Lucine viene uccisa a forza, le ventole restano all'ultima velocità e la scheda MSI in modalità diretta (si ripristina da `msi-original-config.bin`).
- Un solo `app.exe` alla volta (mutex); la seconda copia chiede alla prima di aprire la finestra.
- Il sensore «PCIe x1» del chip ventole legge un valore fisso (~80 °C) ed è inattendibile.
- Nel frontend i messaggi d'errore delle azioni non vanno scritti direttamente nel box d'errore se c'è un aggiornamento periodico: verrebbero cancellati (vedi `notice` in `lcd-page.ts` e `fans-page.ts`).

## Hardware dell'utente

- Scheda madre MSI B650 Gaming Plus WiFi (MS-7E26): Mystic Light USB HID 0DB0:0076, chip ventole Nuvoton NCT6687D (via PawnIO, `LpcIO.bin`). Header JRAINBOW1/2 con strisce da 100 LED configurate (stima 70 + 24 pilotati).
- RAM Corsair Vengeance RGB DDR5 (2 moduli, 10 LED, SMBus via PawnIO). Il lampo bianco ogni ~5 s era causato dai servizi Mystic Light/Corsair, ora disinstallati.
- Tastiera Sinowealth 258A:010C, modello 0xCC (AL71) **non verificato** (avviso nel log a ogni avvio).
- Mouse Razer DeathAdder Essential 1532:0098: solo luminosità (comando 0x0F/0x04, LED 0x04, scala 0-255).
- Schermo LCD Thermalright (AIO Frozen Warframe PRO 360), RTX 5070 Ti (nessuna luce; temperatura e carico via NVML).
- Ventole: CPU_FAN = pompa dell'AIO; SYS_FAN1 = 3 ventole radiatore + 1 dietro; SYS_FAN3 = 3 davanti; gli altri connettori sono vuoti.

## Idee non ancora fatte

DPI/polling del mouse, monitoraggio tipo HWiNFO, controllo RTX, SMART dei dischi, profili di alimentazione, audio, DDC/CI dei monitor.
