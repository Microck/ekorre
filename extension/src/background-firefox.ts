import { blockingResponse, startBackground } from "./background.ts";
import { FirefoxPlatform } from "./platform/firefox.ts";

const controller = startBackground((ready) => new FirefoxPlatform(ready));

browser.webRequest.onAuthRequired.addListener(
  async (details) => {
    try {
      return blockingResponse(await controller.answerChallenge(details));
    } catch {
      return { cancel: true };
    }
  },
  { urls: ["<all_urls>"] },
  ["blocking"],
);

chrome.permissions.onRemoved.addListener(() => void controller.refresh());
chrome.permissions.onAdded.addListener(() => void controller.refresh());
