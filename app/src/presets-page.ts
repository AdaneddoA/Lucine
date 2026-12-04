import { invoke } from "@tauri-apps/api/core";
import { el } from "./dom";
import { icon } from "./icons";
import { reportToLog } from "./log";
import type { DeviceState, EffectInfo, EngineState, Look, Preset, PresetApplied, PresetList, Rgb } from "./types";

const css = (c: Rgb): string => `rgb(${c[0]}, ${c[1]}, ${c[2]})`;
const CONFIRM_MS = 3000;

/** La pagina dei preset: si salva l'aspetto attuale dei componenti e lo si riapplica con un clic. */
export class PresetsPage {
  readonly root = el("section", "page");

  private list: PresetList = { presets: [], active: null };
  private readonly listEl = el("div", "preset-list");
  private readonly msgEl = el("p", "preset-msg");
  private readonly saveBtn = el("button", "btn", "Salva preset");
  private loaded = false;
  private busy = false;

  constructor(
    private engine: EngineState,
    /** Dopo "Usa": le pagine dei componenti devono mostrare i nuovi valori. */
    private readonly onApplied: (engine: EngineState) => void,
  ) {
    this.root.hidden = true;
    const head = el("header", "page-head");
    const badge = el("div", "page-icon");
    badge.append(icon("preset", 26));
    const titles = el("div", "page-titles");
    titles.append(el("h1", undefined, "Preset"), el("p", "sub", "Salva l'aspetto di scheda madre, RAM, tastiera e mouse e riapplicalo con un clic"));
    this.saveBtn.addEventListener("click", () => void this.run(() => invoke<PresetList>("presets_save", { name: "" }), "Salvataggio"));
    head.append(badge, titles, this.saveBtn);

    this.msgEl.hidden = true;
    this.root.append(head, this.msgEl, this.listEl);
  }

  /** Alla comparsa si rilegge tutto: nel frattempo gli effetti possono essere cambiati ("attivo"). */
  setVisible(visible: boolean): void {
    if (visible) void this.refresh();
  }

  private async refresh(): Promise<void> {
    try {
      this.list = await invoke<PresetList>("presets_list");
      this.loaded = true;
      this.render();
    } catch (e) {
      reportToLog("error", `presets_list fallito: ${String(e)}`);
      this.say(`Preset non letti: ${String(e)}`, true);
    }
  }

  private say(text: string, bad = false): void {
    this.msgEl.hidden = text === "";
    this.msgEl.textContent = text;
    this.msgEl.classList.toggle("bad", bad);
  }

  /** Esegue un'operazione che restituisce l'elenco aggiornato. */
  private async run(op: () => Promise<PresetList>, what: string): Promise<void> {
    if (this.busy) return;
    this.busy = true;
    this.say("");
    try {
      this.list = await op();
      this.loaded = true;
      this.render();
    } catch (e) {
      reportToLog("error", `${what} preset fallito: ${String(e)}`);
      this.say(`${what} non riuscito: ${String(e)}`, true);
    } finally {
      this.busy = false;
    }
  }

  private async use(preset: Preset): Promise<void> {
    if (this.busy) return;
    this.busy = true;
    this.say("");
    try {
      const res = await invoke<PresetApplied>("presets_apply", { id: preset.id });
      this.engine = res.engine;
      this.list = res.list;
      this.onApplied(res.engine);
      this.render();
      if (res.skipped.length > 0) this.say(`Non applicato a: ${res.skipped.join("; ")}`, true);
    } catch (e) {
      reportToLog("error", `presets_apply fallito: ${String(e)}`);
      this.say(`Preset non applicato: ${String(e)}`, true);
    } finally {
      this.busy = false;
    }
  }

  private render(): void {
    this.listEl.replaceChildren();
    if (!this.loaded) return;
    if (this.list.presets.length === 0) {
      const card = el("div", "card empty");
      const mark = el("div", "empty-mark");
      mark.append(icon("preset", 28));
      card.append(
        mark,
        el("h2", undefined, "Nessun preset"),
        el("p", "muted", "Regola gli effetti nelle pagine dei componenti, poi torna qui e premi «Salva preset»."),
      );
      this.listEl.append(card);
      return;
    }
    for (const preset of this.list.presets) this.listEl.append(this.buildEntry(preset));
  }

  // --- una voce ---

