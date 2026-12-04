// gnss-bridged: bridges a GNSS engine to GeoClue and Droidloom (gnss-linux-bridge).
// Copyright (C) 2026 Störm (spoorun) and the gnss-linux-bridge contributors.
// SPDX-License-Identifier: GPL-3.0-or-later
//
// The engine handling follows phonewave dmail's daemon.rs (start_gnss,
// stop_gnss, lock_gnss, refresh_xtra; commit f4a20ad, MIT), and
// fetch_xtra follows dmail's xtra::download with the servers from the
// settings.

//! `gnss-bridged run`: the engine runs while anyone reads positions. Readers
//! are GeoClue's NMEA source on the socket, and callers of Location1's
//! Start on the system bus (Droidloom). No position is ever logged.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use async_channel::{Receiver, Sender};
use async_executor::{LocalExecutor, Task};
use async_io::Timer;
use futures_lite::future;

use crate::bus::{self, Bus, BusEvent, LocationProps};
use crate::loc_extra;
use crate::location;
use crate::nmea::{self, Feed, ReaderEvent};
use crate::qmi::{Client, Message, service};
use crate::qrtr::{self, Addr};
use crate::settings::Settings;
use crate::xtra;

/// Where the XTRA file is kept.
pub const STATE_DIR: &str = "/var/lib/gnss-bridged";
/// dmail's session id.
const SESSION: u8 = 1;
/// After a failed XTRA download, the next try waits this long.
const XTRA_RETRY: Duration = Duration::from_secs(3600);
/// The engine keeps running this long after the last reader leaves, so a
/// reader that stops and starts again at once (Android in Droidloom did,
/// 4 December 2026) does not restart it; as titan2-gnss does (Störm, answer
/// 525).
const GRACE: Duration = Duration::from_secs(10);
/// How often a running session is summed up in the log (satellites heard,
/// used, accuracy; never a position): before the first fix, and after it.
const SUMMARY_SEARCHING: Duration = Duration::from_secs(30);
const SUMMARY_FIXED: Duration = Duration::from_secs(300);
const DOWNLOAD_TIMEOUT: &str = "30";
const MAX_SIZE: &str = "1048576";

static STOP: AtomicBool = AtomicBool::new(false);

fn log(what: impl std::fmt::Display) {
    eprintln!("gnss-bridged: {what}");
}

enum Event {
    Reader(ReaderEvent),
    Bus(BusEvent),
    Gnss(Message),
    GnssClosed,
    Xtra(Result<Vec<u8>, String>),
}

struct Session {
    client: Rc<Client>,
    _forward: Task<()>,
    first_fix: bool,
    /// The last fix's satellites used and accuracy (metres, 68%).
    last_used: u32,
    last_accuracy: Option<f64>,
    last_summary: Instant,
    status: Option<u32>,
    started: Instant,
    /// The engine's last satellite list, and the signals its last fix used.
    satellites: Vec<location::Satellite>,
    used: Vec<(u16, u64)>,
}

/// Who reads positions: a connection to the NMEA socket (GeoClue), or a
/// bus name that called Location1's Start (Droidloom).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Reader {
    Nmea(u64),
    Bus(String),
}

struct Daemon {
    settings: Settings,
    ex: Rc<LocalExecutor<'static>>,
    tx: Sender<Event>,
    feed: Option<Feed>,
    bus: Option<Bus>,
    readers: HashSet<Reader>,
    session: Option<Session>,
    xtra_busy: bool,
    xtra_failed: Option<Instant>,
    /// When the engine stops, the last reader having left.
    stop_at: Option<Instant>,
}

pub fn run(settings: Settings) -> ExitCode {
    catch_signals();
    let ex = Rc::new(LocalExecutor::new());
    let ex2 = ex.clone();
    async_io::block_on(ex.run(async move { main_loop(settings, ex2).await }))
}

