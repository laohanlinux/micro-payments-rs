//! Command authkey creates the auth service's Ed25519 signing key pair for
//! local deployments, or derives its public key from an existing private key.
//!
//! `authkey -private secrets/auth_ed25519.pem -public secrets/auth_ed25519.pub.pem`

use std::{error::Error, fs, path::Path, path::PathBuf};

use ed25519_dalek::{
    SigningKey,
    pkcs8::{DecodePrivateKey as _, EncodePrivateKey as _, EncodePublicKey as _},
};

fn main() {
    if let Err(error) = run() {
        eprintln!("authkey: {error}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    let mut private = PathBuf::from("secrets/auth_ed25519.pem");
    let mut public = PathBuf::from("secrets/auth_ed25519.pub.pem");
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if arg == "-h" || arg == "--help" {
            println!(
                "usage: authkey [-private secrets/auth_ed25519.pem] [-public secrets/auth_ed25519.pub.pem]"
            );
            return Ok(());
        }
        let flag = arg.trim_start_matches('-');
        let (name, inline) = match flag.split_once('=') {
            Some((name, value)) => (name, Some(value.to_owned())),
            None => (flag, None),
        };
        let value = match inline {
            Some(value) => value,
            None => {
                index += 1;
                args.get(index)
                    .cloned()
                    .ok_or_else(|| format!("-{name} needs a value"))?
            }
        };
        match name {
            "private" => private = PathBuf::from(value),
            "public" => public = PathBuf::from(value),
            _ => return Err(format!("unknown flag {arg}").into()),
        }
        index += 1;
    }

    let signing = if private.exists() {
        let pem = fs::read_to_string(&private)
            .map_err(|error| format!("{}: {error}", private.display()))?;
        SigningKey::from_pkcs8_pem(&pem)
            .map_err(|error| format!("{}: {error}", private.display()))?
    } else {
        let mut seed = [0_u8; 32];
        getrandom::fill(&mut seed).map_err(|error| format!("random source: {error}"))?;
        let signing = SigningKey::from_bytes(&seed);
        let pem = signing
            .to_pkcs8_pem(Default::default())
            .map_err(|error| format!("encode private key: {error}"))?;
        ensure_parent(&private)?;
        fs::write(&private, pem.as_bytes())
            .map_err(|error| format!("{}: {error}", private.display()))?;
        set_private_permissions(&private)?;
        println!("generated {}", private.display());
        signing
    };

    let pem = signing
        .verifying_key()
        .to_public_key_pem(Default::default())
        .map_err(|error| format!("encode public key: {error}"))?;
    ensure_parent(&public)?;
    fs::write(&public, pem.as_bytes()).map_err(|error| format!("{}: {error}", public.display()))?;
    println!("wrote {}", public.display());
    Ok(())
}

fn ensure_parent(path: &Path) -> Result<(), Box<dyn Error>> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|error| format!("{}: {error}", parent.display()))?;
    }
    Ok(())
}

fn set_private_permissions(path: &Path) -> Result<(), Box<dyn Error>> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))
            .map_err(|error| format!("{}: {error}", path.display()))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}
