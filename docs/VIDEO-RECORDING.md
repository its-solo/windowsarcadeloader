# Recording gameplay videos

How to make a 30 s mp4 of real gameplay, with sound, without anything showing on the desktop or
playing on the speakers. The tool is `tools/video-recording/record.sh` (run it alone for its
command list).

Output: `games/videos/<system>/<game>.mp4` (git-ignored), 1080p60 H.264 crf 18 + AAC, in the game's
own aspect ratio. Real play only: no attract mode, no menus.

## Quick start

Needs `mutter`, `Xwayland`, `xdotool`, `ffmpeg`, `pipewire`, `wireplumber`, `pipewire-pulse`,
`pactl`, `dbus-run-session`. The launcher needs the live input patch (next section).

```bash
R=tools/video-recording/record.sh
LAUNCHER=~/wal-live/target/release/arcade-loader $R setup   # once
$R start                                    # hidden screen + private sound server
$R run ~/nfs/roms/konamipc/"Mocap Sports.squashfs"
$R shot a                                   # look at the screen: ~/.cache/wal-record/out/a.png
$R say "p1 start"                           # press; look again, and so on up to the game
$R cap take1 75                             # record more than needed, while playing
$R sheet ~/.cache/wal-record/out/take1.mkv  # contact sheet: choose the best 30 s
$R cut take1 40 30 games/videos/konamipc/mocap-sports.mp4
$R check games/videos/konamipc/mocap-sports.mp4 10
$R end; $R stop
```

`cap` waits until it is done: run it in the background (`&`) to play meanwhile. A game is stopped
after 900 s, or the number of seconds given after the image. Delete `~/.cache/wal-record` afterwards
(captures take 50 to 500 MB a minute, and it holds a Wine prefix). The image's mount
leaves a small root-owned folder in it, `root8/saves/<system>/<game>/kwork`: `rm` needs `sudo` there.

## The launcher with live input

Games take their inputs from the launcher only: keys sent to the window do nothing.
`--input-script` works, but it is timed from the launch and boot times vary. The patch makes the
launcher also read inputs while it runs, from the fifo named by `REC_LIVE_FIFO`. It is not in
the released launcher; build it apart (about 5 min the first time):

```bash
P=$PWD/tools/video-recording/live-input.patch   # from the repo's folder
git worktree add --detach ~/wal-live HEAD
cd ~/wal-live && git apply "$P"
cargo build --release -p wal-launcher       # ~/wal-live/target/release/arcade-loader
```

Remove it afterwards with `git worktree remove --force ~/wal-live`. If the patch no longer applies: in `crates/launcher/src/script.rs`, a thread reads the lines and
`Script::apply` uses the last one of each player in place of the script's.

**Build the payloads from the same code.** `setup` copies `dist/`, which may be old: Horse Riders 2
stopped at error 5-2503 with a five-day-old `wal_konami.dll`. Run `./build.sh` first, or build one
payload in the worktree (`cargo build --release --target i686-pc-windows-gnu -p wal-payload-konami`)
and give its folder with `PAYLOADS=`.

## Playing

Inputs are those of `--input-script`, without the time: `p1 b1 lx=0.5`. Buttons `b1`..`b8`, `start`,
`coin`, `service`, `test`; axes from -1 to 1. What each does is in the game's profile.

- `say "p1 b1" 0.3` holds for 0.3 s, then releases everything of that player.
- `touch 0.93 0.72` is for touch games, from 0 to 1 as read on a screenshot.
- To hold a position, or play two players at once, write the lines to
  `~/.cache/wal-record/root8/fifo` from a small script. Each line replaces all that player holds.
- For timing games, read a small part of the screen with ffmpeg (`-f x11grab`, `rawvideo`) in a loop
  and press ahead of time: the delay was about 0.1 s in Real Steel.

Choosing the scene matters more than playing well: prefer continuous action to a sport that
waits, let both players join where a "press start" banner covers half the screen, and look for the
game's own how-to-play page.

## Checking a clip

`check FILE START` prints:

| Line | Good | Otherwise |
|---|---|---|
| size, rate, length | 1920x1080 (or the game's shape), 60/1, 30.0 | |
| `mean_volume` | about -10 to -30 dB | -91 dB: no sound was recorded |
| `max_volume` | below 0 dB | 0.0: the loudest peaks are clipped (Horse Riders 2 does it at volume 100) |
| `silence_...` | none | a hole in the sound |
| frames that move | about 180 of 180, or 90 for a 30 fps game | less: the PC was too busy, or a still scene |

Check the **first** take, not the last. For the game's real rate, compare two `d3d9: N frame(s)
presented` lines of its log (`root8/dist/logs/`). Also look at the contact sheet. Nothing here
measures whether sound and picture are in step: watch the clip once.

## Problems met

| Symptom | Cause and answer |
|---|---|
| About 2 fps in the clip | gamescope's PipeWire capture. Use the hidden screen with x11grab |
| Unity games freeze or exit | Xvfb has no GPU. Same answer |
| Half the frame rate | another game or a second recording at the same time: check `gpu_busy_percent`, record one game at a time |
| Silent clip, sound on the desktop's speakers | SDL3 games ignore `PULSE_SINK`. The private sound server avoids it, and `run` stops the game if one of its streams still reaches the desktop |
| SDL 1.2 game crashes at its first sound (Monopoly) | `SDL_AUDIODRIVER=pulseaudio` was set: do not set it |
| Black or white screen, but the log shows frames | no window manager, so a helper window is on top: `windows`, then `raise ID` |
| Sound server does not start | `REC` is too long a path (sockets: 108 characters) |
| `say` changes nothing | launcher built without the patch |
| Same image started twice | the mounts clash: use a copy with another file name |
| Picture smaller than the screen | give `cut` a crop, `W:H:X:Y` (Real Steel, portrait: `810:1080:555:0`) |

`run` also stops the game when it takes over 6 GB, or when under 6 GB of memory is left.
Settings for one session go in `root8/extra.yaml`, added under the `env:` of its profile layer
(two spaces before each name). `N=9` gives a second station (screen :79, its own port).

## Games recorded so far

| Game | How it was played |
|---|---|
| Monsterous | 1280x768 picture: cropped |
| Mario Party Challenge World | 60-90 s boot. 10 BET at `lx=-0.2125 ly=0.7333` + `b8`, `b1` jumps; 20 s of bets, then a 75 s round |
| Crazy Tower | needs `e9760acb` or later (free play crashed the game) |
| Monopoly | a press and `right` for 1 s, every 3.5 s |
| Real Steel | punch as the marker crosses the green zone, about every 0.73 s: needs a screen-reading script |
| Mocap Sports | `start` for both players, twice; one long stick down (`p1 ly=1`, 0.35 s) is boxing; `start` through the rest. Punches `b1`..`b4`. Baseball mostly waits |
| Horse Riders 2 | raise the game station's window. `b2`, touch 0.93 0.72 (in-store battle), 0.065 0.905 (confirm); about 4 min to the race. Hold the touch at 0.11 0.59, move up from 550 m, then 0.12 0.43 with the whip (`b2`) from 350 m: won. Whipping earlier tires the horse: last |