async fn main_loop(settings: Settings, ex: Rc<LocalExecutor<'static>>) -> ExitCode {
    describe(&settings);
    if !settings.gnss {
        log("GNSS is off in the settings: nothing to do");
        return ExitCode::SUCCESS;
    }
    let addr = match wait_for_loc().await {
        Ok(Some(addr)) => addr,
        Ok(None) => return ExitCode::SUCCESS,
        Err(()) => return ExitCode::FAILURE,
    };
    lock_if_left_unlocked(addr).await;

    let (tx, rx): (Sender<Event>, Receiver<Event>) = async_channel::unbounded();
    let mut d = Daemon {
        settings,
        ex: ex.clone(),
        tx: tx.clone(),
        feed: None,
        bus: None,
        readers: HashSet::new(),
        session: None,
        xtra_busy: false,
        xtra_failed: None,
        stop_at: None,
    };

    if d.settings.geoclue {
        let socket = d.settings.socket.clone();
        if let Some(dir) = socket.parent()
            && let Err(e) = std::fs::create_dir_all(dir)
        {
            log(format!("{}: {e}", dir.display()));
        }
        let (rtx, rrx) = async_channel::unbounded::<ReaderEvent>();
        d.feed = nmea::serve(&ex, &socket, rtx);
        let tx2 = tx.clone();
        ex.spawn(async move {
            while let Ok(e) = rrx.recv().await {
                if tx2.send(Event::Reader(e)).await.is_err() {
                    return;
                }
            }
        })
        .detach();
        if d.feed.is_none() {
            log("no NMEA socket: GeoClue cannot read positions");
        }
    }
    if d.settings.droidloom {
        let (btx, brx) = async_channel::unbounded::<BusEvent>();
        match Bus::serve(&ex, btx, "off").await {
            Ok(b) => {
                log(format!(
                    "serving {} on {} at {} (Droidloom)",
                    "org.dmail.Location1",
                    bus::NAME,
                    bus::PATH
                ));
                d.bus = Some(b);
                let tx2 = tx.clone();
                ex.spawn(async move {
                    while let Ok(e) = brx.recv().await {
                        if tx2.send(Event::Bus(e)).await.is_err() {
                            return;
                        }
                    }
                })
                .detach();
            }
            Err(e) => log(format!(
                "no Location1 on the system bus, so Droidloom cannot read positions: {e}"
            )),
        }
    }
    if d.feed.is_none() && d.bus.is_none() {
        log("nothing can read positions: stopping");
        return ExitCode::FAILURE;
    }

    log("ready; the engine runs while anyone reads positions");
    loop {
        if STOP.load(Ordering::Relaxed) {
            log("stopping (signal)");
            break;
        }
        let tick = async {
            Timer::after(Duration::from_secs(1)).await;
            None
        };
        let ev = future::or(async { rx.recv().await.ok() }, tick).await;
        if let Some(ev) = ev {
            d.on_event(ev).await;
        }
        d.summarise();
        if d.stop_at.is_some_and(|at| Instant::now() >= at) {
            d.stop_at = None;
            if d.readers.is_empty() {
                d.stop_engine().await;
            }
        }
    }
    d.stop_engine().await;
    if d.settings.geoclue {
        let _ = std::fs::remove_file(&d.settings.socket);
    }
    ExitCode::SUCCESS
}

fn describe(s: &Settings) {
    let on = |b: bool| if b { "on" } else { "off" };
    log(format!(
        "settings: GNSS {}, client type {}, XTRA {} ({} servers), GeoClue feed {} ({}), \
         Droidloom feed {}, starting position from beaconDB {} (not written yet), \
         start at boot {} (applies once the service is installed)",
        on(s.gnss),
        s.client_type,
        on(s.xtra),
        s.xtra_servers.len(),
        on(s.geoclue),
        s.socket.display(),
        on(s.droidloom),
        on(s.start_position),
        on(s.autostart)
    ));
}

/// The location service's address, waiting for the modem if need be. None
/// if a signal came first; Err (logged) if QRTR cannot be used.
async fn wait_for_loc() -> Result<Option<Addr>, ()> {
    let mut said = false;
    loop {
        if STOP.load(Ordering::Relaxed) {
            return Ok(None);
        }
        match qrtr::find(service::LOC).await {
            Ok(Some(svc)) => {
                log(format!(
                    "location service: version {}, node {}, port {}",
                    svc.version, svc.addr.node, svc.addr.port
                ));
                return Ok(Some(svc.addr));
            }
            Ok(None) if !said => {
                log("waiting for the modem's location service");
                said = true;
            }
            Ok(None) => {}
            Err(e) => {
                log(format!("QRTR lookup: {e}"));
                return Err(());
            }
        }
        Timer::after(Duration::from_secs(5)).await;
    }
}

