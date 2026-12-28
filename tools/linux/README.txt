Open Arcade loader for Linux x86_64, full package: the launcher, GE-Proton and the Wine
prefixes with the games' Windows runtimes installed. Nothing is downloaded at the first start.
(Batocera has its own GE-Proton: use open-arcade-loader.tar.gz there.)

  tar xf open-arcade-loader-linux-full.tar.zst     (needs the zstd package)

  ./arcade-loader                the frontend (games list, controls, launch)
  ./arcade-loader run <dump>     launch a game from its dump folder or .squashfs image

- glibc 2.39 or later (Ubuntu 24.04, Fedora 40, Debian 13...), a Vulkan driver. Run it as your
  own user, not with sudo, from a folder you can write to.
- wine-prefix/<name>.base are the prefixes as released; each one is copied to
  wine-prefix/<name> at its games' first start.
- Update: extract the new package over this folder. The prefixes are replaced at the next
  start, the games' saves in them, saves/ and userprofiles/ kept. launcher.yaml is
  overwritten, launcher.local.yaml is not.
  An older GE-Proton left in wine-runners/ can be deleted.

Linux loader games (Lindbergh, Raw Thrills, IGS, Namco ES1...): runtimes/linux32 and linux64 have
the system libraries they need (Batocera's builds, batocera.org), but not those that go with your
system's drivers and sound server. Most of these games are 32-bit programs: install the 32-bit
packages too. The game's log (logs/) names a library your system lacks.

  Debian, Ubuntu   sudo dpkg --add-architecture i386 && sudo apt update
                   sudo apt install libc6:i386 libgl1:i386 libgl1-mesa-dri:i386 \
                     mesa-vulkan-drivers:i386 pipewire-alsa:i386 libpipewire-0.3-modules:i386
                   (NVIDIA's driver: libnvidia-gl-<its version>:i386)
  Fedora           sudo dnf install glibc.i686 mesa-libGL.i686 mesa-dri-drivers.i686 \
                     mesa-vulkan-drivers.i686 alsa-lib.i686 pipewire-alsa.i686
  Arch             the multilib repository, then
                   sudo pacman -S lib32-glibc lib32-mesa lib32-alsa-lib lib32-pipewire
                   (NVIDIA's driver: lib32-nvidia-utils)

  PulseAudio in place of PipeWire: its 32-bit ALSA plugin (Debian: libasound2-plugins:i386,
  Fedora: alsa-plugins-pulseaudio.i686, Arch: lib32-alsa-plugins).

Settings: launcher.local.yaml (this folder, yours to create: the keys of launcher.yaml, over them;
an update keeps it), per game: userprofiles/<system>/<game>.yaml.
