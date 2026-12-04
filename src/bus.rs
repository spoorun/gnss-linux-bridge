// From phonewave's dmail: https://github.com/denialwm/phonewave,
// services/modem/dmail/src/bus.rs, commit f4a20ad (3 December 2026; the
// file last changed in 3466df2, 18 November 2026), and bus_fix,
// bus_satellites and to_68 from services/modem/dmail/src/daemon.rs (same
// commit; that file last changed in cb00c67, 18 November 2026).
// Copyright (c) 2026 Phonewave contributors. MIT License, kept in
// LICENSES/MIT-phonewave.txt.
//
// Changed for gnss-bridged by Störm (spoorun) assisted by Claude, 4 December
// 2026 (these changes GPL-3.0-or-later): only dmail's Location1 interface
// is kept (Fix, Satellite, LocationProps, Location, the publisher's
// Location part, follow_names); dmail's Modem1, Data1, Messages1 and Voice1
// are left out; the core's commands are this daemon's BusEvent; Bus::serve
// takes no store or settings; the log prefix. The interface, its
// properties and their documentation are dmail's, unchanged, so that
// Droidloom's client (runtime/droidloom-devices/src/location.rs) reads it
// as it reads dmail.

//! `org.dmail.Location1` on `/org/dmail`, on the system bus, for Droidloom:
//! Android's GNSS service in Droidloom reads positions from dmail's
//! interface at dmail's well-known name. This daemon takes that name where
//! dmail is not installed (dmail conflicts with ModemManager). zbus runs the
//! interface on its own thread; Start and Stop go to the daemon as
//! `BusEvent`s.

use std::cell::RefCell;
use std::rc::Rc;

use async_channel::{Receiver, Sender};
use async_executor::LocalExecutor;
use futures_lite::StreamExt;
use zbus::message::Header;
use zbus::{Connection, interface};

use crate::location;

pub const NAME: &str = "org.dmail";
pub const PATH: &str = "/org/dmail";

fn log(what: impl std::fmt::Display) {
    eprintln!("gnss-bridged: Location1: {what}");
}

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.dmail.Error")]
pub enum Error {
    #[zbus(error)]
    ZBus(zbus::Error),
    NotSupported(String),
    NotReady(String),
    InvalidArgs(String),
    Failed(String),
}

pub type Reply = Sender<Result<(), Error>>;

/// What the interface asks of the daemon (dmail's Command, location part).
pub enum BusEvent {
    /// This bus name wants location, until it stops or leaves the bus.
    Start(String, Reply),
    Stop(String, Reply),
    /// A bus name left the bus.
    NameLost(String),
}

/// Sends an event to the daemon and waits for its answer. zbus keeps the
/// interface locked until then: see `Bus`.
async fn ask(events: &Sender<BusEvent>, make: impl FnOnce(Reply) -> BusEvent) -> Result<(), Error> {
    let (tx, rx) = async_channel::bounded(1);
    let gone = || Error::Failed("gnss-bridged is stopping".into());
    events.send(make(tx)).await.map_err(|_| gone())?;
    rx.recv().await.map_err(|_| gone())?
}

/// A fix as Location1 publishes it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fix {
    pub latitude: f64,
    pub longitude: f64,
    /// Metres, radius of 68% confidence.
    pub accuracy: f64,
    /// Metres, one standard deviation (68%), as all three below.
    pub vertical_accuracy: Option<f64>,
    /// Metres a second.
    pub speed_accuracy: Option<f64>,
    /// Degrees.
    pub heading_accuracy: Option<f64>,
    /// Metres above the WGS 84 ellipsoid.
    pub altitude: Option<f64>,
    /// Metres a second.
    pub speed: Option<f64>,
    /// Degrees from true north.
    pub heading: Option<f64>,
    /// Unix milliseconds.
    pub time: i64,
}

/// One signal of a satellite, as `Satellites` lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct Satellite {
    /// gps, glonass, galileo, beidou, qzss, sbas, navic.
    pub system: &'static str,
    /// Its number within the constellation.
    pub number: u16,
    /// The band, such as L1 C/A or E5a; empty when unknown.
    pub band: &'static str,
    /// Carrier frequency, Hz.
    pub frequency: Option<f64>,
    /// dB-Hz, while heard.
    pub cn0: Option<f64>,
    /// Degrees.
    pub elevation: Option<f64>,
    pub azimuth: Option<f64>,
    pub tracked: bool,
    pub used: bool,
    pub ephemeris: bool,
    pub almanac: bool,
}

pub type SatelliteEntry = (
    String,
    u16,
    String,
    f64,
    f64,
    f64,
    f64,
    bool,
    bool,
    bool,
    bool,
);

#[derive(Clone, Debug, PartialEq)]
pub struct LocationProps {
    /// off, searching, fixed, unavailable.
    pub state: String,
    pub fix: Option<Fix>,
    pub satellites_used: u32,
    pub satellites_tracked: u32,
    pub satellites: Vec<Satellite>,
}