/// dmail's lock_gnss with if_needed: an engine left unlocked with nobody
/// using it is locked.
async fn lock_if_left_unlocked(addr: Addr) {
    let Ok(ctl) = Client::new(addr) else {
        return;
    };
    match location::engine_lock(&ctl).await {
        Ok(location::LOCK_ALL) => {}
        Ok(_) => match location::set_engine_lock(&ctl, location::LOCK_ALL).await {
            Ok(()) => log("locked the engine, which was left unlocked"),
            Err(e) => log(format!("locking the engine: {e}")),
        },
        Err(e) => log(format!("reading the engine lock: {e}")),
    }
}

impl Daemon {
    async fn on_event(&mut self, ev: Event) {
        match ev {
            Event::Reader(ReaderEvent::Came(id)) => {
                self.readers.insert(Reader::Nmea(id));
                log(format!(
                    "reader {id} came (GeoClue's NMEA source); {} now",
                    self.readers.len()
                ));
                self.keep_running();
                if self.session.is_none() {
                    let _ = self.start_engine().await;
                }
            }
            Event::Reader(ReaderEvent::Went(id)) => {
                self.reader_went(Reader::Nmea(id)).await;
            }
            Event::Bus(BusEvent::Start(name, reply)) => {
                let added = self.readers.insert(Reader::Bus(name.clone()));
                if added {
                    log(format!(
                        "bus client {name} asked to start (Location1); {} readers now",
                        self.readers.len()
                    ));
                }
                self.keep_running();
                let mut answer = Ok(());
                if self.session.is_none()
                    && let Err(e) = self.start_engine().await
                {
                    if added {
                        self.readers.remove(&Reader::Bus(name));
                    }
                    answer = Err(bus::Error::Failed(e));
                }
                let _ = reply.try_send(answer);
            }
            Event::Bus(BusEvent::Stop(name, reply)) => {
                self.reader_went(Reader::Bus(name)).await;
                let _ = reply.try_send(Ok(()));
            }
            Event::Bus(BusEvent::NameLost(name)) => {
                if self.readers.contains(&Reader::Bus(name.clone())) {
                    self.reader_went(Reader::Bus(name)).await;
                }
            }
            Event::Gnss(msg) => self.on_gnss(msg).await,
            Event::GnssClosed => {
                log("the session's QMI socket closed (modem restart?)");
                self.session = None;
                self.publish(|p| *p = LocationProps::with_state("unavailable"));
            }
            Event::Xtra(result) => {
                self.xtra_busy = false;
                match result {
                    Ok(data) => {
                        log(format!("XTRA file downloaded, {} KiB", data.len() / 1024));
                        if self.session.is_some() {
                            self.give_orbits(&data).await;
                        }
                    }
                    Err(e) => {
                        log(format!("XTRA download: {e}"));
                        self.xtra_failed = Some(Instant::now());
                    }
                }
            }
        }
    }

    /// A reader left: the engine stops GRACE after the last one, unless a
    /// reader comes in the meantime.
    async fn reader_went(&mut self, reader: Reader) {
        if !self.readers.remove(&reader) {
            return;
        }
        let who = match &reader {
            Reader::Nmea(id) => format!("reader {id}"),
            Reader::Bus(name) => format!("bus client {name}"),
        };
        log(format!("{who} went; {} left", self.readers.len()));
        if self.readers.is_empty() && self.session.is_some() {
            log(format!(
                "the engine stops in {} s unless a reader comes",
                GRACE.as_secs()
            ));
            self.stop_at = Some(Instant::now() + GRACE);
        }
    }

