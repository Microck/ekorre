/**
 * The Firefox APIs that Chromium's types do not have. Blocking listeners may return a promise.
 *
 * This file must not import at the top. That would make it a module, and then the `browser` of
 * `@types/chrome`, which lacks these APIs, would win.
 */
// oxlint-disable typescript/consistent-type-imports

interface FirefoxHeader {
  readonly name: string;
  readonly value?: string;
}

interface FirefoxFilter {
  readonly urls: ReadonlyArray<string>;
}

interface FirefoxBlockingEvent<Details, Answer, ExtraInfo> {
  addListener(
    listener: (details: Details) => Promise<Answer>,
    filter: FirefoxFilter,
    extraInfo: ExtraInfo,
  ): void;
}

declare const browser: {
  readonly proxy: {
    readonly onRequest: {
      addListener(
        listener: (details: {
          readonly url: string;
        }) => Promise<import("./firefox.ts").ProxyAnswer>,
        filter: FirefoxFilter,
      ): void;
    };
  };
  readonly webRequest: {
    readonly onAuthRequired: FirefoxBlockingEvent<
      import("../auth.ts").Challenge,
      chrome.webRequest.BlockingResponse,
      readonly ["blocking"]
    >;
    readonly onBeforeSendHeaders: FirefoxBlockingEvent<
      {
        readonly proxyInfo: import("./firefox.ts").RequestProxy | null;
        readonly requestHeaders: ReadonlyArray<FirefoxHeader>;
      },
      { readonly requestHeaders?: ReadonlyArray<FirefoxHeader> },
      readonly ["blocking", "requestHeaders"]
    >;
  };
};
