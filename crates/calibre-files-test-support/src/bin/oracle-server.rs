// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

//! calibre-files' own server for the oracle and the Windows gate: `oracle-server <scenario.json>`
//! prints `listening <port>`, then `verdict <json>` once the session ends.

use std::process::ExitCode;

use calibre_files_test_support::{Scenario, announce, run};

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_max_level(tracing::Level::DEBUG)
        .with_ansi(false)
        .init();
    let Some(path) = std::env::args_os().nth(1) else {
        eprintln!("usage: oracle-server <scenario.json>");
        return ExitCode::from(2);
    };
    let scenario: Scenario = match std::fs::read(&path)
        .map_err(|error| error.to_string())
        .and_then(|bytes| serde_json::from_slice(&bytes).map_err(|error| error.to_string()))
    {
        Ok(scenario) => scenario,
        Err(error) => {
            eprintln!("oracle-server: unreadable scenario: {error}");
            return ExitCode::from(2);
        }
    };
    match async_io::block_on(async_executor::LocalExecutor::new().run(run(scenario))) {
        Ok(verdict) => match serde_json::to_string(&verdict) {
            Ok(json) => {
                announce(&format!("verdict {json}"));
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("oracle-server: {error}");
                ExitCode::FAILURE
            }
        },
        Err(error) => {
            eprintln!("oracle-server: the session didn't start: {error:?}");
            ExitCode::FAILURE
        }
    }
}