    /// Sums up the running session in the log every SUMMARY_SEARCHING
    /// before the first fix and every SUMMARY_FIXED after it.
    fn summarise(&mut self) {
        let Some(s) = &mut self.session else {
            return;
        };
        let every = if s.first_fix {
            SUMMARY_FIXED
        } else {
            SUMMARY_SEARCHING
        };
        if s.last_summary.elapsed() < every {
            return;
        }
        s.last_summary = Instant::now();
        let heard = heard(&s.satellites);
        if s.first_fix {
            log(format!(
                "after {} s: used {}, accuracy {}; {heard}",
                s.started.elapsed().as_secs(),
                s.last_used,
                s.last_accuracy
                    .map_or("unknown".into(), |a| format!("±{a:.0} m"))
            ));
        } else {
            log(format!(
                "searching for {} s: {heard}",
                s.started.elapsed().as_secs()
            ));
        }
    }

    /// A reader came: a pending stop is called off.
    fn keep_running(&mut self) {
        if self.stop_at.take().is_some() && self.session.is_some() {
            log("a reader came in time: the engine keeps running");
        }
    }

    /// Changes Location1's properties, where it is served.
    fn publish(&self, change: impl FnOnce(&mut LocationProps)) {
        if let Some(b) = &self.bus {
            b.update_location(change);
        }
    }

    /// dmail's start_gnss: unlock, register, give the time, start. The
    /// error is logged and returned, for Location1's Start.
    async fn start_engine(&mut self) -> Result<(), String> {
        let Some(addr) = find_now().await else {
            return Err("the modem's location service is not listed now".into());
        };
        let started = async {
            let ctl = Client::new(addr).map_err(|e| format!("QMI client: {e}"))?;
            location::set_engine_lock(&ctl, location::LOCK_NONE)
                .await
                .map_err(|e| format!("unlocking the engine: {e}"))?;
            let client = Rc::new(Client::new(addr).map_err(|e| format!("QMI client: {e}"))?);
            loc_extra::register_as(&client, self.settings.client_type, loc_extra::CLIENT_ID)
                .await
                .map_err(|e| format!("registering for reports: {e}"))?;
            match location::inject_time(&ctl).await {
                Ok(true) => log("gave the engine the time"),
                Ok(false) => log("the clock is not synchronised: no time for the engine"),
                Err(e) => log(format!("giving the time: {e}")),
            }
            location::start(&client, SESSION)
                .await
                .map_err(|e| format!("starting the session: {e}"))?;
            Ok::<_, String>(client)
        };
        match started.await {
            Ok(client) => {
                let forward = forward(&self.ex, client.clone(), self.tx.clone());
                self.session = Some(Session {
                    client,
                    _forward: forward,
                    first_fix: false,
                    last_used: 0,
                    last_accuracy: None,
                    last_summary: Instant::now(),
                    status: None,
                    started: Instant::now(),
                    satellites: Vec::new(),
                    used: Vec::new(),
                });
                log("engine on");
                self.publish(|p| *p = LocationProps::with_state("searching"));
                Ok(())
            }
            Err(e) => {
                log(&e);
                lock(addr).await;
                Err(e)
            }
        }
    }

    /// dmail's stop_gnss: stop the session, close its client, lock.
    async fn stop_engine(&mut self) {
        let Some(s) = self.session.take() else {
            return;
        };
        if let Err(e) = location::stop(&s.client, SESSION).await {
            log(format!("stopping the session: {e}"));
        }
        drop(s);
        if let Some(addr) = find_now().await {
            lock(addr).await;
        }
        log("engine off");
        self.publish(|p| *p = LocationProps::with_state("off"));
    }

