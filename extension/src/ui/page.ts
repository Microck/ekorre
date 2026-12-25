/** The few helpers that both pages share. */

import { VIEW_PORT } from "../messages.ts";
import type { Command, Reply, View } from "../messages.ts";
import type { Situation } from "../route.ts";
import { isMasked } from "../shell.ts";

/** An element that the page's HTML must contain. */
export function find<T extends Element>(selector: string, type: new () => T): T {
  const element = document.querySelector(selector);
  // oxlint-disable-next-line @nkzw/no-instanceof -- the page and this script share one realm
  if (!(element instanceof type)) {
    throw new TypeError(`${selector} is missing from the page`);
  }
  return element;
}

type Properties<Tag extends keyof HTMLElementTagNameMap> = Partial<
  Omit<HTMLElementTagNameMap[Tag], "style">
>;

/** Text goes in as text, so a proxy list can never add markup. */
export function make<Tag extends keyof HTMLElementTagNameMap>(
  tag: Tag,
  properties: Properties<Tag> = {},
  ...children: Array<Node | string>
): HTMLElementTagNameMap[Tag] {
  const element = Object.assign(document.createElement(tag), properties);
  element.append(...children);
  return element;
}

/** One of `icons/ui`, in the colour of the text around it. `ui.css` has a class for each in use. */
export function icon(name: "alert" | "check" | "trash"): HTMLElement {
  return make("i", { className: `icon ${name}` });
}

/** Puts the mask on or off for every squirrel on the page, so that they always agree. */
export function showSquirrel(situation: Situation): void {
  const source = `icons/ekorre-${isMasked(situation) ? "on" : "off"}-small.svg`;
  for (const image of document.querySelectorAll<HTMLImageElement>("img.squirrel")) {
    image.src = source;
  }
}

export async function send(command: Command): Promise<Reply> {
  const reply: Reply = await chrome.runtime.sendMessage(command);
  return reply;
}

/** Calls `show` now and after every change. Connects again when the browser restarts the script. */
export function watchView(show: (view: View) => void): void {
  const port = chrome.runtime.connect({ name: VIEW_PORT });
  port.onMessage.addListener(show);
  port.onDisconnect.addListener(() => watchView(show));
}
