#!/usr/bin/env bash
# Rebuilds every PNG and the .ico from the four SVG masters beside this script.
# To change the logo, replace the masters and run this again. See ../README.md.
# Needs: rsvg-convert, magick (ImageMagick 7), jq. Uses optimo when it is installed.
set -euo pipefail
cd "$(dirname "$0")"

rm -rf app tray extension
mkdir -p app tray extension
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

render() { rsvg-convert -w "$2" -h "$2" "$1" -o "$3"; }

# Faces blur at 32 px and below, so those sizes use the head-only masters.
master() { if (($2 <= 32)); then echo "ekorre-$1-small.svg"; else echo "ekorre-$1.svg"; fi; }

for state in on off; do
  render "ekorre-$state.svg" 512 "ekorre-$state.png" &
  for size in 16 32 48 128; do
    render "$(master $state $size)" $size "extension/$state-$size.png" &
  done
done
for size in 32 64 128 256 512; do
  render "$(master on $size)" $size "app/ekorre-$size.png" &
done
for size in 16 24 32 48 64 128 256; do
  render "$(master on $size)" $size "$work/ico-$size.png" &
done
wait

# Tray: small master plus a status mark whose colour comes from theme.json.
# The marks also differ in shape, so the state does not rest on colour alone.
colour() { jq -er ".tray.\"$1\".hex" ../theme.json; }
ink=$(colour ring)
tray() { # name, master state, theme colour key, extra shape drawn on the disc
  local fill
  fill=$(colour "$3")
  {
    echo "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 32 32\">"
    # The master keeps its own viewBox by nesting; drop its fixed 512 px size.
    sed -E '0,/width="512" height="512"/s//width="32" height="32"/' "ekorre-$2-small.svg"
    echo "<circle cx=\"25.5\" cy=\"25.5\" r=\"6.5\" fill=\"$ink\"/><circle cx=\"25.5\" cy=\"25.5\" r=\"5\" fill=\"$fill\"/>$4</svg>"
  } > "$work/tray-$1.svg"
  for size in 22 32 64; do render "$work/tray-$1.svg" $size "tray/tray-$1-$size.png"; done
  cp "tray/tray-$1-64.png" "tray/tray-$1.png"
}
hole="<circle cx=\"25.5\" cy=\"25.5\" r=\"2.2\" fill=\"$ink\"/>"
bar='<rect x="22.5" y="24.3" width="6" height="2.4" fill="#fff"/>'
tray on on connected "" &
tray off off disconnected "$hole" &
tray connecting on connecting "$hole" &
tray blocked on blocked "$bar" &
wait

magick "$work"/ico-{16,24,32,48,64,128,256}.png app/ekorre.ico

if command -v optimo >/dev/null; then
  for path in app tray extension ekorre-on.png ekorre-off.png; do optimo "$path" --silent & done
  wait
fi

# Desktop bundlers reject palette PNGs, so keep 8-bit RGBA whatever the optimiser chose.
while IFS= read -r png; do
  [[ $(magick identify -format '%[png:IHDR.color_type]' "$png") == 6* ]] || magick "$png" "PNG32:$png"
done < <(find . -name '*.png')
