use maya_relay::accounts::Accounts;
use std::path::PathBuf;

const DEFAULT_DATA: &str = "/var/lib/maya-relay";
const DEFAULT_LISTEN: &str = "127.0.0.1:4128";

fn usage() -> String {
    "Usage:\n  maya-relay serve [--listen ADDR] [--data DIR]\n  maya-relay account add|password|remove <name> [--data DIR]\n  maya-relay account list [--data DIR]".into()
}

/// Splits `--data` and `--listen` out of the arguments.
fn options(args: &[String]) -> Result<(Vec<String>, PathBuf, String), String> {
    let mut rest = Vec::new();
    let mut data = PathBuf::from(DEFAULT_DATA);
    let mut listen = DEFAULT_LISTEN.to_string();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--data" => data = PathBuf::from(it.next().ok_or("--data needs a directory.")?),
            "--listen" => listen = it.next().ok_or("--listen needs an address.")?.clone(),
            _ => rest.push(a.clone()),
        }
    }
    Ok((rest, data, listen))
}

fn new_password() -> Result<String, String> {
    let first = rpassword::prompt_password("Password: ").map_err(|e| format!("Could not read the password: {e}"))?;
    let again = rpassword::prompt_password("Again: ").map_err(|e| format!("Could not read the password: {e}"))?;
    if first != again {
        return Err("The two passwords differ.".into());
    }
    if first.chars().count() < 12 {
        return Err("Use at least 12 characters.".into());
    }
    Ok(first)
}

fn account(args: &[String], data: PathBuf) -> Result<(), String> {
    let path = data.join("accounts.json");
    let mut accounts = Accounts::load(&path)?;
    let name = args.get(1).map(String::as_str);
    match (args.first().map(String::as_str), name) {
        (Some("list"), None) => {
            for n in accounts.list() {
                println!("{n}");
            }
            Ok(())
        }
        (Some("add"), Some(n)) => {
            let pw = new_password()?;
            accounts.add(n, &pw)?;
            accounts.save()
        }
        (Some("password"), Some(n)) => {
            let pw = new_password()?;
            accounts.set_password(n, &pw)?;
            accounts.save()
        }
        (Some("remove"), Some(n)) => {
            accounts.remove(n)?;
            accounts.save()
        }
        _ => Err(usage()),
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (rest, data, _listen) = options(&args)?;
    match rest.first().map(String::as_str) {
        Some("serve") => Err("maya-relay serve is not built yet.".into()),
        Some("account") => account(&rest[1..], data),
        _ => Err(usage()),
    }
}

fn main() {
    if let Err(e) = run() {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
