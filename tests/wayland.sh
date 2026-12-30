#!/bin/bash
# Isolated KWin, KDE StatusNotifierWatcher and a private accessibility bus.
set -euo pipefail
if (( $# < 2 )); then echo 'usage: tests/wayland.sh <fresh log directory> <absolute Verity binary> [...]' >&2;exit 2;fi
logs=$1;shift
mkdir -p "$logs"
logs=$(realpath "$logs")
script=$(realpath "$(dirname "$0")")
private=$(mktemp -d /tmp/verity-kwin-XXXXXXXX)
trap 'python3 -IB -c "import shutil,sys;shutil.rmtree(sys.argv[1])" "$private"' EXIT
for target in "$@";do [[ $target == /* && -x $target ]];done
export HOME="$private/home" XDG_RUNTIME_DIR="$private/run"
if [[ ${VERITY_TEST_RESTART_GEAR:-0} == 1 ]]; then
    [[ -f /.verity-gear-fixture && -d /home/test && -z "$(ls -A /home/test)" ]]
    export HOME=/home/test
    export XDG_RUNTIME_DIR="/run/user/$(id -u)"
fi
export TMPDIR="$private"
export XDG_DATA_HOME="$HOME/.local/share" XDG_CONFIG_HOME="$HOME/.config" XDG_CACHE_HOME="$HOME/.cache" XDG_STATE_HOME="$HOME/.local/state"
mkdir -p -m700 "$XDG_RUNTIME_DIR" "$XDG_CONFIG_HOME/org.iruixos.verity"
printf '%s\n' '{"theme":"Dark","interval":0,"notifications":false}' > "$XDG_CONFIG_HOME/org.iruixos.verity/settings.json"
export XDG_DATA_DIRS="/usr/local/share:/usr/share" XDG_CONFIG_DIRS="/etc/xdg"
export XDG_CURRENT_DESKTOP=KDE XDG_SESSION_TYPE=wayland WAYLAND_DISPLAY=verity-test
unset DISPLAY SESSION_MANAGER DBUS_SESSION_BUS_ADDRESS WAYLAND_SOCKET XAUTHORITY AT_SPI_BUS_ADDRESS KDE_FULL_SESSION XDG_ACTIVATION_TOKEN DESKTOP_STARTUP_ID QT_PLUGIN_PATH QT_QPA_PLATFORM
export QT_QUICK_BACKEND=software LIBGL_ALWAYS_SOFTWARE=1 QT_FORCE_STDERR_LOGGING=1
cd "$logs"
execfile="$private/start"
cat >"$execfile" <<'INNER'
set -eu
for module in /usr/lib/qt6/plugins/kf6/kded/*.so; do
  id=$(basename "$module" .so)
  if [[ $id != statusnotifierwatcher ]];then printf '[Module-%s]\nautoload=false\n' "$id";fi
done > "$XDG_CONFIG_HOME/kded6rc"
env -u WAYLAND_DISPLAY kwin_wayland --virtual --width 1280 --height 800 --output-count 2 \
    --no-lockscreen --no-global-shortcuts --no-kactivities -s "$WAYLAND_DISPLAY" >kwin.log 2>&1 &
kwin=$!
export QT_QPA_PLATFORM=wayland
for i in {1..120};do if [[ -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" ]];then break;fi;sleep .03;done
[[ -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" ]]
kded6 >kded.log 2>&1 &
kded=$!
/usr/lib/at-spi2-registryd >atspi.log 2>&1 &
a11y=$!
trap 'kill "$a11y" "$kded" "$kwin" 2>/dev/null || true;wait || true' EXIT
sleep .4
qdbus6 org.kde.kded6 /kded org.kde.kded6.loadModule statusnotifierwatcher
if [[ "${VERITY_TEST_FRACTIONAL:-}" == 1 ]]; then
    kscreen-doctor output.1.scale.1.25 output.2.scale.1.5 >scaling.log 2>&1
fi
kscreen-doctor -o >screens.log
# Query KWin's actual frame bounds. Qt cannot report global Wayland positions.
cat >geometry.js <<'JS'
workspace.windowRemoved.connect(function(w) {
    print("VERITY_TEST_REMOVED", w.pid);
});
workspace.windowAdded.connect(function(w) {
    function activated() {
        if (w.active) print("VERITY_TEST_FOREGROUND", w.pid);
    }
    activated();
    w.activeChanged.connect(activated);
    if (w.resourceClass != "verity" || w.caption.length) return;
    const g = w.frameGeometry;
    print("VERITY_PANEL", g.x, g.y, g.width, g.height);
});
JS
script_id=$(qdbus6 org.kde.KWin /Scripting org.kde.kwin.Scripting.loadScript "$PWD/geometry.js")
qdbus6 org.kde.KWin "/Scripting/Script$script_id" org.kde.kwin.Script.run
python3 -IB "$@"
INNER
dbus-run-session -- bash "$execfile" "$script/wayland.py" "$@"