  private buildEntry(preset: Preset): HTMLElement {
    const active = this.list.active === preset.id;
    const card = el("div", "card preset");
    card.classList.toggle("is-active", active);

    const top = el("div", "preset-top");
    const name = this.buildName(preset);
    top.append(name);
    if (active) top.append(el("span", "pill ready", "attivo"));

    const buttons = el("div", "btn-row preset-buttons");
    const useBtn = el("button", "btn", "Usa");
    useBtn.addEventListener("click", () => void this.use(preset));
    const overBtn = this.confirmButton("Sovrascrivi", "Conferma?", () =>
      this.run(() => invoke<PresetList>("presets_overwrite", { id: preset.id }), "Sovrascrittura"),
    );
    const delBtn = this.confirmButton("Elimina", "Conferma?", () => this.run(() => invoke<PresetList>("presets_delete", { id: preset.id }), "Eliminazione"));
    overBtn.title = "Rimpiazza questo preset con le impostazioni attuali";
    buttons.append(useBtn, overBtn, delBtn);
    top.append(buttons);

    card.append(top, this.buildSummary(preset));
    return card;
  }

  /** Nome modificabile con un clic; Invio conferma, Esc annulla. */
  private buildName(preset: Preset): HTMLElement {
    const wrap = el("div", "preset-name");
    const label = el("button", "preset-name-btn", preset.name);
    label.title = "Rinomina";
    label.addEventListener("click", () => {
      const input = el("input", "preset-name-input");
      input.type = "text";
      input.maxLength = 40;
      input.value = preset.name;
      let done = false;
      const finish = (save: boolean): void => {
        if (done) return;
        done = true;
        const next = input.value.trim();
        if (save && next !== "" && next !== preset.name) void this.run(() => invoke<PresetList>("presets_rename", { id: preset.id, name: next }), "Rinomina");
        else this.render();
      };
      input.addEventListener("keydown", (ev) => {
        if (ev.key === "Enter") finish(true);
        else if (ev.key === "Escape") finish(false);
      });
      input.addEventListener("blur", () => finish(true));
      label.replaceWith(input);
      input.focus();
      input.select();
    });
    wrap.append(label);
    return wrap;
  }

  /** Bottone che al primo clic chiede conferma (per ~3 s), al secondo esegue. */
  private confirmButton(text: string, confirmText: string, action: () => Promise<void>): HTMLButtonElement {
    const btn = el("button", "btn ghost", text);
    let timer: number | undefined;
    const reset = (): void => {
      if (timer !== undefined) window.clearTimeout(timer);
      timer = undefined;
      btn.textContent = text;
      btn.classList.remove("danger");
    };
    btn.addEventListener("click", () => {
      if (timer === undefined) {
        btn.textContent = confirmText;
        btn.classList.add("danger");
        timer = window.setTimeout(reset, CONFIRM_MS);
      } else {
        reset();
        void action();
      }
    });
    return btn;
  }

  // --- elenco degli effetti di un preset ---

  private buildSummary(preset: Preset): HTMLElement {
    const box = el("ul", "preset-looks");
    for (const device of this.engine.devices) {
      const look = preset.looks[device.id];
      if (!look) continue;
      const row = el("li", "preset-look");
      row.append(el("span", "preset-device", device.name));
      const what = el("span", "preset-what");
      this.describe(what, device, look);
      row.append(what);
      box.append(row);
    }
    if (!box.hasChildNodes()) box.append(el("li", "muted", "Vuoto"));
    return box;
  }

  private describe(into: HTMLElement, device: DeviceState, look: Look): void {
    if (device.brightness_only) {
      into.append(el("span", undefined, `Luminosità ${Math.round(look.params.brightness * 100)}%`));
      return;
    }
    if (device.sync_with && (look.sync || !device.sync_optional)) {
      into.append(el("span", "muted", "Segue la scheda madre"));
      return;
    }
    const fx: EffectInfo | undefined = this.engine.effects.find((e) => e.id === look.effect);
    into.append(el("span", fx ? undefined : "muted", fx ? fx.name : `${look.effect} (non più disponibile)`));
    if (!fx) return;
    const colors: Rgb[] = [];
    if (fx.uses_color_a) colors.push(look.params.color_a);
    if (fx.uses_color_b) colors.push(look.params.color_b);
    for (const c of colors) {
      const chip = el("span", "preset-chip");
      chip.style.background = css(c);
      into.append(chip);
    }
  }
}
