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
devices in general. Eventually it should have a backend for each type of GNSS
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
9. [x] ~~Keep the engine running for 10 s after the last reader leaves
   (grace period), so apps that stop and start again at once do not restart
   it~~
10. [x] ~~Settings file with switches for the GNSS engine, XTRA (and its
    servers), the GeoClue feed, the Droidloom feed and starting at boot~~
11. [x] ~~systemd service and Arch Linux package~~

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

1. [ ] Share positions over a chosen local network as NMEA over TCP (off by
   default; no password or encryption, so anyone on that network could read
   the position)
2. [ ] Announce that share through Avahi (so a laptop or tablet on the
   network finds it without setting anything up)
3. [ ] Packages for:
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

## Build and install

gnss-bridged is written in Rust and is built with Cargo, Rust's build tool:
Rust 1.88 or later. Both options below build in a hidden folder under
~/.cache, not in the home folder itself. Installing needs root.

### Option 1: build from Git (any distribution)

1. Fetch the source into a hidden build folder (needs git):

       git clone https://github.com/spoorun/gnss-linux-bridge ~/.cache/gnss-linux-bridge
       cd ~/.cache/gnss-linux-bridge

2. Build it:

       cargo build --release

3. Install the program and its files:

       sudo install -Dm0755 target/release/gnss-bridged -t /usr/bin/
       sudo install -Dm0644 packaging/gnss-bridged.service -t /usr/lib/systemd/system/
       sudo install -Dm0644 packaging/gnss-bridged.sysusers /usr/lib/sysusers.d/gnss-bridged.conf
       sudo install -Dm0644 packaging/dbus/gnss-bridged.conf -t /usr/share/dbus-1/system.d/
       sudo install -Dm0644 packaging/gnss-bridged.conf -t /etc/
       sudo install -Dm0644 packaging/geoclue/50-gnss-bridged.conf -t /etc/geoclue/conf.d/

4. Create the group `dmail` and have D-Bus read the new policy:

       sudo systemd-sysusers
       sudo systemctl reload dbus

### Option 2: build from the Arch Linux PKGBUILD

The PKGBUILD (Arch's build file) is in the Xperia 1 VI port's repository:
packages/arch/gnss-bridged/PKGBUILD in
https://github.com/spoorun/xperia1vi-linux-port.

1. Make a hidden build folder and download the PKGBUILD into it:

       mkdir -p ~/.cache/gnss-bridged-pkg && cd ~/.cache/gnss-bridged-pkg
       curl -fsSLo PKGBUILD https://raw.githubusercontent.com/spoorun/xperia1vi-linux-port/main/packages/arch/gnss-bridged/PKGBUILD

2. Build and install the package (makepkg fetches git and rust if they are
   missing, and asks for your password to install):

       makepkg -si

### After installing (both options)

1. Restart GeoClue, so that it reads the new drop-in:

       sudo systemctl try-restart geoclue.service

2. Start the service, and start it at every boot:

       sudo systemctl enable --now gnss-bridged.service

3. Check that it is ready:

       sudo journalctl -b -u gnss-bridged.service

4. For Droidloom: add your user to group `dmail`, then log out and in
   again:

       sudo usermod -aG dmail "$USER"

5. Try it: open a map app, or ask GeoClue directly:

       /usr/lib/geoclue-2.0/demos/where-am-i -a 8 -t 60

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

Copyright (C) 2026 Störm (spoorun) and the gnss-linux-bridge contributors.

This project as a whole is licensed under the GNU General Public License,
version 3 or (at your option) any later version (GPL-3.0-or-later); see
LICENSE.

This program is distributed in the hope that it will be useful, but WITHOUT
ANY WARRANTY; without even the implied warranty of MERCHANTABILITY or FITNESS
FOR A PARTICULAR PURPOSE. See the GNU General Public License for more
details.

## Authors

Störm (spoorun), including assistance from Claude.
