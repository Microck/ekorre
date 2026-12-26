#!/usr/bin/env bash
# Runs the real ekorred against a real kernel: TUN, routes, DNS, tun2proxy and the nft table.
#
# It needs no root. A user namespace gives it a network of its own, so nothing here can change the
# network of this machine. The mount namespace matters as much: without it the daemon would find the
# D-Bus socket of this machine and change the DNS settings of a real network card.
#
#   machine namespace                      world namespace
#   phys0  10.77.0.2, fd77::2   ------     world0  10.77.0.1, fd77::1
#   ekorred, "check"                       "world": name server, proxies, a site, a leak counter
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

if [[ "${1:-}" != inside ]]; then
  report="${1:-}"
  if [[ -n "$report" ]]; then
    report=$(realpath -m "$report")
    [[ ! -e "$report" ]] || { echo "Choose a new report path" >&2; exit 1; }
  fi
  cd "$root"
  if ! command -v nft >/dev/null; then
    if ! command -v nix >/dev/null; then
      echo "test-netns: install nftables, which has the nft program" >&2
      exit 1
    fi
    nft_package="$(nix build --no-link --print-out-paths nixpkgs#nftables)"
    PATH="${nft_package}/bin:${PATH}"
  fi
  output="${CARGO_TARGET_DIR:-${root}/target}/debug"
  if [[ -z "${EKORRE_DAEMON:-}" ]]; then
    cargo build --locked --quiet -p ekorred --bin ekorred
  fi
  cargo build --locked --quiet -p ekorred --example netns-lab
  daemon="$(realpath "${EKORRE_DAEMON:-$output/ekorred}")"

  # The empty /etc below can hide programs that are on the path through a link in it.
  for tool in ip nft mount sysctl unshare nsenter sleep readlink; do
    folder="$(dirname "$(readlink -f "$(command -v "$tool")")")"
    PATH="${PATH}:${folder}"
  done
  export PATH

  lab="$(mktemp -d)"
  trap 'rm -rf "$lab"' EXIT
  # The PID namespace ends every process of the test together with the first one.
  timeout 120 unshare --user --map-root-user --net --mount --pid --fork --mount-proc --kill-child \
    bash "${BASH_SOURCE[0]}" inside "$lab" "$daemon" "${output}/examples/netns-lab"
  test -s "$lab/network-results.json"
  if [[ -n "$report" ]]; then
    cp "$lab/network-results.json" "$report"
  fi
  echo "test-netns: all checks passed"
  exit
fi

lab="$2" ekorred="$3" program="$4"

mount -t tmpfs tmpfs /etc
# Off-link resolver (like 1.1.1.1), so tunnel split routes cover it unless pinned during lookup.
echo 'nameserver 198.51.100.53' >/etc/resolv.conf
echo 'hosts: files dns' >/etc/nsswitch.conf
echo '127.0.0.1 localhost' >/etc/hosts
echo 'root:x:0:0:root:/root:/bin/sh' >/etc/passwd
# Services of this machine that would answer from outside the namespace.
for folder in /run/dbus /run/nscd /run/systemd/resolve; do
  if [[ -d "$folder" ]]; then
    mount -t tmpfs tmpfs "$folder"
  fi
done

unshare --net sleep infinity &
world=$!
until [[ "$(readlink "/proc/${world}/ns/net")" != "$(readlink /proc/self/ns/net)" ]]; do
  sleep 0.01
done
in_world() { nsenter --target "$world" --net "$@"; }

ip link add phys0 type veth peer name world0 netns "$world"
ip link set lo up
ip addr add 10.77.0.2/24 dev phys0
ip addr add fd77::2/64 dev phys0 nodad
ip link set phys0 up
ip route add default via 10.77.0.1
ip -6 route add default via fd77::1
sysctl -qw net.ipv4.conf.all.rp_filter=1 net.ipv4.conf.phys0.rp_filter=1

in_world ip link set lo up
in_world ip addr add 10.77.0.1/24 dev world0
in_world ip addr add fd77::1/64 dev world0 nodad
in_world ip link set world0 up
for address in 203.0.113.7/32 198.51.100.10/32 198.51.100.53/32; do
  in_world ip addr add "$address" dev lo
done
in_world ip addr add 2001:db8:7::10/128 dev lo nodad
in_world nft -f - <<'RULES'
table inet lab {
  counter leaks {}
  chain arriving {
    type filter hook prerouting priority raw;
    iifname != "world0" return
    ip daddr 203.0.113.7 return
    ip daddr 198.51.100.53 meta l4proto { tcp, udp } th dport 53 return
    # ICMPv6. Neighbours look for each other all the time.
    meta l4proto 58 return
    counter name leaks
  }
}
RULES

in_world "$program" world "$lab" &
"$program" check "$lab" "$ekorred"
