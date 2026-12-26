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

[Chromium SOCKS5](https://chromium.googlesource.com/chromium/src/+/main/net/docs/proxy.md) resolves web destinations through the proxy and supports TCP only. It cannot supply SOCKS credentials. [Edge](https://learn.microsoft.com/en-us/deployedge/edge-learnmore-cmdline-options-proxy-settings) also supports a fixed proxy. Supply one SOCKS endpoint without a direct fallback. Disable QUIC. For Chrome, Chromium and Edge, set `--webrtc-ip-handling-policy=disable_non_proxied_udp` before the first navigation. Chromium 159 [defines the switch](https://chromium.googlesource.com/chromium/src/+/159.0.8154.107/chrome/common/chrome_switches.h#814) and [maps it to the profile preference](https://chromium.googlesource.com/chromium/src/+/159.0.8154.107/chrome/browser/prefs/chrome_command_line_pref_store.cc#56). [Blink disables UDP, STUN and UDP relay](https://chromium.googlesource.com/chromium/src/+/159.0.8154.107/third_party/blink/renderer/platform/p2p/port_allocator.cc#42) under this policy. Calls that require direct UDP may fail. Firefox uses remote SOCKS DNS and disables WebRTC. Policies, browser updates, local exceptions, background requests and external protocol handlers can defeat these preferences. Use whole-device tunnel mode when direct traffic must be blocked.

A desktop-only listener on a random IPv4 loopback port accepts unauthenticated SOCKS5 CONNECT for each browser. **Other local users and programs can use that port while open.** Use this on a trusted machine. The desktop authenticates to the existing daemon lease. The daemon keeps the upstream password. Selected apps receive only the temporary local login in their environment, which children can inherit. The desktop launches executables as its own user, without a shell. Only select trusted executables.

The launcher follows the original process. Close it before quitting Ekorre. Normal exit releases the lease and deletes the temporary profile. Forced exit can leave profile files behind. If the daemon ends the lease, the old route stops working. Restart from Ekorre. Device-wide rules still apply if enabled later.

## How to verify

1. Leave the device disconnected. Use two local proxy fixtures with distinct responses. Launch the same browser twice with different countries and check both responses and the proxy logs. Check a regular unproxied client still connects directly.
2. Close one instance. Its listener should disappear while the other instance still loads pages. Revoke the second lease. A new web request must fail without reaching the destination directly.
3. Launch a proxy-aware client. Check the proxy receives its request, then test a client that ignores environment variables to confirm the limit. Check spawn failure releases its lease.
4. Repeat on each supported OS with the packaged browser. Check system DNS and WebRTC separately. Use fresh hostnames and compare the isolated profiles to a direct browser. Gather WebRTC candidates with numeric STUN addresses to exercise UDP independently of DNS. Inspect both candidate events and the local session description. Capture outgoing STUN packets for the exact test address and port. Compare these with UDP sends in each browser’s network log so unrelated traffic on the host does not skew the result. Reject direct UDP or a disclosed host address even if the website reports the correct country. The direct control must produce a public candidate or the test is inconclusive. The daemon still resolves the proxy gateway locally.

## Local evidence

On Linux, two concurrent headless Chromium 159 instances fetched the same site.test URL through distinct authenticated loopback fixtures. Each rendered its own fixture label (Israel and Japan). A curl child reached a third HTTP fixture with its temporary local login. Neither Chromium profile remained after exit. These labels exercise route selection, not real exit geolocation.

On Linux with live Decodo residential proxies, Cloudflare reported Israel and Japan in separate windows and Spain in the direct control. Chromium 159 exposed the direct public address in both isolated windows with the old `--force-webrtc-ip-handling-policy` switch. With the corrected switch, Google and Cloudflare STUN tests each produced a public candidate in the control. Neither isolated window produced an ICE candidate, sent a STUN binding request or issued a local DNS query for the fresh test names. Chromium’s network logs recorded a UDP send to each test server in the corresponding direct control and zero UDP sends in either isolated browser. Revoking the Israeli lease caused the next navigation to fail while Japan kept working.

Firefox 162 exposed `RTCPeerConnection` in the direct control and disabled it in both isolated windows. The packet capture covered Chromium only. Windows, macOS, branded Chrome and Edge, enterprise policies and native IPv6 remain unverified.

## Separate windows

Open Settings → Separate windows. The map uses its own country selection. Choosing a browser only selects it. Open starts the process. While routes exist, the home map also shows a shortcut to them. Closing the last process removes the shortcut. If a country disappears, choose again. A new launch must never silently switch to a different country.

The app lists running routes separately so their names and count cannot displace the launcher. Each route follows the process that Ekorre started. An existing window retains its connection, even if its app is used to choose a new launch.

Under Other app, Windows and Linux X11 with `xdotool` can identify a program by clicking a window. Esc cancels the selection. On other desktops, choose the executable directly. The picker can identify a helper process, and X11 apps can report a different process ID. Check the full path before opening an app. Recognized browsers use Ekorre's installed browser list and start signed out.
