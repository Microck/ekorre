# Which traffic can Ekorre route?

The desktop can start a new browser instance for each country while leaving the device disconnected. Each launch owns a separate temporary profile and a country lease. Extra tabs and windows in that instance share its route. To change countries, launch again from Ekorre. Existing windows keep their original settings.

Two requests illustrate why the direction matters. [One Brave user](https://www.reddit.com/comments/1nje94b/) wanted to separate profiles. [Another user](https://www.reddit.com/comments/14ajopn/) wanted to include only selected apps. These examples describe use cases. They give no estimate of demand.

## Where the system can enforce a route

| Target | What the platform identifies | Consequence |
| --- | --- | --- |
| Existing Windows window | [GetWindowThreadProcessId](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-getwindowthreadprocessid) gives the creator of the window. [WFP redirection](https://learn.microsoft.com/en-us/windows-hardware/drivers/network/using-bind-or-connect-redirection) sees socket operations. | Windows can share a network process. Matching its executable would also capture unrelated windows. A Windows 10 app policy would require a separately deployed callout driver, loop prevention, DNS and UDP handling and tests for packaged apps such as [these Mullvad reports](https://github.com/mullvad/mullvadvpn-app/issues/2822). |
| macOS app | An [App Proxy Provider](https://developer.apple.com/documentation/networkextension/app-proxy-provider) receives TCP and UDP flows under Network Extension rules. | Requires entitlements and deployment policy. The flow may serve several windows. |
| Linux process tree | [Network namespaces](https://man7.org/linux/man-pages/man8/ip-netns.8.html) isolate the network stack, including loopback. | A namespace needs its own route to the proxy, DNS policy and privileges. An app handing off to an existing instance escapes the launch context. |
| Cooperative app | The child inherits proxy environment variables. [curl documents bypass rules](https://curl.se/libcurl/c/CURLOPT_NOPROXY.html). | Clear inherited bypass lists for this launch only. An app can ignore variables, load its own settings or reuse a running process. Raw sockets can go direct. |
| Browser instance | Chromium separates [user data directories](https://chromium.googlesource.com/chromium/src/+/22fb19cd6e7b239131159b9ef118da0fe427511d/docs/user_data_dir.md). Firefox accepts [a profile and no-remote](https://source.firefox.dev/docs/browser/CommandLineParameters.html). | A new instance gives the user a predictable boundary for browser proxy settings. |

## Browser and app contract

[Chromium SOCKS5](https://chromium.googlesource.com/chromium/src/+/main/net/docs/proxy.md) resolves web destinations through the proxy and supports TCP only. It cannot supply SOCKS credentials. [Edge](https://learn.microsoft.com/en-us/deployedge/edge-learnmore-cmdline-options-proxy-settings) also supports a fixed proxy. Supply one SOCKS endpoint without a direct fallback. Disable QUIC and request the [WebRTC policy](https://developer.chrome.com/docs/extensions/reference/api/privacy) that disables non-proxied UDP. Firefox uses remote SOCKS DNS and disables WebRTC. Policies, browser updates, local exceptions, background requests and external protocol handlers can defeat these preferences. Use whole-device tunnel mode when direct traffic must be blocked.

A desktop-only listener on a random IPv4 loopback port accepts unauthenticated SOCKS5 CONNECT for each browser. **Other local users and programs can use that port while open.** Use this on a trusted machine. The desktop authenticates to the existing daemon lease. The daemon keeps the upstream password. Selected apps receive only the temporary local login in their environment, which children can inherit. The desktop launches executables as its own user, without a shell. Only select trusted executables.

The launcher follows the original process. Close it before quitting Ekorre. Normal exit releases the lease and deletes the temporary profile. Forced exit can leave profile files behind. If the daemon ends the lease, the old route stops working. Restart from Ekorre. Device-wide rules still apply if enabled later.

## How to verify

1. Leave the device disconnected. Use two local proxy fixtures with distinct responses. Launch the same browser twice with different countries and check both responses and the proxy logs. Check a regular unproxied client still connects directly.
2. Close one instance. Its listener should disappear while the other instance still loads pages. Revoke the second lease. A new web request must fail without reaching the destination directly.
3. Launch a proxy-aware client. Check the proxy receives its request, then test a client that ignores environment variables to confirm the limit. Check spawn failure releases its lease.
4. Repeat on each supported OS with the packaged browser. Check system DNS and WebRTC separately before making any claim about leaks.

## Local evidence

On Linux, two concurrent headless Chromium 159 instances fetched the same site.test URL through distinct authenticated loopback fixtures. Each rendered its own fixture label (Israel and Japan). A curl child reached a third HTTP fixture with its temporary local login. Neither Chromium profile remained after exit. These labels exercise route selection, not real exit geolocation. The checks did not cover Windows, macOS, Firefox, enterprise policies or packet-level leak detection.
