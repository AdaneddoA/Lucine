import { el } from "./dom";
import { type IconName, icon } from "./icons";

export type Badge = "none" | "live" | "soon";

export interface NavItem {
  id: string;
  label: string;
  icon: IconName;
  badge: Badge;
}

/** Barra laterale con le icone, una sotto l'altra. I gruppi "top" e "bottom" stanno agli estremi. */
export class Sidebar {
  private readonly buttons = new Map<string, HTMLButtonElement>();

  constructor(
    root: HTMLElement,
    top: NavItem[],
    bottom: NavItem[],
    private readonly onSelect: (id: string) => void,
  ) {
    const logo = el("div", "logo");
    const img = el("img");
    img.src = "/logo.png";
    img.alt = "";
    logo.append(img);
    logo.title = "Lucine";

    const topGroup = el("div", "nav-group");
    topGroup.append(...top.map((i) => this.build(i)));
    const bottomGroup = el("div", "nav-group");
    bottomGroup.append(...bottom.map((i) => this.build(i)));

    root.append(logo, topGroup, el("div", "nav-spacer"), bottomGroup);
  }

  private build(item: NavItem): HTMLButtonElement {
    const b = el("button", "nav-item");
    b.type = "button";
    b.dataset.label = item.label;
    b.dataset.badge = item.badge;
    b.setAttribute("aria-label", item.label);
    b.append(icon(item.icon), el("span", "dot"));
    b.addEventListener("click", () => this.onSelect(item.id));
    this.buttons.set(item.id, b);
    return b;
  }

  setActive(id: string): void {
    for (const [key, b] of this.buttons) {
      if (key === id) b.setAttribute("aria-current", "page");
      else b.removeAttribute("aria-current");
    }
  }

  setBadge(id: string, badge: Badge): void {
    const b = this.buttons.get(id);
    if (b) b.dataset.badge = badge;
  }
}
