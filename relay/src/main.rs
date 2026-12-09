use maya_relay::accounts::{lock_file, Accounts};
use maya_relay::server;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

/// Where the relay keeps its data when `--data` is not given.
const DEFAULT_DATA: &str = "/var/lib/maya-relay";
/// The address `serve` listens on when `--listen` is not given.
const DEFAULT_LISTEN: &str = "127.0.0.1:4128";

/// The text shown for a wrong command line.
fn usage() -> String {
    "Usage:\n  maya-relay --version\n  maya-relay serve [--listen ADDR] [--data DIR]\n  maya-relay account add|password|remove <name> [--data DIR]\n  maya-relay account list [--data DIR]".into()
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

/// Asks for a password twice and checks it is long enough.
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

/// Whether the accounts file at `path` holds an account called `name`.
fn has_account(path: &Path, name: &str) -> Result<bool, String> {
    Ok(Accounts::load(path)?.list().iter().any(|n| n == name))
}

/// Runs one `account` subcommand against the accounts file in `data`. A
/// password is asked for before the file is read for the change, and the
/// file is read, changed and saved under its lock, so no save the running
/// relay makes is undone.
fn account(args: &[String], data: PathBuf) -> Result<(), String> {
    let path = data.join("accounts.json");
    let name = args.get(1).map(String::as_str);
    match (args.first().map(String::as_str), name) {
        (Some("list"), None) => {
            for n in Accounts::load(&path)?.list() {
                println!("{n}");
            }
            Ok(())
        }
        (Some("add"), Some(n)) => {
            if has_account(&path, n)? {
                return Err("That account already exists.".into());
            }
            let pw = new_password()?;
            let _lock = lock_file(&path)?;
            let mut accounts = Accounts::load(&path)?;
            accounts.add(n, &pw)?;
            accounts.save().map_err(String::from)
        }
        (Some("password"), Some(n)) => {
            if !has_account(&path, n)? {
                return Err("There is no such account.".into());
            }
            let pw = new_password()?;
            let _lock = lock_file(&path)?;
            let mut accounts = Accounts::load(&path)?;
            accounts.set_password(n, &pw)?;
            accounts.save().map_err(String::from)
        }
        (Some("remove"), Some(n)) => {
            let _lock = lock_file(&path)?;
            let mut accounts = Accounts::load(&path)?;
            accounts.remove(n)?;
            accounts.save().map_err(String::from)
        }
        _ => Err(usage()),
    }
}

/// Runs the relay on `listen` with the accounts in `data` until killed.
fn serve(data: &Path, listen: &str) -> Result<(), String> {
    let addr: SocketAddr = listen.parse().map_err(|_| format!("{listen} is not an address like {DEFAULT_LISTEN}."))?;
    let accounts = Accounts::load(&data.join("accounts.json"))?;
    let relay = server::start(addr, accounts)?;
    println!("listening on {}", relay.addr);
    // The relay runs on its own threads; dropping `relay` would stop it.
    loop {
        std::thread::park();
    }
}

/// Parses the command line and runs it.
fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args == ["--version"] {
        println!("maya-relay {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    let (rest, data, listen) = options(&args)?;
    match rest.first().map(String::as_str) {
        Some("serve") if rest.len() == 1 => serve(&data, &listen),
        Some("account") => account(&rest[1..], data),
        _ => Err(usage()),
    }
}

/// Runs the command and exits 1 with its message on an error.
fn main() {
    if let Err(e) = run() {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
