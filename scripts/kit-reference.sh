#!/usr/bin/env bash
# Run only trusted local builds. Arguments: APP CORE KITD KIT_MOD, APP ENGINE CORE or DESK ENGINE.
set -euo pipefail
layout=kit
if [[ ${1:-} == --stillglass ]]; then
    layout=kit-stillglass
    shift
fi
out=$(mktemp -d /var/tmp/desktop-reference.XXXXXXXX)
echo "$out"
mkdir -p "$out/.local/bin" "$out/runtime"
chmod 700 "$out/runtime"
bin=$out/.local/bin
case $# in
    4)
        mode=kit
        ln -s "$(realpath "$1")" "$bin/herdr-app"
        ln -s "$(realpath "$2")" "$bin/herdr-core"
        ln -s herdr-core "$bin/hc"
        cp "$3" "$bin/herdr-kitd"
        cp -r "$4" "$out/kit"
        ;;
    3)
        mode=integrated
        cp "$1" "$bin/herdr-app"
        cp "$2" "$bin/herdr-native-engine"
        ln -s "$(realpath "$3")" "$bin/herdr-core"
        ln -s herdr-core "$bin/hc"
        ;;
    2)
        mode=desk
        cp "$1" "$bin/herdr-native"
        cp "$2" "$bin/herdr-native-engine"
        ;;
    *) echo "Expected APP CORE KITD KIT_MOD, APP ENGINE CORE or DESK ENGINE" >&2; exit 2 ;;
esac
cd "$out"
# Exiting PID 1 tears down the entire private process tree, including daemons.
exec env -i HOME="$out" PATH="$bin:/usr/bin:/bin" SHELL=/bin/bash LANG=C.UTF-8 MODE="$mode" REFERENCE_LAYOUT="$layout" \
    HERDR_APP_HOME="$out/.config/herdr-app" HC_SESSION="test-kit-$$" XDG_RUNTIME_DIR="$out/runtime" \
    HERDR_NATIVE_HOME="$out/state" HERDR_NATIVE_DRAWN=1 HERDR_NATIVE_LANG=en \
    VK_DRIVER_FILES="${VK_DRIVER_FILES:-/usr/share/vulkan/icd.d/lvp_icd.json}" \
    unshare -Urnpf --mount-proc bash -eu <<'INNER'
mount -t tmpfs tmpfs /tmp
ip link set lo up
Xvfb -displayfd 3 -screen 0 1400x900x24 -nolisten tcp 3>display >x.log 2>&1 &
for i in {1..100}; do test -s display && break; sleep .1; done
test -s display
export DISPLAY=:$(cat display)
mkdir -p "$HERDR_APP_HOME"
if [[ $MODE == kit ]]; then
    echo '{"frame.welcomed":true}' >"$HERDR_APP_HOME/shared.json"
    echo '{"interface":"classic"}' >"$HERDR_APP_HOME/settings.json"
    herdr-app >app.log 2>&1 &
    pid=$!
    for i in {1..100}; do herdr-app status >status.json 2>/dev/null && break; sleep .2; done
    herdr-kitd setup "$HOME/kit"
    herdr-app do layout.switch --name "$REFERENCE_LAYOUT"
else
    program=herdr-native
    if [[ $MODE == integrated ]]; then program=herdr-app; fi
    if [[ $REFERENCE_LAYOUT == kit-stillglass ]]; then
        mkdir -p "$HERDR_NATIVE_HOME"
        echo '{"window_theme":"stillglass"}' >"$HERDR_NATIVE_HOME/window.json"
    fi
    "$program" >app.log 2>&1 &
    pid=$!
    for i in {1..200}; do grep -q 'native engine connected' app.log && break; sleep .1; done
    grep -q 'native engine connected' app.log || { cat app.log; exit 1; }
fi
# Resize the one large top-level client on this private X server.
python3 - <<'PY'
import ctypes as c
x = c.CDLL("libX11.so.6")
x.XOpenDisplay.restype = c.c_void_p
display = c.c_void_p(x.XOpenDisplay(None))
assert display
root = x.XDefaultRootWindow(display)
children = c.POINTER(c.c_ulong)()
count = c.c_uint()
parent, tree = c.c_ulong(), c.c_ulong()
assert x.XQueryTree(display, root, c.byref(tree), c.byref(parent), c.byref(children), c.byref(count))
windows = []
for wid in children[:count.value]:
    geom = [c.c_uint() for _ in range(7)]
    if x.XGetGeometry(display, wid, *(c.byref(v) for v in geom)) and geom[3].value >= 500:
        windows.append(wid)
assert len(windows) == 1, windows
x.XMoveResizeWindow(display, windows[0], 110, 60, 1180, 780)
x.XSync(display, 0)
PY
sleep 5
kill -0 "$pid"
if [[ $MODE == kit ]]; then
    herdr-app status >kit.json
    python3 -c 'import json, os; s=json.load(open("kit.json")); assert s["layout"]==os.environ["REFERENCE_LAYOUT"] and not s["errors"] and not s["overlays"], s'
fi
ps -eo pid,comm,rss,time | tee processes.txt
import -window root -crop 1180x780+110+60 +repage "$MODE.png"
INNER
