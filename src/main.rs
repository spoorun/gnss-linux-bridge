// gnss-bridged: bridges a GNSS engine to GeoClue and Droidloom (gnss-linux-bridge).
// Copyright (C) 2026 Störm (spoorun) and the gnss-linux-bridge contributors.
// SPDX-License-Identifier: GPL-3.0-or-later
//
// This program is free software: you can redistribute it and/or modify it
// under the terms of the GNU General Public License as published by the Free
// Software Foundation, either version 3 of the License, or (at your option)
// any later version. See LICENSE.
//
// The test session follows phonewave dmail's start_gnss, stop_gnss and
// lock_gnss (services/modem/dmail/src/daemon.rs, commit f4a20ad; MIT, see
// LICENSES/MIT-phonewave.txt), and to_68 below is dmail's function.

//! `run` is the daemon. The other commands bring the modem's GNSS engine up
//! and check it: `probe` reads its state, `test-session` runs one session
//! and prints how it goes (never a position), `lock` locks the engine;
//! `should-start` answers the settings' autostart for the service.

use std::io::Write;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use async_io::Timer;
use futures_lite::future;

use gnss_bridged::daemon;
use gnss_bridged::loc_extra;
use gnss_bridged::location::{self, Report, Satellite};
use gnss_bridged::qmi::{Client, Message, service};
use gnss_bridged::qrtr::{self, Addr};
use gnss_bridged::settings;
use gnss_bridged::xtra;

const USAGE: &str = "usage: gnss-bridged run [--settings FILE]
       gnss-bridged should-start [--settings FILE]
       gnss-bridged probe
       gnss-bridged test-session [--client-type 1|3] [--xtra DIR] [MINUTES]
       gnss-bridged lock

probe         find the modem's location service (QMI service 16) and read
              the engine lock (every field), the operation mode and the
              predicted-orbit (XTRA) data the engine holds. Read-only.
test-session  unlock the engine, register for reports as the given client
              type (1, application framework, as Qualcomm's own HAL does,
              by default; 3, privileged) with the client string \"HAL\",
              give the engine the time, run one session for up to MINUTES
              (default 10; Ctrl+C ends it sooner), print what the engine
              reports without any position, then stop the session and lock
              the engine again. With --xtra, predicted orbits (XTRA) are
              given too: the file kept in DIR if under a day old, else one
              downloaded with curl from Qualcomm's servers
              (path1-3.xtracloud.net, as dmail) and kept there.
lock          lock the engine (if a test session was cut off).
run           the daemon: serve positions as NMEA on the socket GeoClue
              reads (/run/gnss-bridged/nmea.sock) and Location1 at
              org.dmail on the system bus (Droidloom), run the engine
              while anyone reads, give it XTRA when it asks. Settings from
              /etc/gnss-bridged.conf (or FILE); defaults if there is none.
              Needs root for the socket and the bus name.
should-start  exit 0 if the settings say to start at boot, else 1.";

/// dmail's session id.
const SESSION: u8 = 1;
/// How often the test session prints a summary line.
const EVERY: Duration = Duration::from_secs(15);

/// Set by SIGINT, SIGTERM or SIGHUP, so the session ends cleanly and the
/// engine is locked again, also when the SSH connection drops.
static STOP: AtomicBool = AtomicBool::new(false);

/// Prints a line, ignoring a closed terminal, so a dropped SSH connection
/// cannot stop the program before it locks the engine.
macro_rules! say {
    ($($arg:tt)*) => {{
        let _ = writeln!(std::io::stdout(), $($arg)*);
    }};
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["run"] => run(settings::PATH),
        ["run", "--settings", file] => run(file),
        ["should-start"] => should_start(settings::PATH),
        ["should-start", "--settings", file] => should_start(file),
        ["probe"] => async_io::block_on(probe()),
        ["test-session", rest @ ..] => match session_args(rest) {
            Some(a) => async_io::block_on(test_session(a)),
            None => usage(),
        },
        ["lock"] => async_io::block_on(lock()),
        _ => usage(),
    }
}

#[derive(Debug, PartialEq)]
struct SessionArgs {
    client_type: u32,
    xtra_dir: Option<std::path::PathBuf>,
    minutes: u64,
}