    async fn on_gnss(&mut self, msg: Message) {
        match msg.id {
            location::POSITION_REPORT => {
                let Some(r) = location::parse_report(&msg) else {
                    return;
                };
                let Some(s) = &mut self.session else {
                    return;
                };
                if s.status != Some(r.status) {
                    log(format!("engine: {}", location::status_name(r.status)));
                    s.status = Some(r.status);
                }
                if r.is_fix() {
                    s.last_used = r.used;
                    s.last_accuracy = r.accuracy.map(|a| f64::from(a) * bus::to_68(r.confidence));
                    if !s.first_fix {
                        s.first_fix = true;
                        log(format!(
                            "first fix after {} s, {} satellites used",
                            s.started.elapsed().as_secs(),
                            r.used
                        ));
                    }
                    if let Some(feed) = &self.feed {
                        feed.send(&r);
                    }
                    if let Some(fix) = bus::bus_fix(&r, unix_now_ms())
                        && let Some(b) = &self.bus
                    {
                        s.used = r.used_signals.clone();
                        let satellites = bus::bus_satellites(&s.satellites, &s.used);
                        b.update_location(|p| {
                            p.state = "fixed".into();
                            p.fix = Some(fix);
                            p.satellites_used = r.used;
                            p.satellites = satellites;
                        });
                    }
                }
            }
            location::SATELLITES => {
                let Some(s) = &mut self.session else {
                    return;
                };
                if let Some(list) = location::parse_satellites(&msg) {
                    s.satellites = list;
                    if let Some(b) = &self.bus {
                        let tracked = location::tracked(&s.satellites);
                        let satellites = bus::bus_satellites(&s.satellites, &s.used);
                        b.update_location(|p| {
                            p.satellites_tracked = tracked;
                            p.satellites = satellites;
                        });
                    }
                }
            }
            location::INJECT_TIME_WANTED => {
                if let Some(addr) = find_now().await
                    && let Ok(ctl) = Client::new(addr)
                {
                    match location::inject_time(&ctl).await {
                        Ok(true) => log("gave the engine the time it asked for"),
                        Ok(false) => {}
                        Err(e) => log(format!("giving the time: {e}")),
                    }
                }
            }
            // Given when the engine asks: right after the start it was
            // refused on the Xperia 1 VI (QMI error 0x0001, 4 December 2026).
            location::XTRA_WANTED => self.refresh_xtra().await,
            _ => {}
        }
    }

    async fn refresh_xtra(&mut self) {
        if !self.settings.xtra {
            log("the engine asks for XTRA; XTRA is off in the settings");
            return;
        }
        if self.xtra_busy {
            return;
        }
        if self.xtra_failed.is_some_and(|at| at.elapsed() < XTRA_RETRY) {
            return;
        }
        let dir = PathBuf::from(STATE_DIR);
        if let Some(data) = xtra::fresh(&dir) {
            log(format!(
                "the engine asks for XTRA: giving the kept file ({} KiB)",
                data.len() / 1024
            ));
            self.give_orbits(&data).await;
            return;
        }
        log("the engine asks for XTRA: downloading");
        self.xtra_busy = true;
        let servers = self.settings.xtra_servers.clone();
        let tx = self.tx.clone();
        let (done_tx, done_rx) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let _ = done_tx.send_blocking(fetch_xtra(&dir, &servers));
        });
        self.ex
            .spawn(async move {
                if let Ok(result) = done_rx.recv().await {
                    let _ = tx.send(Event::Xtra(result)).await;
                }
            })
            .detach();
    }

    async fn give_orbits(&self, data: &[u8]) {
        let Some(addr) = find_now().await else {
            return;
        };
        let Ok(ctl) = Client::new(addr) else {
            return;
        };
        if let Err(e) = location::inject_xtra(&ctl, data).await {
            log(format!("giving XTRA: {e}"));
            return;
        }
        match location::xtra_validity(&ctl).await {
            Ok(Some((start, hours))) => {
                let ago = unix_now().saturating_sub(start) / 3600;
                log(format!(
                    "gave XTRA: it covers {hours} h, starting {ago} h ago"
                ));
            }
            Ok(None) => log("gave XTRA, but the engine reports none"),
            Err(e) => log(format!("gave XTRA; reading what it covers: {e}")),
        }
    }
}

/// Satellites heard, by system, and the strongest signal: one log phrase.
fn heard(satellites: &[location::Satellite]) -> String {
    let mut seen: Vec<(u32, u16)> = Vec::new();
    let mut by_system: Vec<(&str, u32)> = Vec::new();
    for s in satellites.iter().filter(|s| s.tracked) {
        if seen.contains(&(s.system, s.id)) {
            continue;
        }
        seen.push((s.system, s.id));
        let name = location::system_name(s.system).unwrap_or("other");
        match by_system.iter_mut().find(|(n, _)| *n == name) {
            Some((_, c)) => *c += 1,
            None => by_system.push((name, 1)),
        }
    }
    let best = satellites
        .iter()
        .filter(|s| s.tracked)
        .filter_map(|s| s.cn0)
        .fold(None, |b: Option<f32>, v| Some(b.map_or(v, |b| b.max(v))));
    let systems = by_system
        .iter()
        .map(|(n, c)| format!("{n} {c}"))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "heard {}{}; strongest {}",
        seen.len(),
        if systems.is_empty() {
            String::new()
        } else {
            format!(" ({systems})")
        },
        best.map_or("none".into(), |v| format!("{v:.0} dB-Hz"))
    )
}

