#!/usr/bin/env bash
# Usage: bash scripts/kit-reference.sh APP CORE KITD KIT_MOD
set -euo pipefail
out=$(mktemp -d /var/tmp/kit.XXXXXXXX)
echo "$out"
mkdir -p "$out/.local/bin" "$out/runtime"
ln -s "$(realpath "$1")" "$out/.local/bin/herdr-app"
ln -s "$(realpath "$2")" "$out/.local/bin/herdr-core"
ln -s herdr-core "$out/.local/bin/hc"
cp "$3" "$out/.local/bin/herdr-kitd"
cp -r "$4" "$out/kit"
cd "$out"
# Exiting PID 1 tears down the entire private process tree, including daemons.
exec env -i HOME="$out" PATH="$out/.local/bin:/usr/bin:/bin" SHELL=/bin/bash LANG=C.UTF-8 \
    HERDR_APP_HOME="$out/.config/herdr-app" HC_SESSION="test-kit-$$" XDG_RUNTIME_DIR="$out/runtime" \
    VK_DRIVER_FILES="${VK_DRIVER_FILES:-/usr/share/vulkan/icd.d/lvp_icd.json}" \
    unshare -Urnpf --mount-proc bash -eu <<'INNER'
mount -t tmpfs tmpfs /tmp
ip link set lo up
Xvfb -displayfd 3 -screen 0 1600x1000x24 -nolisten tcp 3>display >x.log 2>&1 &
for i in {1..100}; do test -s display && break; sleep .1; done
test -s display
export DISPLAY=:$(cat display)
mkdir -p "$HERDR_APP_HOME"
echo '{"frame.welcomed":true}' >"$HERDR_APP_HOME/shared.json"
herdr-app >app.log 2>&1 &
echo "$!" >app.pid
for i in {1..100}; do herdr-app status >status.json 2>/dev/null && break; sleep .2; done
herdr-kitd setup "$HOME/kit"
herdr-app do layout.switch --name kit
sleep 5
herdr-app status >kit.json
python3 -c 'import json; s=json.load(open("kit.json")); assert s["layout"]=="kit" and not s["errors"] and not s["overlays"], s'
ps -eo pid,comm,rss,time | tee processes.txt
import -window root kit.png
INNER