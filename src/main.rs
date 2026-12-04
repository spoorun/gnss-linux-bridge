// qlocationd: location daemon for Qualcomm phones.
// Copyright (C) 2026 Störm (spoorun) assisted by Claude.
// SPDX-License-Identifier: GPL-3.0-or-later
//
// This program is free software: you can redistribute it and/or modify it
// under the terms of the GNU General Public License as published by the Free
// Software Foundation, either version 3 of the License, or (at your option)
// any later version. See LICENSE.

//! For now one command, `probe`: it finds the modem's location service and
//! reads its state, without changing anything. The daemon comes later.

use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use qlocationd::location;
use qlocationd::qmi::{Client, service};
use qlocationd::qrtr;

const USAGE: &str = "usage: qlocationd probe

probe  find the modem's location service (QMI service 16) and read the
       engine lock, the operation mode and the predicted-orbit (XTRA) data
       the engine holds. Read-only: it changes nothing on the modem.";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["probe"] => async_io::block_on(probe()),
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

async fn probe() -> ExitCode {
    let svc = match qrtr::find(service::LOC).await {
        Ok(Some(svc)) => svc,
        Ok(None) => {
            println!("location service: not listed (the modem offers no QMI service 16 now)");
            return ExitCode::FAILURE;
        }
        Err(e) => {
            println!("location service: QRTR lookup failed: {e}");
            return ExitCode::FAILURE;
        }
    };
    println!(
        "location service: version {}, instance {}, node {}, port {}",
        svc.version, svc.instance, svc.addr.node, svc.addr.port
    );

    let loc = match Client::new(svc.addr) {
        Ok(loc) => loc,
        Err(e) => {
            println!("QMI client: {e}");
            return ExitCode::FAILURE;
        }
    };
    let mut ok = true;

    match location::engine_lock(&loc).await {
        Ok(lock) => println!("engine lock: {} ({lock})", location::lock_name(lock)),
        Err(e) => {
            println!("engine lock: {e}");
            ok = false;
        }
    }
    match location::operation_mode(&loc).await {
        Ok(mode) => println!("operation mode: {} ({mode})", location::mode_name(mode)),
        Err(e) => {
            println!("operation mode: {e}");
            ok = false;
        }
    }
    match location::xtra_validity(&loc).await {
        Ok(None) => println!("predicted orbits (XTRA): none"),
        Ok(Some((start, hours))) => {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            let ago = now.saturating_sub(start) / 3600;
            println!("predicted orbits (XTRA): {hours} h, starting {ago} h ago");
        }
        Err(e) => {
            println!("predicted orbits (XTRA): {e}");
            ok = false;
        }
    }

    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
