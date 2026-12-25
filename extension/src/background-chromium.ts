import { blockingResponse, startBackground } from "./background.ts";
import { ChromiumPlatform } from "./platform/chromium.ts";

const controller = startBackground(() => new ChromiumPlatform());

chrome.webRequest.onAuthRequired.addListener(
  (details, respond) => {
    controller.answerChallenge(details).then(
      (answer) => respond?.(blockingResponse(answer)),
      () => respond?.({ cancel: true }),
    );
    return undefined;
  },
  { urls: ["<all_urls>"] },
  ["asyncBlocking"],
);

chrome.proxy.settings.onChange.addListener(({ levelOfControl }) => {
  // Ekorre's own changes arrive here too, and they need no second look.
  if (levelOfControl !== "controlled_by_this_extension") {
    void controller.refresh();
  }
});