/// `[--client-type 1|3] [--xtra DIR] [MINUTES]`, options in any order.
fn session_args(mut rest: &[&str]) -> Option<SessionArgs> {
    let mut a = SessionArgs {
        client_type: 1,
        xtra_dir: None,
        minutes: 10,
    };
    let mut minutes = None;
    loop {
        rest = match rest {
            [] => break,
            ["--client-type", t, more @ ..] => {
                a.client_type = match *t {
                    "1" => 1,
                    "3" => 3,
                    _ => return None,
                };
                more
            }
            ["--xtra", dir, more @ ..] => {
                a.xtra_dir = Some(dir.into());
                more
            }
            [m, more @ ..] if minutes.is_none() => {
                minutes = Some(m.parse::<u64>().ok().filter(|m| (1..=60).contains(m))?);
                more
            }
            _ => return None,
        };
    }
    if let Some(m) = minutes {
        a.minutes = m;
    }
    Some(a)
}

fn load_settings(file: &str) -> settings::Settings {
    let (s, warnings) = settings::load(std::path::Path::new(file));
    for w in warnings {
        eprintln!("gnss-bridged: {file}: {w}");
    }
    s
}

fn run(file: &str) -> ExitCode {
    daemon::run(load_settings(file))
}

fn should_start(file: &str) -> ExitCode {
    if load_settings(file).autostart {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}

/// The location service's address, printed; None (also printed) if the
/// modem lists none.
async fn find_loc() -> Option<Addr> {
    match qrtr::find(service::LOC).await {
        Ok(Some(svc)) => {
            say!(
                "location service: version {}, instance {}, node {}, port {}",
                svc.version,
                svc.instance,
                svc.addr.node,
                svc.addr.port
            );
            Some(svc.addr)
        }
        Ok(None) => {
            say!("location service: not listed (the modem offers no QMI service 16 now)");
            None
        }
        Err(e) => {
            say!("location service: QRTR lookup failed: {e}");
            None
        }
    }
}

fn client(addr: Addr) -> Option<Client> {
    Client::new(addr).map_err(|e| say!("QMI client: {e}")).ok()
}

async fn probe() -> ExitCode {
    let Some(addr) = find_loc().await else {
        return ExitCode::FAILURE;
    };
    let Some(loc) = client(addr) else {
        return ExitCode::FAILURE;
    };
    let mut ok = true;

    if !print_lock(&loc, "engine lock").await {
        ok = false;
    }
    match location::operation_mode(&loc).await {
        Ok(mode) => say!("operation mode: {} ({mode})", location::mode_name(mode)),
        Err(e) => {
            say!("operation mode: {e}");
            ok = false;
        }
    }
    match location::xtra_validity(&loc).await {
        Ok(None) => say!("predicted orbits (XTRA): none"),
        Ok(Some((start, hours))) => {
            let ago = unix_now().saturating_sub(start) / 3600;
            say!("predicted orbits (XTRA): {hours} h, starting {ago} h ago");
        }
        Err(e) => {
            say!("predicted orbits (XTRA): {e}");
            ok = false;
        }
    }

    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

async fn lock() -> ExitCode {
    let Some(addr) = find_loc().await else {
        return ExitCode::FAILURE;
    };
    let Some(ctl) = client(addr) else {
        return ExitCode::FAILURE;
    };
    if lock_engine(&ctl).await {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Prints every field of the engine lock reading on one line. Whether it
/// could be read.
async fn print_lock(ctl: &Client, label: &str) -> bool {
    match loc_extra::engine_lock_details(ctl).await {
        Ok(fields) if fields.is_empty() => {
            say!("{label}: (no fields)");
            true
        }
        Ok(fields) => {
            say!("{label}: {}", fields.join("; "));
            true
        }
        Err(e) => {
            say!("{label}: {e}");
            false
        }
    }
}

/// Locks the engine and reads the lock back, at once and again 2 s later.
/// Whether the last reading says locked.
async fn lock_engine(ctl: &Client) -> bool {
    if let Err(e) = location::set_engine_lock(ctl, location::LOCK_ALL).await {
        say!("locking the engine: {e} (run: gnss-bridged lock)");
        return false;
    }
    say!("lock request answered: success");
    print_lock(ctl, "engine lock just after").await;
    Timer::after(Duration::from_secs(2)).await;
    print_lock(ctl, "engine lock 2 s later").await;
    match location::engine_lock(ctl).await {
        Ok(lock) => {
            say!("engine lock now: {} ({lock})", location::lock_name(lock));
            lock == location::LOCK_ALL
        }
        Err(e) => {
            say!("reading the engine lock back: {e}");
            false
        }
    }
}

async fn test_session(a: SessionArgs) -> ExitCode {
    catch_signals();
    // The file first: downloading blocks, and should not hold up a session.
    let orbits = match &a.xtra_dir {
        None => None,
        Some(dir) => match xtra_file(dir) {
            Some(data) => Some(data),
            None => return ExitCode::FAILURE,
        },
    };
    let Some(addr) = find_loc().await else {
        return ExitCode::FAILURE;
    };
    let Some(ctl) = client(addr) else {
        return ExitCode::FAILURE;
    };
    if !print_lock(&ctl, "engine lock before").await {
        return ExitCode::FAILURE;
    }
    if let Err(e) = location::set_engine_lock(&ctl, location::LOCK_NONE).await {
        say!("unlocking the engine: {e}");
        lock_engine(&ctl).await;
        return ExitCode::FAILURE;
    }
    say!("engine unlocked");

    print_lock(&ctl, "engine lock after unlocking").await;

    let ran = run_session(addr, &ctl, a.client_type, orbits.as_deref(), a.minutes).await;
    let locked = lock_engine(&ctl).await;
    if ran && locked {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// What the session has seen so far, for the summary lines.
#[derive(Default)]
struct Seen {
    status: Option<u32>,
    satellites: Vec<Satellite>,
    first_fix: Option<Duration>,
    /// Whether the note that fix session states are no longer printed went out.
    quiet_noted: bool,
    last: Option<Report>,
    best_accuracy: Option<f64>,
    most_used: u32,
    reports: u32,
}

/// Registers, gives the time, starts the session, prints until the time is
/// up or a signal comes, and stops it. Whether it started.
async fn run_session(
    addr: Addr,
    ctl: &Client,
    client_type: u32,
    orbits: Option<&[u8]>,
    minutes: u64,
) -> bool {
    let Some(session) = client(addr) else {
        return false;
    };
    let kind = loc_extra::client_type_name(client_type);
    let id = loc_extra::CLIENT_ID;
    if let Err(e) = loc_extra::register_as(&session, client_type, id).await {
        say!("registering for reports as client type {client_type} ({kind}), string \"{id}\": {e}");
        return false;
    }
    say!("registered for reports as client type {client_type} ({kind}), string \"{id}\"");
    give_time(ctl, "").await;
    if let Err(e) = location::start(&session, SESSION).await {
        say!("starting the session: {e}");
        return false;
    }
    say!("session started: up to {minutes} min, a summary every 15 s; Ctrl+C ends it sooner");
    let mut orbits_given = false;
    if let Some(data) = orbits {
        orbits_given = give_orbits(ctl, data).await;
    }

    let started = Instant::now();
    let end = started + Duration::from_secs(minutes * 60);
    let mut next_line = started + EVERY;
    let mut seen = Seen::default();
    loop {
        if STOP.load(Ordering::Relaxed) {
            say!("stopping early (signal)");
            break;
        }
        let now = Instant::now();
        if now >= end {
            break;
        }
        if now >= next_line {
            summary(&seen, now - started);
            next_line += EVERY;
        }
        let tick = async {
            Timer::after(Duration::from_secs(1)).await;
            None
        };
        let msg = future::or(async { Some(session.indication().await) }, tick).await;
        match msg {
            None => {}
            Some(Err(e)) => {
                say!("QMI socket: {e}");
                break;
            }
            Some(Ok(msg)) => {
                if msg.id == location::XTRA_WANTED {
                    let t = started.elapsed().as_secs();
                    match orbits {
                        None => say!(
                            "{t:>4} s  the engine asks for predicted orbits (XTRA): none given in this test"
                        ),
                        Some(_) if orbits_given => {
                            say!("{t:>4} s  the engine asks for predicted orbits (XTRA) again")
                        }
                        Some(data) => {
                            say!("{t:>4} s  the engine asks for predicted orbits (XTRA)");
                            orbits_given = give_orbits(ctl, data).await;
                        }
                    }
                } else {
                    on_message(ctl, &msg, &mut seen, started.elapsed()).await;
                }
            }
        }
    }
    summary(&seen, started.elapsed());

    if let Err(e) = location::stop(&session, SESSION).await {
        say!("stopping the session: {e}");
    } else {
        say!("session stopped");
    }
    // Closing the client ends whatever the stop left.
    drop(session);

    match seen.first_fix {
        Some(t) => say!(
            "result: first fix after {} s; best accuracy {}; most satellites used {}",
            t.as_secs(),
            seen.best_accuracy
                .map_or("?".into(), |a| format!("±{a:.0} m")),
            seen.most_used
        ),
        None => say!("result: no fix in {} s", started.elapsed().as_secs()),
    }
    true
}

async fn on_message(ctl: &Client, msg: &Message, seen: &mut Seen, t: Duration) {
    match msg.id {
        location::POSITION_REPORT => {
            let Some(r) = location::parse_report(msg) else {
                return;
            };
            seen.reports += 1;
            if seen.status != Some(r.status) {
                say!(
                    "{:>4} s  status: {} ({})",
                    t.as_secs(),
                    location::status_name(r.status),
                    r.status
                );
                seen.status = Some(r.status);
            }
            if r.is_fix() {
                let accuracy = accuracy_68(&r);
                if seen.first_fix.is_none() {
                    seen.first_fix = Some(t);
                    say!(
                        "{:>4} s  first fix: accuracy {}, {} satellites used",
                        t.as_secs(),
                        accuracy.map_or("?".into(), |a| format!("±{a:.0} m")),
                        r.used
                    );
                }
                if let Some(a) = accuracy {
                    seen.best_accuracy = Some(seen.best_accuracy.map_or(a, |b| b.min(a)));
                }
                seen.most_used = seen.most_used.max(r.used);
            }
            seen.last = Some(r);
        }
        location::SATELLITES => {
            if let Some(list) = location::parse_satellites(msg) {
                seen.satellites = list;
            }
        }
        location::INJECT_TIME_WANTED => give_time(ctl, "the engine asks for the time: ").await,
        location::ENGINE_STATE | location::FIX_SESSION_STATE => {
            // After the first fix the engine ends and starts the fix session
            // with every report (seen on the Xperia 1 VI): not printed.
            if msg.id == location::FIX_SESSION_STATE && seen.first_fix.is_some() {
                if !seen.quiet_noted {
                    say!(
                        "{:>4} s  (fix session states change with every report from here; not printed)",
                        t.as_secs()
                    );
                    seen.quiet_noted = true;
                }
                return;
            }
            let what = if msg.id == location::ENGINE_STATE {
                "engine state"
            } else {
                "fix session state"
            };
            let value = msg
                .tlv(0x01)
                .and_then(|v| v.get(..4))
                .map(|b| u32::from_le_bytes(b.try_into().unwrap()));
            match value {
                Some(v) => say!("{:>4} s  {what}: {v}", t.as_secs()),
                None => say!("{:>4} s  {what}: (no value)", t.as_secs()),
            }
        }
        _ => {}
    }
}

/// One summary line: never a position.
fn summary(seen: &Seen, t: Duration) {
    let mut by_system: Vec<(&str, u32)> = Vec::new();
    let mut heard: Vec<(u32, u16)> = Vec::new();
    for s in seen.satellites.iter().filter(|s| s.tracked) {
        if heard.contains(&(s.system, s.id)) {
            continue;
        }
        heard.push((s.system, s.id));
        let name = location::system_name(s.system).unwrap_or("other");
        match by_system.iter_mut().find(|(n, _)| *n == name) {
            Some((_, c)) => *c += 1,
            None => by_system.push((name, 1)),
        }
    }
    let systems = by_system
        .iter()
        .map(|(n, c)| format!("{n} {c}"))
        .collect::<Vec<_>>()
        .join(", ");
    let best_cn0 = seen
        .satellites
        .iter()
        .filter_map(|s| s.cn0)
        .fold(None, |b: Option<f32>, v| Some(b.map_or(v, |b| b.max(v))));
    let (status, used, accuracy) = match &seen.last {
        Some(r) => (
            location::status_name(r.status),
            r.used,
            accuracy_68(r).map_or("-".into(), |a| format!("±{a:.0} m")),
        ),
        None => ("no report yet", 0, "-".into()),
    };
    say!(
        "{:>4} s  {status}; heard {} ({}); best C/N0 {}; used {used}; accuracy {accuracy}; reports {}",
        t.as_secs(),
        location::tracked(&seen.satellites),
        if systems.is_empty() {
            "none".into()
        } else {
            systems
        },
        best_cn0.map_or("-".into(), |v| format!("{v:.0} dB-Hz")),
        seen.reports
    );
}

/// Horizontal accuracy as the radius of 68 %, as GeoClue uses it.
fn accuracy_68(r: &Report) -> Option<f64> {
    r.accuracy.map(|a| f64::from(a) * to_68(r.confidence))
}

/// dmail's to_68: what turns a horizontal radius of `confidence` percent
/// into the radius of 68 %, for a circular normal error.
fn to_68(confidence: Option<u8>) -> f64 {
    confidence.map_or(1.0, |c| {
        let c = f64::from(c) / 100.0;
        ((1.0f64 - 0.68).ln() / (1.0 - c).ln()).sqrt()
    })
}

async fn give_time(ctl: &Client, why: &str) {
    match location::inject_time(ctl).await {
        Ok(true) => say!("{why}gave the engine the time"),
        Ok(false) => say!("{why}the clock is not synchronised: no time given"),
        Err(e) => say!("{why}giving the time: {e}"),
    }
}

/// The XTRA file kept in `dir` if under a day old, else a fresh download
/// kept there. None (printed) if neither works.
fn xtra_file(dir: &std::path::Path) -> Option<Vec<u8>> {
    if let Some(data) = xtra::fresh(dir) {
        say!(
            "predicted orbits file: kept, {} KiB ({})",
            data.len() / 1024,
            xtra::path(dir).display()
        );
        return Some(data);
    }
    if let Err(e) = std::fs::create_dir_all(dir) {
        say!("predicted orbits folder {}: {e}", dir.display());
        return None;
    }
    say!("predicted orbits file: downloading from Qualcomm's servers…");
    match xtra::download(dir) {
        Ok(data) => {
            say!(
                "predicted orbits file: downloaded, {} KiB ({})",
                data.len() / 1024,
                xtra::path(dir).display()
            );
            Some(data)
        }
        Err(e) => {
            say!("predicted orbits file: {e}");
            None
        }
    }
}

/// Gives the engine the orbits and reads back what they cover. Whether the
/// engine took them.
async fn give_orbits(ctl: &Client, data: &[u8]) -> bool {
    let started = Instant::now();
    if let Err(e) = location::inject_xtra(ctl, data).await {
        say!("giving predicted orbits: {e}");
        return false;
    }
    let secs = started.elapsed().as_secs_f32();
    match location::xtra_validity(ctl).await {
        Ok(Some((start, hours))) => {
            let ago = unix_now().saturating_sub(start) / 3600;
            say!(
                "gave predicted orbits in {secs:.1} s: they cover {hours} h, starting {ago} h ago"
            );
        }
        Ok(None) => say!("gave predicted orbits in {secs:.1} s, but the engine reports none"),
        Err(e) => say!("gave predicted orbits in {secs:.1} s; reading what they cover: {e}"),
    }
    true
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

    #[test]
    fn accuracy_is_scaled_to_68_percent() {
        let r = Report {
            accuracy: Some(100.0),
            confidence: Some(39),
            ..Report::default()
        };
        assert!((accuracy_68(&r).unwrap() - 151.8).abs() < 0.1);
        let r = Report {
            accuracy: Some(100.0),
            confidence: None,
            ..Report::default()
        };
        assert_eq!(accuracy_68(&r), Some(100.0));
    }

    #[test]
    fn session_arguments() {
        let a = |t, x: Option<&str>, m| SessionArgs {
            client_type: t,
            xtra_dir: x.map(Into::into),
            minutes: m,
        };
        assert_eq!(session_args(&[]), Some(a(1, None, 10)));
        assert_eq!(session_args(&["5"]), Some(a(1, None, 5)));
        assert_eq!(session_args(&["--client-type", "3"]), Some(a(3, None, 10)));
        assert_eq!(session_args(&["--client-type", "1"]), Some(a(1, None, 10)));
        assert_eq!(
            session_args(&["--client-type", "1", "--xtra", "/d", "20"]),
            Some(a(1, Some("/d"), 20))
        );
        assert_eq!(
            session_args(&["20", "--xtra", "/d"]),
            Some(a(1, Some("/d"), 20))
        );
        assert_eq!(session_args(&["--client-type", "2"]), None);
        assert_eq!(session_args(&["--xtra"]), None);
        assert_eq!(session_args(&["0"]), None);
        assert_eq!(session_args(&["61"]), None);
        assert_eq!(session_args(&["5", "6"]), None);
    }
}