/// The service's address now, logged if missing.
async fn find_now() -> Option<Addr> {
    match qrtr::find(service::LOC).await {
        Ok(Some(svc)) => Some(svc.addr),
        Ok(None) => {
            log("the modem's location service is not listed now");
            None
        }
        Err(e) => {
            log(format!("QRTR lookup: {e}"));
            None
        }
    }
}

async fn lock(addr: Addr) {
    match Client::new(addr) {
        Ok(ctl) => {
            if let Err(e) = location::set_engine_lock(&ctl, location::LOCK_ALL).await {
                log(format!("locking the engine: {e}"));
            }
        }
        Err(e) => log(format!("QMI client: {e}")),
    }
}

/// Passes the session's reports on, as dmail's forward_gnss.
fn forward(ex: &LocalExecutor<'static>, client: Rc<Client>, tx: Sender<Event>) -> Task<()> {
    ex.spawn(async move {
        loop {
            match client.indication().await {
                Ok(msg) => {
                    if tx.send(Event::Gnss(msg)).await.is_err() {
                        return;
                    }
                }
                Err(_) => {
                    let _ = tx.send(Event::GnssClosed).await;
                    return;
                }
            }
        }
    })
}

/// Fetches the XTRA file with curl from the first of `servers` that answers
/// and keeps it in `dir` (dmail's xtra::download, with the servers from the
/// settings). Blocks: run it off the daemon's thread.
fn fetch_xtra(dir: &Path, servers: &[String]) -> Result<Vec<u8>, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = xtra::path(dir);
    let partial = path.with_extension("bin.part");
    let mut failures = Vec::new();
    for url in servers {
        let out = Command::new("curl")
            .args(["--fail", "--silent", "--show-error", "--location"])
            .args(["--max-time", DOWNLOAD_TIMEOUT, "--max-filesize", MAX_SIZE])
            .arg("--output")
            .arg(&partial)
            .arg(url)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("curl: {e}"))?;
        if out.status.success() {
            let data =
                std::fs::read(&partial).map_err(|e| format!("{}: {e}", partial.display()))?;
            if data.is_empty() {
                failures.push(format!("{url}: empty"));
                continue;
            }
            std::fs::rename(&partial, &path).map_err(|e| format!("{}: {e}", path.display()))?;
            return Ok(data);
        }
        failures.push(format!(
            "{url}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let _ = std::fs::remove_file(&partial);
    Err(failures.join("; "))
}

fn unix_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

extern "C" fn on_signal(_: libc::c_int) {
    STOP.store(true, Ordering::Relaxed);
}

fn catch_signals() {
    // SAFETY: the handler only stores to an atomic, which is
    // async-signal-safe; sa is fully initialised before use.
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
        sa.sa_flags = libc::SA_RESTART;
        libc::sigemptyset(&mut sa.sa_mask);
        for sig in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
            libc::sigaction(sig, &sa, std::ptr::null_mut());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sat(system: u32, id: u16, tracked: bool, cn0: Option<f32>) -> location::Satellite {
        location::Satellite {
            system,
            id,
            tracked,
            ephemeris: false,
            almanac: false,
            elevation: None,
            azimuth: None,
            cn0,
            channel: None,
            signal: 0,
        }
    }

    #[test]
    fn heard_counts_each_tracked_satellite_once() {
        let list = [
            sat(1, 5, true, Some(31.0)),
            sat(1, 5, true, Some(24.0)), // a second signal of the same one
            sat(5, 3, true, Some(28.0)),
            sat(2, 301, false, Some(40.0)), // not tracked
        ];
        assert_eq!(
            heard(&list),
            format!(
                "heard 2 ({} 1, {} 1); strongest 31 dB-Hz",
                location::system_name(1).unwrap(),
                location::system_name(5).unwrap()
            )
        );
        assert_eq!(heard(&[]), "heard 0; strongest none");
    }
}
