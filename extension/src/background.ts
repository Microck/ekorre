/**
 * Connects the browser's events to the controller. Every listener is added before the first
 * `await`, because a browser that wakes the script for an event delivers it only to those.
 */

import type { Answer } from "./auth.ts";
import { Controller } from "./controller.ts";
import { VIEW_PORT } from "./messages.ts";
import type { Command, Reply, View } from "./messages.ts";
import { Pairing } from "./native/pairing.ts";
import { HOST_NAME } from "./native/protocol.ts";
import type { Platform } from "./platform/platform.ts";
import { browserShell } from "./shell.ts";

const EVERYTHING = { urls: ["<all_urls>"] };

export function startBackground(
  makePlatform: (ready: () => Promise<void>) => Platform,
): Controller {
  const pages = new Set<chrome.runtime.Port>();
  const deliver = (page: chrome.runtime.Port, view: View): void => {
    try {
      page.postMessage(view);
    } catch {
      pages.delete(page);
    }
  };
  const publish = (view: View): void => {
    for (const page of Array.from(pages)) {
      deliver(page, view);
    }
  };
  const pairing = new Pairing({
    connect: () => chrome.runtime.connectNative(HOST_NAME),
    lastError: () => chrome.runtime.lastError?.message,
    onChange: () => void controller.refresh(),
  });
  const platform = makePlatform(() => controller.ready);
  const controller: Controller = new Controller(platform, pairing, browserShell(publish));

  chrome.runtime.onStartup.addListener(() => void controller.browserStarted());

  chrome.runtime.onConnect.addListener((page) => {
    if (page.name !== VIEW_PORT) {
      return;
    }
    pages.add(page);
    page.onDisconnect.addListener(() => {
      pages.delete(page);
      void controller.setPageOpen(pages.size > 0);
    });
    if (controller.view) {
      deliver(page, controller.view);
    }
    void controller.setPageOpen(true);
  });

  chrome.runtime.onMessage.addListener((command: Command, _sender, reply: (r: Reply) => void) => {
    controller.run(command).then(reply, () => {
      reply({ type: "failed", message: "The browser could not save this. Nothing was changed." });
    });
    // The reply comes later.
    return true;
  });

  // Blocked requests are also the sign that the user wants to go somewhere now.
  chrome.webRequest.onErrorOccurred.addListener(() => pairing.retryNow(), {
    ...EVERYTHING,
    types: ["main_frame"],
  });
  return controller;
}

/** An `Answer` in the form of the `webRequest` API. */
export function blockingResponse(answer: Answer): chrome.webRequest.BlockingResponse {
  switch (answer.kind) {
    case "ignore":
      return {};
    case "login":
      return { authCredentials: answer.credentials };
    case "cancel":
      return { cancel: true };
  }
}
