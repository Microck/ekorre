# Packaging the service

`ekorred` is the only Ekorre binary that runs with elevated privileges. These service files start it on each platform.

| OS | Files | Install path | Status |
|---|---|---|---|
| Linux | `linux/ekorred.service`, `linux/ekorre-boot-block.service`, `linux/package.sh` | `/usr/lib/systemd/system/` | Verified in rootless network namespaces (`scripts/test-netns.sh`) and Debian 12 PID 1 `systemd` containers (`.deb` install, unit verify, boot-block across reboot, `nft` flush recovery, `SIGKILL` restart, and `reset-network`) |
| macOS | `macos/com.ekorre.daemon.plist`, `macos/service.sh`, `macos/bundle.sh` | `/Library/LaunchDaemons/` | Verified live on a macOS 27.2.1 ARM64 VM (`Ekorre.app` + `.dmg`, setup, update, repair and removal from the app, `launchctl bootstrap`, `KeepAlive` respawn, `event=Woke` on pause/resume, live GUI/menu bar tray, `ekorre-nmh` relay, `pf`/`utun`/`SCDynamicStore`/Keychain, `bootout`, and `reset-network`) |
| Windows | `windows/install-service.ps1`, `windows/installer.nsi` | Beside `ekorred.exe` | Verified live on a Windows 11 Pro 26H2 ARM64 VM (`install-service.ps1`, ACL hardening, `Ekorre` service, WFP boot-block across a real power-cycle reboot, COM/WMI Hyper-V policy guard, Wintun, WinINET, DPAPI, live GUI/tray, Microsoft Edge paired extension, and `-Uninstall`) |

## Linux

Install `ekorred` to `/usr/bin/ekorred` and the GeoIP database to `/usr/share/ekorre/dbip-country-lite.mmdb`. Packages must depend on `nftables` because `ekorred` invokes `nft`. System-proxy mode also uses `gsettings` or `kwriteconfig6` when present.

After installing:

```sh
systemctl enable --now ekorre-boot-block.service ekorred.service
ekorred authorize alice
```

Before uninstalling:

```sh
systemctl disable --now ekorred.service ekorre-boot-block.service
ekorred reset-network
```

Do not skip `reset-network`. Stopping the daemon intentionally leaves firewall blocking active.

When `nftables.service` reloads, it flushes all tables, including Ekorre's. `ekorred` detects the missing table, reloads its rules, and re-verifies the exit IP while keeping tunnel routes intact.

## macOS

Ekorre.app sets up its own service: the user clicks **Set up Ekorre** and enters an administrator's password. `macos/service.sh` does the work as root, and also updates, repairs and removes the service. The app carries that script inside `ekorre-ui`, so it is not a separate file in the bundle. `crates/ekorre-ui/src/setup.rs` runs it.

The script takes only the app that is on screen. It copies the app to a folder that only root can write to, then compares the code signature with that of the running program. Release builds and ad-hoc builds follow the same rule, so a change to `bundle.sh` must keep `Ekorre.app` sealed (`codesign --verify --deep --strict`) and free of symbolic links.

For the `.tar.gz`, install `ekorred` and the GeoIP database in `/Library/Application Support/Ekorre/bin`. Both the plist and the binary must be owned by `root:wheel`, or `launchd` will refuse to load them.

```sh
launchctl bootstrap system /Library/LaunchDaemons/com.ekorre.daemon.plist
"/Library/Application Support/Ekorre/bin/ekorred" authorize alice
```

Before uninstalling, use **Settings**, **Background service**, **Remove service**. Without the app, run `launchctl bootout system/com.ekorre.daemon`, then `ekorred reset-network`.

macOS offers no traffic protection before `ekorred` starts after boot.

## Windows

Place `ekorred.exe`, the signed `wintun.dll`, and the GeoIP database in the same folder. In an elevated PowerShell prompt:

```powershell
.\install-service.ps1
.\install-service.ps1 -Uninstall
```

`installer.nsi` runs the same script and stops with a message if it fails. The release workflow installs, updates and uninstalls with the real `Setup.exe` before it uploads it.

`Setup.exe /S /UPDATE` is how the service updates itself. It keeps the running window and the authorized users, and restores the previous files if the new service does not start.

Newly authorized users take effect after restarting the service (on Linux and macOS, they take effect immediately).

If `%ProgramData%\Ekorre` already exists, the installer takes ownership and locks its ACL to `SYSTEM` and `Administrators` in a single `Set-Acl` call. Existing config survives reinstalls while the allowed-user list resets to `-UserSid`. If a non-admin account created the folder, the installer wipes all files inside it; it also deletes any individual file not owned by `SYSTEM` or `Administrators`.

## Crash and reboot recovery

If Ekorre's firewall rules are still loaded when `ekorred` starts (after a crash or with `ekorre-boot-block.service` enabled at boot), the daemon automatically reconnects to the last active country.

## Updates inside the app

An installed copy updates itself when it came from the `.deb`, `Setup.exe` or `Ekorre.app`. It takes only a release whose `SHA256SUMS.txt.minisig` matches `update.pub`. The release workflow signs with the repository secret `MINISIGN_SECRET_KEY` and fails without it. A new key pair locks every installed copy out of later releases, so keep a backup of the private key. `docs/ARCHITECTURE.md`, section 9, has the details.

## Required package credits

Every distributed package must display "IP Geolocation by DB-IP" linking to https://db-ip.com, and ship `assets/fonts/schibsted-grotesk-OFL.txt` and `assets/fonts/commit-mono-OFL.txt` alongside the bundled fonts, and `assets/flags/country-flag-icons-MIT.txt` for the flags.