impl LocationProps {
    pub fn with_state(state: &str) -> Self {
        Self {
            state: state.into(),
            fix: None,
            satellites_used: 0,
            satellites_tracked: 0,
            satellites: Vec::new(),
        }
    }
}

pub type Position = (f64, f64, f64, f64, f64, f64, i64);

pub struct Location {
    props: LocationProps,
    events: Sender<BusEvent>,
}

fn sender(header: &Header<'_>) -> Result<String, Error> {
    header
        .sender()
        .map(|s| s.to_string())
        .ok_or_else(|| Error::InvalidArgs("no sender".into()))
}

#[interface(name = "org.dmail.Location1")]
impl Location {
    /// off: nobody asks; searching: no fix yet; fixed: Position is current;
    /// unavailable: the modem has no GNSS engine, or failed.
    #[zbus(property)]
    fn state(&self) -> String {
        self.props.state.clone()
    }

    /// Latitude and longitude in degrees, accuracy in metres, altitude above
    /// the WGS 84 ellipsoid in metres, speed in metres a second, heading in
    /// degrees from true north, and the fix's Unix time in milliseconds.
    /// NaN for what the fix lacks; all NaN and 0 before the first fix.
    #[zbus(property)]
    fn position(&self) -> Position {
        let Some(f) = &self.props.fix else {
            return (
                f64::NAN,
                f64::NAN,
                f64::NAN,
                f64::NAN,
                f64::NAN,
                f64::NAN,
                0,
            );
        };
        let or_nan = |v: Option<f64>| v.unwrap_or(f64::NAN);
        (
            f.latitude,
            f.longitude,
            f.accuracy,
            or_nan(f.altitude),
            or_nan(f.speed),
            or_nan(f.heading),
            f.time,
        )
    }

    /// Vertical, speed and heading accuracy of the fix in Position: metres,
    /// metres a second and degrees, one standard deviation. NaN for what
    /// the fix lacks.
    #[zbus(property)]
    fn accuracies(&self) -> (f64, f64, f64) {
        let fix = self.props.fix.as_ref();
        let or_nan = |v: Option<f64>| v.unwrap_or(f64::NAN);
        (
            or_nan(fix.and_then(|f| f.vertical_accuracy)),
            or_nan(fix.and_then(|f| f.speed_accuracy)),
            or_nan(fix.and_then(|f| f.heading_accuracy)),
        )
    }

    /// Every signal the engine lists, one entry for each satellite and
    /// band: constellation, number within it, band, carrier frequency (Hz),
    /// C/N0 (dB-Hz), elevation, azimuth (degrees), tracked, used in the last
    /// fix, has ephemeris, has almanac. NaN for what is unknown; C/N0 NaN
    /// while not heard.
    #[zbus(property)]
    fn satellites(&self) -> Vec<SatelliteEntry> {
        let or_nan = |v: Option<f64>| v.unwrap_or(f64::NAN);
        self.props
            .satellites
            .iter()
            .map(|s| {
                (
                    s.system.to_owned(),
                    s.number,
                    s.band.to_owned(),
                    or_nan(s.frequency),
                    or_nan(s.cn0),
                    or_nan(s.elevation),
                    or_nan(s.azimuth),
                    s.tracked,
                    s.used,
                    s.ephemeris,
                    s.almanac,
                )
            })
            .collect()
    }

    /// Satellites the last fix used.
    #[zbus(property)]
    fn satellites_used(&self) -> u32 {
        self.props.satellites_used
    }

    /// Satellites the engine hears now; it searches for more while 0.
    #[zbus(property)]
    fn satellites_tracked(&self) -> u32 {
        self.props.satellites_tracked
    }

    /// The caller wants location until Stop or until it leaves the bus. The
    /// engine runs while anyone wants it.
    async fn start(&self, #[zbus(header)] header: Header<'_>) -> Result<(), Error> {
        let name = sender(&header)?;
        ask(&self.events, |reply| BusEvent::Start(name, reply)).await
    }

    async fn stop(&self, #[zbus(header)] header: Header<'_>) -> Result<(), Error> {
        let name = sender(&header)?;
        ask(&self.events, |reply| BusEvent::Stop(name, reply)).await
    }
}

/// The daemon's handle on Location1: serves it and publishes changes.
///
/// zbus keeps an interface locked while one of its methods waits for the
/// daemon's answer, so the daemon never takes the interface's lock itself:
/// it hands every change to one publisher task, which applies them in order
/// once the lock is free. It keeps what it last handed over.
#[derive(Clone)]
pub struct Bus {
    out: Sender<LocationProps>,
    location: Rc<RefCell<LocationProps>>,
}

impl Bus {
    /// Takes `org.dmail` on the system bus and serves Location1, starting
    /// in `state`. Start, Stop and lost names go to `events`.
    pub async fn serve(
        ex: &LocalExecutor<'static>,
        events: Sender<BusEvent>,
        state: &str,
    ) -> zbus::Result<Self> {
        let location = LocationProps::with_state(state);
        let conn = zbus::connection::Builder::system()?
            .serve_at(
                PATH,
                Location {
                    props: location.clone(),
                    events: events.clone(),
                },
            )?
            .name(NAME)?
            .build()
            .await?;
        let (out, changes) = async_channel::unbounded();
        ex.spawn(publish(conn.clone(), changes)).detach();
        ex.spawn(follow_names(conn, events)).detach();
        Ok(Self {
            out,
            location: Rc::new(RefCell::new(location)),
        })
    }

