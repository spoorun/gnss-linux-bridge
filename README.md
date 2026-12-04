# gnss-linux-bridge

Initiated on 4 December 2026. Formerly (briefly) qlocationd-linux, with the
daemon qlocationd.

`gnss-bridged` is a daemon that bridges a device's GNSS (satellite
positioning) engine to Linux. It passes the engine's positions on to:

- GeoClue, as NMEA sentences on a local socket (GeoClue's network-nmea
  source), so ordinary Linux apps get satellite positions;
- Droidloom's Android apps, through the `org.dmail.Location1` D-Bus
  interface on the system bus.

On some devices (such as Qualcomm phones) where ModemManager cannot pass on
the satellite positioning, GeoClue gets no satellite positions. This daemon
acts as a bridge.

Droidloom's Android apps read location only through dmail's interface, so
on devices without Denial's Phonewave, this daemon acts as a bridge.

It complements GeoClue rather than replacing it, and is meant for Linux
devices in general. Eventually it will have a backend for each type of GNSS
hardware. The first and so far only backend is Qualcomm's: it talks to the
modem's GNSS engine through Qualcomm's location service over QRTR. Others
(MediaTek, kernel /dev/gnss devices) may follow.

This is an independent project; it is not made or endorsed by Qualcomm,
Droidloom, Denial, KDE or any other project.

## Roadmap

### Phase 1

1. [x] ~~Create the initial daemon~~
2. [x] ~~Speak to GeoClue via NMEA~~
3. [x] ~~Qualcomm XTRA Location Service helper over QRTR, quickening the
   initial fix with predicted satellite positions from xtracloud.net~~
4. [x] ~~Obtain accurate satellite positioning~~
5. [x] ~~Test with GeoClue and Organic Maps on Arch Linux ARM with Plasma
   Mobile on the Sony Xperia 1 VI~~
6. [x] ~~Test indoors~~
7. [x] ~~View satellites, in the log and on Location1 (seen so far: GPS,
   GLONASS, BeiDou, Galileo, SBAS)~~
8. [x] ~~Pass location on to Droidloom's Android apps via dmail's D-Bus
   interface~~
9. [x] ~~Settings file with switches for the GNSS engine, XTRA (and its
   servers), the GeoClue feed, the Droidloom feed and starting at boot~~
10. [x] ~~systemd service and Arch Linux package~~

### Phase 2

1. [ ] Connect to helper: beaconDB (Wi-Fi and cell position) for the
   daemon's initial position fix
2. [ ] Obtain initial fixes from helpers
3. [ ] Test outdoors, with GeoClue and with Droidloom's apps
4. [ ] Settings switches still to work: the starting position (beaconDB,
   cell towers, Wi-Fi)
5. [ ] Settings GUI
6. [ ] Support MediaTek devices
7. [ ] Support devices via kernel /dev/gnss
8. [ ] Run as a normal user rather than root
9. [ ] A warning at start if ModemManager lists GPS on the modem, since
   ModemManager and this daemon must not both drive the engine

### Phase 3

1. [ ] Share positions with other devices on chosen local networks: NMEA
   over TCP, announced through Avahi, so that for example a laptop or a
   tablet can use the phone's satellite positions. Off by default; NMEA
   over TCP has no password or encryption, so anyone on that network could
   read the position.
2. [ ] Packages for:
   - Arch/Manjaro (AUR)
   - Alpine/Nura (APK)
   - Debian
   - Ubuntu
   - others

### Phase 4

