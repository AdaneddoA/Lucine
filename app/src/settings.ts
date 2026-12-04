import { invoke } from "@tauri-apps/api/core";
import { byId, el } from "./dom";
import { reportToLog } from "./log";

/** Pagina delle impostazioni generali: per ora l'avvio insieme a Windows. */
export async function initSettings(): Promise<void> {
  const body = byId("settings-body");

  const row = el("label", "power setting-row");
  const text = el("span", "power-text");
  const hint = el("small", undefined, "Parte nascosta nella tray all'accensione e rimette gli effetti che avevi acceso.");
  text.append(el("strong", undefined, "Avvia Lucine con Windows"), hint);
  const toggle = el("input", "switch");
  toggle.type = "checkbox";
  toggle.setAttribute("role", "switch");
  row.append(text, toggle);

  const card = el("div", "card");
  card.append(row);

  const error = el("p", "alert");
  error.setAttribute("role", "alert");
  const admin = el("button", "btn", "Riavvia Lucine come amministratore");
  admin.type = "button";
  admin.hidden = true;
  admin.addEventListener("click", () => {
    invoke("relaunch_as_admin").catch((e) => {
      reportToLog("error", `relaunch_as_admin fallito: ${String(e)}`);
      error.textContent = `Riavvio non riuscito: ${String(e)}`;
    });
  });

  const note = el(
    "p",
    "muted small",
    "Per partire da sola con i permessi di amministratore (servono per la RAM) Lucine crea un'attività pianificata di Windows chiamata «Lucine». " +
      "Spegnendo l'interruttore l'attività viene rimossa. Chiudendo la finestra Lucine resta attiva nella tray; per fermarla davvero usa «Esci» dal menu dell'icona.",
  );

  body.append(card, error, admin, note);

  try {
    toggle.checked = await invoke<boolean>("autostart_status");
  } catch (e) {
    reportToLog("error", `autostart_status fallito: ${String(e)}`);
    error.textContent = `Stato dell'avvio automatico non leggibile: ${String(e)}`;
  }

  toggle.addEventListener("change", () => {
    const wanted = toggle.checked;
    error.textContent = "";
    admin.hidden = true;
    toggle.disabled = true;
    invoke("set_autostart", { enabled: wanted })
      .catch((e) => {
        toggle.checked = !wanted;
        const msg = String(e);
        error.textContent = msg;
        admin.hidden = !msg.includes("amministratore");
        reportToLog("error", `set_autostart(${wanted}) fallito: ${msg}`);
      })
      .finally(() => {
        toggle.disabled = false;
      });
  });
}
