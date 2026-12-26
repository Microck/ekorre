# Adds, updates or removes the Ekorre service on macOS. Runs as root.
#
# `ekorre-ui` carries this text inside its own program and hands it to macOS together with the
# password prompt (crates/ekorre-ui/src/setup.rs). There is no script file that another program could
# change before root runs it. Its arguments:
#
#   <install|authorize|remove> <path of Ekorre.app> <user ID> <cdhash of the running app>
#
# The app reads one line: "done", or "failed" and a plain sentence for the person who clicked.

set -u
umask 022
cd / || exit 1
PATH=/usr/bin:/bin:/usr/sbin:/sbin
export PATH

action=$1
app=$2
user=$3
cdhash=$4

label=com.ekorre.daemon
folder="/Library/Application Support/Ekorre"
bin="$folder/bin"
plist="/Library/LaunchDaemons/$label.plist"
stage=

fail() {
  printf 'failed %s\n' "$1"
  exit 1
}

# Whoever can write to a folder can replace what is in it, and root runs what is in these.
is_only_roots() {
  [ ! -L "$1" ] && [ -d "$1" ] && [ "$(stat -f %u "$1")" = 0 ] || return 1
  # Neither the group nor others may write.
  case "$(stat -f %Sp "$1")" in
    d????-??-?*) ;;
    *) return 1 ;;
  esac
  # An access list can allow what the mode forbids.
  ! ls -lde "$1" | grep -q ' allow '
}

check_folders() {
  for parent in /Library "/Library/Application Support" /Library/LaunchDaemons; do
    is_only_roots "$parent" ||
      fail "Other programs can change the folder $parent, so Ekorre cannot be set up safely. Restore its permissions, then try again."
  done
  # It also holds the saved proxies, so nobody but root may look inside.
  mkdir -m 700 "$folder" 2>/dev/null
  if [ -L "$folder" ] || [ ! -d "$folder" ] || [ "$(stat -f %u "$folder")" != 0 ]; then
    fail "Something else made $folder. Delete it, then try again."
  fi
  # The folder is closed first. What someone else put into it before that does not count: a planted
  # configuration could send all traffic through their proxy.
  { chmod -N "$folder" && chown root:wheel "$folder" && chmod 700 "$folder" &&
    find "$folder" -mindepth 1 ! -user root -prune -exec rm -rf {} +; } ||
    fail "The folder $folder could not be protected."
}

# Puts a copy of the app where only root can change it, and only then looks at its signature.
# Nothing of the app counts before that, because its owner can change it at any time.
take_app() {
  rm -rf "$folder"/setup.*
  stage=$(mktemp -d "$folder/setup.XXXXXX") || fail "Could not create a temporary setup folder. Check free disk space and try again."
  trap 'rm -rf "$stage"' EXIT
  copy="$stage/Ekorre.app"
  # Without -X, the quarantine mark of a download would come along.
  problem=$(cp -RX "$app" "$copy" 2>&1) || fail "Ekorre could not be copied. $problem"
  # Ekorre.app has no links. One would lead back to files that others can change.
  [ -z "$(find "$copy" -type l)" ] ||
    fail "This copy of Ekorre is damaged. Download it again."
  # The hash covers the main program, and through it the seal over every other file in the app. So
  # this is the app that is on screen, down to the signer: a release takes only what the same
  # Developer ID signed, and an ad-hoc build only itself.
  codesign --verify --deep --strict -R "=cdhash H\"$cdhash\"" "$copy" 2>/dev/null ||
    fail "Ekorre changed after you opened it, or this copy is damaged. Quit Ekorre and open it again. If that does not help, download it again."
  programs="$copy/Contents/MacOS"
  resources="$copy/Contents/Resources"
}

is_loaded() {
  launchctl print "system/$label" >/dev/null 2>&1
}

# `bootout` returns before the service has ended, and a new one cannot start until then.
stop_service() {
  launchctl bootout "system/$label" >/dev/null 2>&1
  for _ in $(seq 60); do
    is_loaded || return 0
    sleep 0.5
  done
  return 1
}

# Succeeds when the service answers the verified `ekorre`, which ends with 4 when it says "blocked".
start_service() {
  # Someone may have turned it off, and `bootstrap` would then refuse.
  launchctl enable "system/$label"
  problem=
  for _ in $(seq 40); do
    is_loaded || problem=$(launchctl bootstrap system "$plist" 2>&1)
    "$programs/ekorre" status >/dev/null 2>&1
    case $? in 0 | 4) return 0 ;; esac
    sleep 0.5
  done
  return 1
}

# The old files wait in the stage until the new service answers. The old service runs on until the
# new files are in place, and a stopped one leaves its block in force, so nothing leaks meanwhile.
install_service() {
  take_app
  new="$stage/bin"
  { mkdir "$new" &&
    install -o root -g wheel -m 755 "$programs/ekorred" "$new/ekorred" &&
    install -o root -g wheel -m 644 "$resources/dbip-country-lite.mmdb" "$new/" &&
    install -o root -g wheel -m 644 "$resources/packaging/$label.plist" "$stage/plist" &&
    chown root:wheel "$new" &&
    # The service reads the list for every new connection.
    "$new/ekorred" authorize "$user" >/dev/null; } 2>/dev/null ||
    fail "Could not write Ekorre's service files. Check that this Mac has free space, then try again."

  [ -e "$bin" ] && mv "$bin" "$stage/old-bin"
  [ -e "$plist" ] && mv "$plist" "$stage/old-plist"
  mv "$new" "$bin" && mv "$stage/plist" "$plist" && stop_service && start_service && return

  reason=$problem
  stop_service
  if [ -e "$stage/old-bin" ] && [ -e "$stage/old-plist" ]; then
    rm -rf "$bin"
    mv "$stage/old-bin" "$bin"
    mv "$stage/old-plist" "$plist"
    start_service &&
      fail "The updated Ekorre service failed to start, so the previous version is running again. $reason"
  fi
  fail "The Ekorre service did not start. Try again. If macOS lists Ekorre as turned off under System Settings, General, Login Items, turn it on there first. $reason"
}

# For another user of this Mac. The service goes on as it is, because someone may be connected.
authorize_user() {
  [ -x "$bin/ekorred" ] || fail "The Ekorre service is not set up on this Mac."
  "$bin/ekorred" authorize "$user" >/dev/null 2>&1 || fail "This account could not be allowed."
}

# Proxies and their passwords stay. Who may use Ekorre is asked again at the next setup.
remove_service() {
  take_app
  stop_service || fail "The Ekorre service did not stop. Restart this Mac, then try again."
  # Stopping leaves the block in force on purpose, so this has to come before the program goes.
  if ! reason=$("$programs/ekorred" reset-network 2>&1 >/dev/null); then
    [ -e "$plist" ] && start_service
    # Its log comes before the reason.
    reason=$(printf '%s\n' "$reason" | tail -n 1)
    fail "Could not revert Ekorre's network settings, so the service was not removed. $reason"
  fi
  rm -rf "$bin" "$plist" "$folder/access.json" /var/run/ekorre ||
    fail "Some files of Ekorre could not be deleted. Try again."
}

problem=
case "$user" in
  '' | 0 | *[!0-9]*) fail "Could not determine which macOS account started setup." ;;
esac
check_folders
case "$action" in
  install) install_service ;;
  authorize) authorize_user ;;
  remove) remove_service ;;
  *) fail "Ekorre does not know how to do that: $action" ;;
esac
echo "done"
