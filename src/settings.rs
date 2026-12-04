// gnss-bridged: bridges a GNSS engine to GeoClue and Droidloom (gnss-linux-bridge).
// Copyright (C) 2026 Störm (spoorun) and the gnss-linux-bridge contributors.
// SPDX-License-Identifier: GPL-3.0-or-later

//! The settings file, /etc/gnss-bridged.conf: the same key file layout as
//! GeoClue's geoclue.conf ([section], key=value, # comments; lists separated
//! by ;). A missing file or key means the default. A settings page is to
//! write this file later (the Location KCM). Some switches do nothing yet;
//! they say so in the log.

use std::path::{Path, PathBuf};

pub const PATH: &str = "/etc/gnss-bridged.conf";

/// Qualcomm's XTRA servers, as dmail fetches them (src/xtra.rs).
pub const XTRA_SERVERS: [&str; 3] = [
    "https://path1.xtracloud.net/xtra3grcej.bin",
    "https://path2.xtracloud.net/xtra3grcej.bin",
    "https://path3.xtracloud.net/xtra3grcej.bin",
];

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// [daemon] autostart: whether the service starts at boot (stage 6:
    /// `gnss-bridged should-start` answers it).
    pub autostart: bool,
    /// [gnss] enable: the GNSS engine at all.
    pub gnss: bool,
    /// [gnss] client-type: 1 (application framework) or 3 (privileged).
    pub client_type: u32,
    /// [xtra] enable and servers: Qualcomm's predicted orbits.
    pub xtra: bool,
    pub xtra_servers: Vec<String>,
    /// [geoclue] enable and socket: positions to GeoClue as NMEA.
    pub geoclue: bool,
    pub socket: PathBuf,
    /// [droidloom] enable: positions to Droidloom (org.dmail.Location1).
    /// Not yet written.
    pub droidloom: bool,
    /// [start-position]: a rough starting position for the engine from
    /// beaconDB, from cell towers and/or Wi-Fi networks. Not yet written.
    pub start_position: bool,
    pub start_position_server: String,
    pub start_position_cells: bool,
    pub start_position_wifi: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            autostart: true,
            gnss: true,
            client_type: 1,
            xtra: true,
            xtra_servers: XTRA_SERVERS.iter().map(|s| s.to_string()).collect(),
            geoclue: true,
            socket: "/run/gnss-bridged/nmea.sock".into(),
            droidloom: true,
            start_position: false,
            start_position_server: "https://api.beacondb.net/v1/geolocate".into(),
            start_position_cells: true,
            start_position_wifi: true,
        }
    }
}

/// The settings in `path`, with a warning for each line not understood.
/// A missing file gives the defaults and no warning.
pub fn load(path: &Path) -> (Settings, Vec<String>) {
    match std::fs::read_to_string(path) {
        Ok(text) => parse(&text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Settings::default(), Vec::new()),
        Err(e) => (
            Settings::default(),
            vec![format!("{}: {e}; using the defaults", path.display())],
        ),
    }
}

pub fn parse(text: &str) -> (Settings, Vec<String>) {
    let mut s = Settings::default();
    let mut warnings = Vec::new();
    let mut section = String::new();
    for (n, raw) in text.lines().enumerate() {
        let line = raw.trim();
        let at = n + 1;
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = name.trim().to_string();
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            warnings.push(format!("line {at}: not \"key=value\""));
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        let mut flag = |slot: &mut bool| match value {
            "true" => *slot = true,
            "false" => *slot = false,
            _ => warnings.push(format!("line {at}: {key} must be true or false")),
        };
        match (section.as_str(), key) {
            ("daemon", "autostart") => flag(&mut s.autostart),
            ("gnss", "enable") => flag(&mut s.gnss),
            ("gnss", "client-type") => match value {
                "1" => s.client_type = 1,
                "3" => s.client_type = 3,
                _ => warnings.push(format!("line {at}: client-type must be 1 or 3")),
            },
            ("xtra", "enable") => flag(&mut s.xtra),
            ("xtra", "servers") => {
                let list: Vec<String> = value
                    .split(';')
                    .map(str::trim)
                    .filter(|u| !u.is_empty())
                    .map(String::from)
                    .collect();
                if list.iter().all(|u| u.starts_with("https://")) && !list.is_empty() {
                    s.xtra_servers = list;
                } else {
                    warnings.push(format!("line {at}: servers must be https:// addresses"));
                }
            }
            ("geoclue", "enable") => flag(&mut s.geoclue),
            ("geoclue", "socket") => {
                if value.starts_with('/') {
                    s.socket = value.into();
                } else {
                    warnings.push(format!("line {at}: socket must be an absolute path"));
                }
            }
            ("droidloom", "enable") => flag(&mut s.droidloom),
            ("start-position", "enable") => flag(&mut s.start_position),
            ("start-position", "server") => s.start_position_server = value.into(),
            ("start-position", "cell-towers") => flag(&mut s.start_position_cells),
            ("start-position", "wifi") => flag(&mut s.start_position_wifi),
            _ => warnings.push(format!("line {at}: unknown setting [{section}] {key}")),
        }
    }
    (s, warnings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_is_default() {
        assert_eq!(parse(""), (Settings::default(), vec![]));
    }

    #[test]
    fn shipped_file_is_the_defaults() {
        let (s, w) = parse(include_str!("../packaging/gnss-bridged.conf"));
        assert_eq!(w, Vec::<String>::new());
        assert_eq!(s, Settings::default());
    }

    #[test]
    fn reads_keys_and_warns() {
        let (s, w) = parse(
            "# comment\n[xtra]\nenable=false\nservers=https://a/x.bin; https://b/x.bin\n\
             [geoclue]\nsocket=/run/x.sock\n[gnss]\nclient-type=3\nenable=maybe\n[odd]\nk=v\nnonsense\n",
        );
        assert!(!s.xtra);
        assert_eq!(s.xtra_servers, vec!["https://a/x.bin", "https://b/x.bin"]);
        assert_eq!(s.socket, PathBuf::from("/run/x.sock"));
        assert_eq!(s.client_type, 3);
        assert!(s.gnss);
        assert_eq!(w.len(), 3, "{w:?}");
    }
}