1. [ ] Integrate into settings panels (such as KDE's draft Location KCM,
   GNOME's and others)

## Status and tested hardware

Tested only on the Sony Xperia 1 VI (pdx245, Snapdragon 8 Gen 3, SM8650)
running Arch Linux ARM with Plasma Mobile and Linux 7.3.5, with GeoClue
2.8.2 (the port's patched package) and Droidloom 0.1.0-57, as part of
https://github.com/spoorun/xperia1vi-linux-port. On 4 December 2026 it gave
positions to Organic Maps on Linux (through GeoClue) and to OsmAnd and
Organic Maps in Droidloom; outdoors, the engine's first fix came after 7 s
with XTRA.

## Requirements

1. A Linux kernel with QRTR (Qualcomm IPC Router).
2. The modem running, with its location service (QMI service 16) listed.
3. GeoClue 2 with its network-nmea source, for Linux apps.
4. Droidloom, for Android apps (optional).
5. curl, for the XTRA downloads.
6. Root (for now).

## Install

On Arch Linux ARM, with the port's recipe:

1. Make a build folder and fetch the recipe into it:

       mkdir -p ~/pkg-gnss-bridged && cd ~/pkg-gnss-bridged
       curl -fsSLo PKGBUILD https://raw.githubusercontent.com/spoorun/xperia1vi-linux-port/main/packages/arch/gnss-bridged/PKGBUILD

2. Build the package (needs git and rust):

       makepkg

3. Install it:

       sudo pacman -U gnss-bridged-[0-9]*.pkg.tar.*

4. Restart GeoClue, so that it reads the new drop-in:

       sudo systemctl try-restart geoclue.service

5. Start the service, and start it at every boot:

       sudo systemctl enable --now gnss-bridged.service

6. Check that it is ready:

       sudo journalctl -b -u gnss-bridged.service

7. For Droidloom: add your user to group dmail, then log out and in again:

       sudo usermod -aG dmail "$USER"

8. Try it: open a map app, or ask GeoClue directly:

       /usr/lib/geoclue-2.0/demos/where-am-i -a 8 -t 60

On other distributions, build it from source (see Build) and install the
files from packaging/ by hand: the program to /usr/bin, the service to
/usr/lib/systemd/system, the D-Bus policy to /usr/share/dbus-1/system.d,
the group file to /usr/lib/sysusers.d, gnss-bridged.conf to /etc and the
GeoClue drop-in to /etc/geoclue/conf.d.

## Usage

- `gnss-bridged run` is the daemon (needs root for its socket, for now). It
  serves positions as NMEA (GGA, RMC) on /run/gnss-bridged/nmea.sock (group
  geoclue, mode 0660), counts each connection as a reader, and runs the
  engine only while there is one: unlocked, registered, given the time,
  session started; stopped and locked again 10 s after the last reader
  goes, unless a reader comes back in that time. It gives the engine XTRA
  when it asks: the kept /var/lib/gnss-bridged/xtra.bin if under a day old,
  else a fresh download. It sums the session up in its log every 30 s until
  the first fix and every 5 minutes after it (satellites heard by system,
  strongest signal, satellites used, accuracy; never a position). GeoClue
  connects to the socket only while its NMEA source is in use.
- Droidloom: the daemon also takes the name `org.dmail` on the system bus
  and serves dmail's `org.dmail.Location1` there. Each bus name that calls
  Start counts as a reader until it calls Stop or leaves the bus; the
  properties carry the state, the fix, its accuracies and the satellite
  list, as dmail's do. packaging/dbus/gnss-bridged.conf (dmail's policy)
  lets root own the name and group `dmail` call it;
  packaging/gnss-bridged.sysusers makes the group.
- `gnss-bridged lock` locks the engine, should a test session be cut off.
- `gnss-bridged.service` starts the daemon at boot. It first asks
  `gnss-bridged should-start`, which answers the settings' autostart: with
  autostart off, the service does not start, not even by hand
  (`gnss-bridged run` still works directly).
- `gnss-bridged probe` finds the modem's location service (QMI service 16)
  and reads the engine lock (every field), the operation mode and the
  predicted-orbit (XTRA) data the engine holds. It changes nothing on the
  modem.
- `gnss-bridged test-session [--client-type 1|3] [--xtra DIR] [MINUTES]`
  unlocks the engine, registers for reports as client type 1 (or 3), runs
  one session for up to MINUTES (default 10), prints what the engine
  reports every 15 s (never a position), then stops the session and locks
  the engine again. `--xtra DIR` gives the engine XTRA data, kept in DIR.
- Settings come from /etc/gnss-bridged.conf (packaging/gnss-bridged.conf
  lists every setting with its default);
  packaging/geoclue/50-gnss-bridged.conf points GeoClue at the socket.

## Privacy

- The daemon never logs or prints a position.
- XTRA downloads contact Qualcomm's servers (xtracloud.net) about once a
  day, so Qualcomm sees the phone's IP address. The `xtra` setting turns
  the downloads off, and the servers can be changed to a mirror.
- Positions on Location1 do not go through GeoClue's per-app permissions:
  membership of group `dmail` is the only gate, and nobody is in it by
  default. Inside Droidloom, Android's own permissions apply.

## Known limits

1. GeoClue reports an accuracy of 0, 1 or 3 m: it derives the accuracy from
   the NMEA HDOP value with a fixed table, and reads no GST sentence.
2. After a modem restart, the engine stays off until the readers reconnect.
3. It takes dmail's bus name `org.dmail`, so it cannot run alongside dmail,
   and is not intended (or needed) if you run Denial's dmail already, which
   has its own service to feed locations to Droidloom.
4. It needs root (for the moment).
5. Qualcomm only so far, as client type 1: the tested modem (on SM8650)
   refuses type 3.

## Build

Rust 1.88 or later:

    cargo build --release

The program is then `target/release/gnss-bridged`.

## Origin and licence

The location code is built on phonewave's dmail
(https://github.com/denialwm/phonewave, services/modem/dmail), which is MIT
licensed ("Copyright (c) 2026 Phonewave contributors"). Every file built
from it keeps that notice and says so: src/qrtr.rs, src/qmi.rs,
src/location.rs and src/xtra.rs are dmail's files, copied unchanged from
phonewave commit f4a20ad with a header saying so; src/nmea.rs and
src/bus.rs are dmail's with the changes their headers state;
packaging/dbus/gnss-bridged.conf and packaging/gnss-bridged.sysusers are
dmail's policy and group line. dmail's licence text is in
LICENSES/MIT-phonewave.txt.

The 10 s grace period before the engine stops follows titan2-gnss
(https://github.com/Serlk/titan2-gnss).

This project as a whole is licensed under the GNU General Public License,
version 3 or (at your option) any later version (GPL-3.0-or-later); see
LICENSE.

## Authors

Störm (spoorun) assisted by Claude.