    /// Changes the Location1 properties, announcing the ones that changed.
    pub fn update_location(&self, change: impl FnOnce(&mut LocationProps)) {
        let mut location = self.location.borrow_mut();
        let old = location.clone();
        change(&mut location);
        if *location != old {
            // Closed only once the daemon stops.
            let _ = self.out.try_send(location.clone());
        }
    }
}

/// Tells the daemon about every client that leaves the bus, so it can let go
/// of what the client asked for.
async fn follow_names(conn: Connection, events: Sender<BusEvent>) {
    let stream = async {
        let proxy = zbus::fdo::DBusProxy::new(&conn).await?;
        proxy.receive_name_owner_changed().await
    };
    let mut changes = match stream.await {
        Ok(changes) => changes,
        Err(e) => {
            log(format!("following bus names: {e}"));
            return;
        }
    };
    while let Some(change) = changes.next().await {
        let Ok(args) = change.args() else {
            continue;
        };
        if args.new_owner().is_none() && args.name().starts_with(':') {
            let name = args.name().to_string();
            if events.send(BusEvent::NameLost(name)).await.is_err() {
                return;
            }
        }
    }
}

/// The publisher: applies the daemon's changes one by one.
async fn publish(conn: Connection, changes: Receiver<LocationProps>) {
    while let Ok(p) = changes.recv().await {
        if let Err(e) = apply(&conn, p).await {
            log(format!("publishing: {e}"));
        }
    }
}

async fn apply(conn: &Connection, p: LocationProps) -> zbus::Result<()> {
    let server = conn.object_server();
    let iface = server.interface::<_, Location>(PATH).await?;
    let mut l = iface.get_mut().await;
    let old = std::mem::replace(&mut l.props, p.clone());
    let e = iface.signal_emitter();
    if old.state != p.state {
        l.state_changed(e).await?;
    }
    // Accuracies first: a client that keeps them has the fix's own
    // when Position changes.
    if old.fix != p.fix {
        l.accuracies_changed(e).await?;
        l.position_changed(e).await?;
    }
    if old.satellites != p.satellites {
        l.satellites_changed(e).await?;
    }
    if old.satellites_used != p.satellites_used {
        l.satellites_used_changed(e).await?;
    }
    if old.satellites_tracked != p.satellites_tracked {
        l.satellites_tracked_changed(e).await?;
    }
    Ok(())
}

/// A position report as Location1 publishes it, if it is a fix.
pub fn bus_fix(r: &location::Report, now_ms: i64) -> Option<Fix> {
    if !r.is_fix() {
        return None;
    }
    let wide = |v: Option<f32>| v.map(f64::from);
    Some(Fix {
        latitude: r.latitude?,
        longitude: r.longitude?,
        accuracy: wide(r.accuracy).map_or(f64::NAN, |a| a * to_68(r.confidence)),
        vertical_accuracy: wide(r.vertical_accuracy),
        speed_accuracy: wide(r.speed_accuracy),
        heading_accuracy: wide(r.heading_accuracy),
        altitude: wide(r.altitude),
        speed: wide(r.speed),
        heading: wide(r.heading),
        time: r.time_ms.map_or(now_ms, |t| t as i64),
    })
}

/// What turns a horizontal radius of `confidence` percent into the radius
/// of 68%, for a circular normal error: r(p) grows as sqrt(-ln(1 - p)).
pub fn to_68(confidence: Option<u8>) -> f64 {
    confidence.map_or(1.0, |c| {
        let c = f64::from(c) / 100.0;
        ((1.0f64 - 0.68).ln() / (1.0 - c).ln()).sqrt()
    })
}

/// The satellite report as Location1 lists it, each signal marked used
/// when the last fix used it. A used list without signals marks every
/// signal of the satellite.
pub fn bus_satellites(list: &[location::Satellite], used: &[(u16, u64)]) -> Vec<Satellite> {
    list.iter()
        .filter_map(|s| {
            let system = location::system_name(s.system)?;
            let band = location::signal(s);
            let wide = |v: Option<f32>| v.map(f64::from);
            Some(Satellite {
                system,
                number: location::number(s)?,
                band: band.map_or("", |b| b.0),
                frequency: band.map(|b| b.1),
                cn0: wide(s.cn0),
                elevation: wide(s.elevation),
                azimuth: wide(s.azimuth),
                tracked: s.tracked,
                used: used.iter().any(|&(id, signals)| {
                    id == location::used_id(s) && (signals == 0 || signals & s.signal != 0)
                }),
                ephemeris: s.ephemeris,
                almanac: s.almanac,
            })
        })
        .collect()
}
