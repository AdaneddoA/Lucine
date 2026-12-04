import { invoke } from "@tauri-apps/api/core";
import { el } from "./dom";
import { icon } from "./icons";
import { reportToLog } from "./log";
import type { StartupEntry, StartupKind } from "./types";

const KIND_LABEL: Record<StartupKind, string> = {
  run_user: "Utente",
  run_system: "Tutti gli utenti",
  folder_user: "Cartella Avvio",
  folder_system: "Cartella Avvio (tutti)",
  task: "Attività pianificata",
};

/** I programmi che partono con Windows, con un interruttore ciascuno (non si cancella niente). */
export class StartupPage {
  readonly root = el("section", "page");

  private entries: StartupEntry[] = [];
  private loaded = false;
  private loading = false;
  private shown = false;
  private lastLoad = 0;
  private readonly summary = el("p", "sub", "Cerco i programmi in avvio…");
  private readonly msgEl = el("p", "preset-msg");
  private readonly listEl = el("div", "startup-list");
  private readonly refreshBtn = el("button", "btn ghost", "Aggiorna");

  constructor() {
    this.root.hidden = true;
    const head = el("header", "page-head");
    const badge = el("div", "page-icon");
    badge.append(icon("power", 26));
    const titles = el("div", "page-titles");
    titles.append(el("h1", undefined, "Avvio"), this.summary);
    this.refreshBtn.type = "button";
    this.refreshBtn.addEventListener("click", () => void this.load());
    head.append(badge, titles, this.refreshBtn);
    this.msgEl.hidden = true;
    const note = el("p", "muted small", "Spegnere una voce non cancella niente: si può riaccendere in qualsiasi momento (stesso interruttore di Gestione attività).");
    this.root.append(head, note, this.msgEl, this.listEl);

    // La finestra si riapre dalla tray (o si torna sull'app): se questa pagina è quella aperta, si rilegge l'elenco.
    const reopened = (): void => {
      if (this.shown && !document.hidden && Date.now() - this.lastLoad > 2000) void this.load();
    };
    document.addEventListener("visibilitychange", reopened);
    window.addEventListener("focus", reopened);
  }

  setVisible(visible: boolean): void {
    this.shown = visible;
    if (visible) void this.load();
  }

  private say(text: string): void {
    this.msgEl.hidden = text === "";
    this.msgEl.textContent = text;
    this.msgEl.classList.add("bad");
  }

  private async load(): Promise<void> {
    if (this.loading) return;
    this.loading = true;
    this.lastLoad = Date.now();
    this.refreshBtn.disabled = true;
    if (!this.loaded) this.summary.textContent = "Cerco i programmi in avvio…";
    try {
      this.entries = await invoke<StartupEntry[]>("startup_list");
      this.loaded = true;
      this.say("");
      this.render();
    } catch (e) {
      reportToLog("error", `startup_list fallito: ${String(e)}`);
      this.say(`Elenco non letto: ${String(e)}`);
    } finally {
      this.loading = false;
      this.refreshBtn.disabled = false;
    }
  }

  private updateSummary(): void {
    const on = this.entries.filter((e) => e.enabled).length;
    this.summary.textContent = `${on} attivi su ${this.entries.length}. Partono con Windows.`;
  }

  private render(): void {
    this.updateSummary();
    this.listEl.replaceChildren();
    if (this.entries.length === 0) {
      this.listEl.append(el("p", "muted", "Nessun programma in avvio."));
      return;
    }
    for (const entry of this.entries) this.listEl.append(this.buildRow(entry));
  }

  private buildRow(entry: StartupEntry): HTMLElement {
    const row = el("label", "card startup-row");
    row.classList.toggle("is-off", !entry.enabled);

    const text = el("span", "startup-text");
    const title = el("span", "startup-title");
    title.append(el("strong", undefined, entry.name), el("span", "tag", KIND_LABEL[entry.kind]));
    const detail = entry.original !== entry.name ? `${entry.original} · ${entry.command}` : entry.command;
    const cmd = el("small", "startup-cmd", detail);
    cmd.title = detail;
    text.append(title, cmd);
    if (entry.locked) text.append(el("small", "startup-locked", entry.locked));

    const toggle = el("input", "switch");
    toggle.type = "checkbox";
    toggle.setAttribute("role", "switch");
    toggle.setAttribute("aria-label", `Avvio di ${entry.name}`);
    toggle.checked = entry.enabled;
    toggle.disabled = entry.locked !== null;
    toggle.addEventListener("change", () => void this.toggle(entry, toggle, row));
    row.append(text, toggle);
    return row;
  }

  private async toggle(entry: StartupEntry, input: HTMLInputElement, row: HTMLElement): Promise<void> {
    const wanted = input.checked;
    input.disabled = true;
    this.say("");
    try {
      const next = await invoke<StartupEntry>("startup_set", { id: entry.id, enabled: wanted });
      entry.enabled = next.enabled;
      input.checked = next.enabled;
      row.classList.toggle("is-off", !next.enabled);
      this.updateSummary();
    } catch (e) {
      input.checked = !wanted;
      reportToLog("error", `startup_set(${entry.original}) fallito: ${String(e)}`);
      this.say(`${entry.name}: ${String(e)}`);
    } finally {
      input.disabled = false;
    }
  }
}
