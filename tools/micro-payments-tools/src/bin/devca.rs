//! Command devca gives our services certificates for development, from a new
//! CA every time: its private key is gone the moment devca exits.
//!
//! `devca -dir secrets/tls gateway wallet transfer`

use std::{error::Error, time::Duration};

use micro_payments_rs::platform::{config::parse_duration, mtls::Ca};

#[tokio::main]
async fn main() {
    if let Err(error) = run() {
        eprintln!("devca: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    let mut dir = "secrets/tls".to_owned();
    let mut validity = Duration::from_secs(7 * 24 * 60 * 60);
    let mut names = Vec::new();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        let flag = arg.trim_start_matches('-');
        let (name, inline) = match flag.split_once('=') {
            Some((name, value)) => (name, Some(value.to_owned())),
            None => (flag, None),
        };
        let mut value = || -> Result<String, String> {
            if let Some(value) = inline.clone() {
                return Ok(value);
            }
            index += 1;
            args.get(index)
                .cloned()
                .ok_or_else(|| format!("-{name} needs a value"))
        };
        match name {
            "dir" => dir = value().map_err(|error| -> Box<dyn Error> { error.into() })?,
            "valid" => {
                let raw = value().map_err(|error| -> Box<dyn Error> { error.into() })?;
                validity = parse_duration(&raw).map_err(|_| format!("invalid -valid {raw:?}"))?;
            }
            "h" | "help" => {
                println!("usage: devca [-dir secrets/tls] [-valid 168h] service...");
                return Ok(());
            }
            _ if arg.starts_with('-') => {
                return Err(format!("unknown flag {arg}").into());
            }
            _ => names.push(arg.clone()),
        }
        index += 1;
    }

    let ca = Ca::new(validity)?;
    for name in &names {
        ca.write(&dir, name)?;
    }
    println!(
        "{} certificates in {}, valid for {:?}",
        names.len(),
        dir,
        validity
    );
    Ok(())
}
