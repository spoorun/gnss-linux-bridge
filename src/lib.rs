// qlocationd: location daemon for Qualcomm phones.
// Copyright (C) 2026 Störm (spoorun) assisted by Claude.
// SPDX-License-Identifier: GPL-3.0-or-later
//
// qrtr.rs, qmi.rs, location.rs and xtra.rs are phonewave's dmail code under the
// MIT licence, unchanged; nmea.rs is dmail's with changes stated in its header
// (see each file's header and LICENSES/MIT-phonewave.txt). loc_extra.rs is
// ours, from Qualcomm's interface in Sony's open code; daemon.rs and
// settings.rs are ours.

pub mod daemon;
pub mod loc_extra;
pub mod location;
pub mod nmea;
pub mod qmi;
pub mod qrtr;
pub mod settings;
pub mod xtra;
