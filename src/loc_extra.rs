// gnss-bridged: bridges a GNSS engine to GeoClue and Droidloom (gnss-linux-bridge).
// Copyright (C) 2026 Störm (spoorun) and the gnss-linux-bridge contributors.
// SPDX-License-Identifier: GPL-3.0-or-later

//! LOC requests beyond dmail's location.rs, written from Qualcomm's
//! interface as published in Sony's open location code
//! (github.com/sonyxperiadev/vendor-qcom-opensource-location, commit
//! 5c162b0: loc_api/loc_api_v02/location_service_v02.h and .c for the
//! messages and their TLV numbers, loc_api_v02_client.cpp for how
//! Qualcomm's own location HAL registers).

use crate::location;
use crate::qmi::{Client, Error, Message};

const REGISTER_EVENTS: u16 = 0x21;
const GET_ENGINE_LOCK: u16 = 0x3b;

// The same events dmail's register asks for (QMI_LOC_EVENT_MASK_*).
const EVENT_POSITION: u64 = 1 << 0;
const EVENT_SATELLITES: u64 = 1 << 1;
const EVENT_INJECT_TIME: u64 = 1 << 4;
const EVENT_XTRA_WANTED: u64 = 1 << 5;
const EVENT_ENGINE_STATE: u64 = 1 << 7;
const EVENT_FIX_SESSION: u64 = 1 << 8;

/// The client identification string Qualcomm's HAL sends (loc_api_v02_client.h:
/// HAL "HAL", MASTER_HAL "MHAL"). At most 4 characters
/// (QMI_LOC_MAX_CLIENT_ID_STRING_LENGTH_V02).
pub const CLIENT_ID: &str = "HAL";

/// Client types (qmiLocClientTypeEnumT_v02).
pub fn client_type_name(t: u32) -> &'static str {
    match t {
        1 => "application framework (AFW)",
        2 => "non-framework (NFW)",
        3 => "privileged",
        4 => "application framework proxy",
        _ => "unknown",
    }
}

/// REGISTER_EVENTS with all three optional TLVs, as Qualcomm's HAL sends it:
/// 0x10 client identification string (mandatory for NFW and privileged
/// clients, location_service_v02.h), 0x11 client type, 0x12 positioning
/// request notification off.
pub async fn register_as(loc: &Client, client_type: u32, id: &str) -> Result<(), Error> {
    let mask = EVENT_POSITION
        | EVENT_SATELLITES
        | EVENT_INJECT_TIME
        | EVENT_XTRA_WANTED
        | EVENT_ENGINE_STATE
        | EVENT_FIX_SESSION;
    let msg = Message::request(REGISTER_EVENTS)
        .with(0x01, mask.to_le_bytes())
        .with(0x10, id.as_bytes().to_vec())
        .with(0x11, client_type.to_le_bytes())
        .with(0x12, [0u8]);
    loc.call(msg, std::time::Duration::from_secs(10))
        .await
        .map(drop)
}

/// Every field of the engine lock reading (qmiLocGetEngineLockIndMsgT_v02),
/// for the default subscription, as lines of text.
pub async fn engine_lock_details(loc: &Client) -> Result<Vec<String>, Error> {
    let ind = location::ask(loc, Message::request(GET_ENGINE_LOCK)).await?;
    let mut lines = Vec::new();
    for (t, v) in ind.tlvs() {
        let n = |len: usize| -> Option<u64> {
            let mut b = [0u8; 8];
            b[..len].copy_from_slice(v.get(..len)?);
            Some(u64::from_le_bytes(b))
        };
        let line = match t {
            0x01 => continue,
            0x10 => n(4).map(|x| format!("lock type {} ({x})", location::lock_name(x as u32))),
            0x11 => n(4).map(|x| format!("subscription {} ({x})", subscription_name(x as u32))),
            0x12 => n(4).map(|x| format!("locked clients (deprecated field) {x:#x}")),
            0x13 => n(v.len().min(8)).map(|x| format!("clients config {x:#x}")),
            0x14 => n(4).map(|x| format!("engine lock state {} ({x})", lock_state_name(x as u32))),
            _ => None,
        };
        lines.push(line.unwrap_or_else(|| {
            let hex: Vec<String> = v.iter().map(|b| format!("{b:02x}")).collect();
            format!("TLV {t:#04x}: {}", hex.join(" "))
        }));
    }
    Ok(lines)
}

fn subscription_name(s: u32) -> &'static str {
    match s {
        1 => "dedicated voice",
        2 => "dedicated data",
        3 => "all",
        _ => "unknown",
    }
}

fn lock_state_name(s: u32) -> &'static str {
    match s {
        1 => "enabled",
        2 => "disabled for mobile-initiated sessions",
        _ => "unknown",
    }
}
