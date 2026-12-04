// gnss-bridged: bridges a GNSS engine to GeoClue and Droidloom (gnss-linux-bridge).
// Copyright (C) 2026 Störm (spoorun) and the gnss-linux-bridge contributors.
// SPDX-License-Identifier: GPL-3.0-or-later
//
// qrtr.rs, qmi.rs, location.rs and xtra.rs are phonewave's dmail code under the
// MIT licence, unchanged; nmea.rs and bus.rs are dmail's with changes stated in
// their headers (see each file's header and LICENSES/MIT-phonewave.txt). loc_extra.rs is
// ours, from Qualcomm's interface in Sony's open code; daemon.rs and
// settings.rs are ours.

pub mod bus;
pub mod daemon;
pub mod loc_extra;
pub mod location;
pub mod nmea;
pub mod qmi;
pub mod qrtr;
pub mod settings;
pub mod xtra;
