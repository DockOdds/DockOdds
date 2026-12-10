use std::{
    io::{self, IsTerminal, Read},
    path::Path,
};

use crate::{
    StartupResult,
    secrets::{Secrets, hash_password, valid_provider_key},
};

const NAMES: &[&str] = &["app-password", "odds-api-key", "oddspapi-api-key"];

pub fn run(data: &Path, args: &[String]) -> StartupResult<()> {
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["status"] => {
            let secrets = Secrets::open(data)?;
            for name in NAMES {
                let status = if secrets.get(name)?.is_some() {
                    "set"
                } else {
                    "unset"
                };
                println!("{name}: {status}");
            }
        }
        ["set", name] | ["set", name, "--stdin"] if NAMES.contains(name) => {
            let value = read_value(name, args.len() == 3)?;
            let stored = match *name {
                "app-password" => hash_password(&value)?,
                _ if valid_provider_key(&value) => value,
                _ => return Err("Enter a key of up to 4096 characters without spaces.".into()),
            };
            Secrets::open(data)?.save(name, Some(&stored))?;
            println!("Saved {name}.");
        }
        ["unset", name] if NAMES.contains(name) => {
            Secrets::open(data)?.save(name, None)?;
            println!("Removed {name}.");
        }
        _ => {
            return Err(
                "Usage: dockodds secret status | set <name> [--stdin] | unset <name>".into(),
            );
        }
    }
    Ok(())
}

fn read_value(name: &str, from_stdin: bool) -> StartupResult<String> {
    if from_stdin {
        if io::stdin().is_terminal() {
            return Err("Omit --stdin for a hidden prompt.".into());
        }
        let mut value = String::new();
        io::stdin().take(4099).read_to_string(&mut value)?;
        let value = value
            .strip_suffix("\r\n")
            .or_else(|| value.strip_suffix('\n'))
            .unwrap_or(&value);
        if value.contains(['\r', '\n', '\0']) {
            return Err("Enter a single-line value.".into());
        }
        return Ok(value.into());
    }
    if !io::stdin().is_terminal() {
        return Err("Use a terminal for the hidden prompt or pass --stdin for a pipe.".into());
    }
    let value = rpassword::prompt_password(format!("Enter {name}: "))?;
    if name == "app-password" && value != rpassword::prompt_password("Confirm password: ")? {
        return Err("The passwords did not match.".into());
    }
    Ok(value)
}
