#!/bin/bash
# Records a game's picture and sound, hidden from the desktop. Guide: docs/VIDEO-RECORDING.md
#   setup            isolated loader root (LAUNCHER=, PAYLOADS=: private builds to use)
#   start | stop     hidden screen + private sound server
#   run IMAGE [MAX]  start the game in the background, stopped after MAX seconds (900)
#   end              stop the game
#   say "p1 b1 lx=0.5" [HOLD]   hold inputs HOLD seconds (0.15), then release
#   touch X Y [HOLD]            touch at X Y (0..1 from the top left), pointer left there
#   windows | raise ID          list the game's windows; put one on top
#   shot NAME [WIDTH]           $REC/out/NAME.png
#   cap NAME SECONDS            $REC/out/NAME.mkv
#   sheet FILE [EVERY]          contact sheet, one picture every EVERY seconds (2)
#   check FILE [START]          size, sound level, silences, movement
#   cut NAME START LENGTH OUT.mp4 [CROP]
# Env: REC work folder, N station number (screen :7N, port 3374N) to keep two apart
set -u
REPO=$(cd "$(dirname "$0")/../.." && pwd); HERE=$REPO/tools/video-recording
REC=${REC:-$HOME/.cache/wal-record}; N=${N:-8}
ST=$REC/station$N; R=$REC/root$N; D=:7$N; OUT=$REC/out
PULSE=unix:$ST/run/pulse/native
mkdir -p "$OUT"
x11() { env -u WAYLAND_DISPLAY -u XAUTHORITY DISPLAY=$D "$@"; }
# this station's own processes, found by a mark in their environment
mine() { for p in $(pgrep -u $UID .); do { tr '\0' '\n' < /proc/$p/environ | grep -qx "REC_STATION=$REC/$N" && echo $p; } 2>/dev/null; done; }
# a process of this station's game (not another session's)
ours() { tr '\0' '\n' 2>/dev/null < /proc/$1/environ | grep -qx "REC_LIVE_FIFO=$R/fifo"; }
# the inputs go to the running game (a fifo nobody reads would block)
send() { kill -0 $(cat "$R/pid" 2>/dev/null) 2>/dev/null || { echo "the game is not running: $(tail -n 1 "$R/run.log")"; exit 1; }; echo "$1" > "$R/fifo"; }
levels() { ffmpeg -hide_banner -i "$1" -vn -af volumedetect,silencedetect=n=-50dB:d=0.5 -f null - 2>&1 | grep -E 'mean_vol|max_vol|silence_(start|dur)' | cut -d] -f2; }

cmd=${1:-help}; shift
case $cmd in
setup)
  mkdir -p "$R"/{dist,saves,userprofiles,wine-prefix}
  for l in runtimes systemprofiles wine-runners linuxloader; do [ -e "$REPO/$l" ] && ln -sfn "$REPO/$l" "$R/$l"; done
  cp -r "$REPO"/dist/{arcade-loader,payloads,squashfs-mount} "$R/dist/"
  [ -n "${LAUNCHER:-}" ] && cp "$LAUNCHER" "$R/dist/arcade-loader"
  [ -n "${PAYLOADS:-}" ] && cp "$PAYLOADS"/*.dll "$R/dist/payloads/"
  cp --reflink=auto "$REPO"/wine-prefix/full.{tar.gz,version} "$R/wine-prefix/"
  echo "ready: $R" ;;
start)
  [ ${#ST} -gt 80 ] && { echo "REC is too long a path for sockets: $REC"; exit 1; }
  [ -e "$ST" ] && { echo "already started: $ST"; exit 1; }
  mkdir -p -m 700 "$ST/run"; mkdir -p "$ST/state"
  (
    unset DISPLAY WAYLAND_DISPLAY XAUTHORITY DBUS_SESSION_BUS_ADDRESS PULSE_SERVER
    export REC_STATION=$REC/$N GSETTINGS_BACKEND=memory GVFS_DISABLE_FUSE=1 W=wal-rec$N ST HERE D
    setsid env XDG_RUNTIME_DIR="$ST/run" XDG_STATE_HOME="$ST/state" dbus-run-session -- bash -c \
      'pipewire -c "$HERE/pipewire-null.conf" & sleep .7; wireplumber -p policy & pipewire-pulse & wait' > "$ST/sound.log" 2>&1 &
    setsid dbus-run-session -- bash -c \
      'mutter --headless --wayland --no-x11 --virtual-monitor 1920x1080@60 --wayland-display $W &
       for i in $(seq 50); do [ -S $XDG_RUNTIME_DIR/$W ] && break; sleep .1; done
       WAYLAND_DISPLAY=$W Xwayland $D -geometry 1920x1080 -fullscreen -noreset -ac -nolisten tcp & wait' > "$ST/screen.log" 2>&1 &
  )
  for i in $(seq 40); do sleep .25; PULSE_SERVER=$PULSE pactl list short sinks 2>/dev/null | grep -q walrec && x11 xdotool getdisplaygeometry 2>/dev/null && exit 0; done
  echo "not started: see $ST/*.log"; exit 1 ;;
stop)
  p=$(mine); [ -n "$p" ] && kill $p 2>/dev/null; sleep 1; p=$(mine); [ -n "$p" ] && kill -KILL $p 2>/dev/null; rm -rf "$ST" ;;
run)
  img=$(realpath "$1") || exit 1; cd "$R" || exit 1; rm -f stop; [ -p fifo ] || mkfifo fifo
  printf 'port: 3374%s\nenv:\n  WAL_VOLUME: "100"\n' "$N" > layer.yaml; [ -e extra.yaml ] && cat extra.yaml >> layer.yaml
  echo '9999 p1 -' > none.txt
  setsid nohup "$HERE/record.sh" _run "$img" "${2:-900}" > /dev/null 2>&1 & echo "log: $R/run.log" ;;
_run)
  cd "$R"; : > run.log; exec 9<>fifo   # held open: a writer never waits for the launcher
  old=$(pactl list short sink-inputs | cut -f1)
  x11 env PULSE_SERVER=$PULSE PIPEWIRE_REMOTE="$ST/run/pipewire-0" REC_LIVE_FIFO="$R/fifo" setsid "$R/dist/arcade-loader" "$1" --root "$R" \
    --profile "$R/layer.yaml" --input-script "$R/none.txt" --no-input --no-bezel >> run.log 2>&1 9<&- & pid=$!; echo $pid > pid
  t=$SECONDS; why="time limit"
  while [ $((SECONDS - t)) -lt "$2" ]; do
    sleep .2; kill -0 $pid 2>/dev/null || { why="ended by itself"; break; }; [ -e stop ] && { why="stopped"; break; }
    own=$(ps -eo sid,rss | awk -v s=$pid '$1==s{t+=$2}END{print int(t/1024)}'); free=$(awk '/MemAvailable/{print int($2/1024)}' /proc/meminfo)
    [ "$own" -gt 6000 ] || [ "$free" -lt 6000 ] && { why="MEMORY: game $own MB, free $free MB"; break; }
    # a new stream of this game on the desktop's own sound server: it is on the speakers
    for id in $(pactl list short sink-inputs | cut -f1); do
      grep -qx "$id" <<< "$old" && continue; old+=$'\n'$id
      for p in $(pactl list sink-inputs | grep -A40 "#$id\$" | grep -E 'process.id|sec.pid' | grep -oE '[0-9]+' | sort -u); do
        ours $p && { why="SOUND ON THE SPEAKERS (process $p)"; break 3; }
      done
    done
  done
  echo "record: $why after $((SECONDS - t)) s" >> run.log; rm -f stop
  kill -TERM -- -$pid 2>/dev/null; sleep 3; kill -KILL -- -$pid 2>/dev/null
  for w in "$R"/wine-runners/GE-Proton*; do for p in "$R"/wine-prefix/*/; do WINEPREFIX=$p "$w/bin/wineserver" -k 2>/dev/null; done; done ;;
end) touch "$R/stop" ;;
say) send "$1"; sleep "${2:-.15}"; send "${1%% *} -" ;;
touch)
  a=$(LC_ALL=C awk "BEGIN{printf \"lx=%.4f ly=%.4f\", 2*$1-1, 2*$2-1}")
  send "p1 $a"; sleep .12; send "p1 b1 $a"; sleep "${3:-.12}"; send "p1 $a" ;;
windows) for w in $(x11 xdotool search --onlyvisible --name . 2>/dev/null); do echo "$w $(x11 xdotool getwindowname $w) $(x11 xdotool getwindowgeometry $w | tail -n 1)"; done ;;
raise) x11 xdotool windowraise "$1" ;;
shot) ffmpeg -v error -y -f x11grab -video_size 1920x1080 -draw_mouse 0 -i $D -frames:v 1 -vf "scale=${2:-960}:-1" "$OUT/$1.png" && echo "$OUT/$1.png" ;;
cap) PULSE_SERVER=$PULSE ffmpeg -v error -y -f x11grab -framerate 60 -video_size 1920x1080 -draw_mouse 0 -i $D -f pulse -i walrec.monitor \
    -t "$2" -c:v libx264 -preset ultrafast -crf 12 -c:a pcm_s16le "$OUT/$1.mkv" < /dev/null && echo "$OUT/$1.mkv" ;;
sheet) ffmpeg -v error -y -i "$1" -vf "fps=1/${2:-2},scale=320:-1,tile=6x6" -frames:v 1 "$OUT/sheet.png" && echo "$OUT/sheet.png" ;;
check)
  ffprobe -v error -show_entries stream=codec_name,width,height,avg_frame_rate:format=duration -of csv=p=0 "$1"; levels "$1"
  # the pixels that change between frames, over 3 s: 180 of 180 is 60 fps, 90 is 30 fps
  ffmpeg -v error -ss "${2:-5}" -i "$1" -frames:v 180 -vf scale=480:270:flags=area,format=gray -f rawvideo - | python3 -I -c '
import sys
d=sys.stdin.buffer.read(); n=480*270; f=[d[i:i+n] for i in range(0,len(d),n)]
print("frames that move:",sum(sum(abs(a-b)>12 for a,b in zip(x,y))>40 for x,y in zip(f,f[1:])),"of",len(f))' ;;
cut) mkdir -p "$(dirname "$4")"; ffmpeg -v error -y -ss "$2" -i "$OUT/$1.mkv" -t "$3" ${5:+-vf crop=$5} -c:v libx264 -preset medium -crf 18 -pix_fmt yuv420p \
    -c:a aac -b:a 192k -movflags +faststart "$4" && ls -la "$4" ;;
*) sed -n '2,/^set/{/^#/p}' "$0" ;;
esac
