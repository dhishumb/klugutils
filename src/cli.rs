use crate::{
    clipboard,
    config::Paths,
    generator::{self, Spec},
    model::{Category, Entry},
    vault, Error, Result,
};
use clap::{Args, Parser, Subcommand};
use std::io::{self, Write};
use std::time::Duration;

#[derive(Debug, Parser)]
#[command(name = "yoink", version, about = "Local password manager — TUI + CLI")]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Cmd>,
}

#[derive(Debug, Subcommand)]
pub enum Cmd {
    /// Create a new empty vault.
    Init,
    /// List entries, optionally filtered by category.
    Ls(LsArgs),
    /// Find entries matching a query (title / username / url / tag).
    Get(GetArgs),
    /// Add a new entry interactively.
    Add(AddArgs),
    /// Remove an entry by id prefix.
    Rm(RmArgs),
    /// Generate a password to stdout.
    Gen(GenArgs),
}

#[derive(Debug, Args)]
pub struct LsArgs {
    /// Limit to a category: login, card, note.
    #[arg(long)]
    pub category: Option<String>,
}

#[derive(Debug, Args)]
pub struct GetArgs {
    pub query: String,
    /// Copy the matched password to the clipboard instead of printing.
    #[arg(long, short)]
    pub copy: bool,
    /// Print password to stdout (default redacts).
    #[arg(long)]
    pub show: bool,
}

#[derive(Debug, Args)]
pub struct AddArgs {
    /// login | card | note (default: login)
    #[arg(long, default_value = "login")]
    pub category: String,
}

#[derive(Debug, Args)]
pub struct RmArgs {
    /// UUID or unique prefix.
    pub id: String,
}

#[derive(Debug, Args)]
pub struct GenArgs {
    /// Output format: password | hex | base64 | alnum
    #[arg(long, default_value = "password")]
    pub format: String,
    #[arg(long, default_value_t = 20)]
    pub length: usize,
    #[arg(long)]
    pub no_symbols: bool,
    #[arg(long)]
    pub no_digits: bool,
    #[arg(long)]
    pub no_upper: bool,
}

pub fn run(cmd: Cmd) -> Result<()> {
    match cmd {
        Cmd::Init => init(),
        Cmd::Ls(a) => ls(a),
        Cmd::Get(a) => get(a),
        Cmd::Add(a) => add(a),
        Cmd::Rm(a) => rm(a),
        Cmd::Gen(a) => generate(a),
    }
}

fn read_password(prompt: &str) -> Result<String> {
    rpassword::prompt_password(prompt).map_err(Error::Io)
}

fn prompt(label: &str) -> Result<String> {
    print!("{label}");
    io::stdout().flush()?;
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    Ok(line.trim_end().to_string())
}

fn paths() -> Result<Paths> {
    Paths::discover()
}

fn require_vault(paths: &Paths) -> Result<()> {
    if !paths.vault_exists() {
        return Err(Error::Msg(format!(
            "no vault at {}. run `yoink init` first.",
            paths.vault.display()
        )));
    }
    Ok(())
}

fn parse_category(s: &str) -> Category {
    match s.to_lowercase().as_str() {
        "login" => Category::Login,
        "card" | "credit" | "creditcard" => Category::CreditCard,
        "note" | "securenote" => Category::SecureNote,
        other => Category::Custom(other.to_string()),
    }
}

fn init() -> Result<()> {
    let paths = paths()?;
    paths.ensure_data_dir()?;
    if paths.vault_exists() {
        return Err(Error::Msg(format!(
            "vault already exists at {}",
            paths.vault.display()
        )));
    }
    let pw1 = read_password("Choose master password: ")?;
    let pw2 = read_password("Confirm master password: ")?;
    if pw1 != pw2 {
        return Err(Error::Msg("passwords did not match".into()));
    }
    if pw1.len() < 8 {
        return Err(Error::Msg("master password must be at least 8 chars".into()));
    }
    vault::init(&paths, pw1.as_bytes())?;
    println!("Created vault at {}", paths.vault.display());
    Ok(())
}

fn ls(args: LsArgs) -> Result<()> {
    let paths = paths()?;
    require_vault(&paths)?;
    let pw = read_password("Master password: ")?;
    let v = vault::load(&paths.vault, pw.as_bytes())?;
    let filter = args.category.as_deref().map(parse_category);
    for e in &v.entries {
        if let Some(c) = &filter {
            if &e.category != c {
                continue;
            }
        }
        let short = &e.id.to_string()[..8];
        let user = e.username.as_deref().unwrap_or("-");
        println!("{}  {:<12}  {:<28}  {}", short, e.category.label(), e.title, user);
    }
    Ok(())
}

fn get(args: GetArgs) -> Result<()> {
    let paths = paths()?;
    require_vault(&paths)?;
    let pw = read_password("Master password: ")?;
    let v = vault::load(&paths.vault, pw.as_bytes())?;
    let matches = v.find(&args.query);
    if matches.is_empty() {
        return Err(Error::NotFound);
    }
    if matches.len() > 1 && !args.copy {
        for e in &matches {
            let short = &e.id.to_string()[..8];
            println!("{}  {}  {}", short, e.category.label(), e.title);
        }
        return Ok(());
    }
    let e = matches[0];
    if args.copy {
        clipboard::copy_with_autoclear(&e.password, Duration::from_secs(15))?;
        println!("Copied password for {} (clears in 15s)", e.title);
    } else if args.show {
        println!("{}", e.password);
    } else {
        println!("title:    {}", e.title);
        if let Some(u) = &e.username {
            println!("username: {u}");
        }
        if let Some(u) = &e.url {
            println!("url:      {u}");
        }
        println!("password: <hidden — pass --show or --copy>");
    }
    Ok(())
}

fn add(args: AddArgs) -> Result<()> {
    let paths = paths()?;
    require_vault(&paths)?;
    let pw = read_password("Master password: ")?;
    let mut v = vault::load(&paths.vault, pw.as_bytes())?;
    let category = parse_category(&args.category);
    let title = prompt("Title: ")?;
    let mut e = Entry::new(category.clone(), title);
    match category {
        Category::CreditCard => {
            let mut card = crate::model::CardFields::default();
            card.holder = Some(prompt("Cardholder: ")?);
            card.number = Some(read_password("Number: ")?);
            card.expiry = Some(prompt("Expiry (MM/YY): ")?);
            card.cvv = Some(read_password("CVV: ")?);
            e.card = Some(card);
        }
        _ => {
            let user = prompt("Username (blank to skip): ")?;
            if !user.is_empty() {
                e.username = Some(user);
            }
            let url = prompt("URL (blank to skip): ")?;
            if !url.is_empty() {
                e.url = Some(url);
            }
            let secret = read_password("Password (blank to generate): ")?;
            e.password = if secret.is_empty() {
                generator::generate(Spec::default())
            } else {
                secret
            };
        }
    }
    v.add(e);
    vault::save(&paths, &v, pw.as_bytes())?;
    println!("Added.");
    Ok(())
}

fn rm(args: RmArgs) -> Result<()> {
    let paths = paths()?;
    require_vault(&paths)?;
    let pw = read_password("Master password: ")?;
    let mut v = vault::load(&paths.vault, pw.as_bytes())?;
    let target = v
        .entries
        .iter()
        .find(|e| e.id.to_string().starts_with(&args.id))
        .ok_or(Error::NotFound)?
        .id;
    v.remove(target);
    vault::save(&paths, &v, pw.as_bytes())?;
    println!("Removed {target}");
    Ok(())
}

fn generate(args: GenArgs) -> Result<()> {
    let format = generator::Format::parse(&args.format)
        .ok_or_else(|| Error::Msg(format!("unknown format: {}", args.format)))?;
    let spec = Spec {
        format,
        length: args.length,
        lower: true,
        upper: !args.no_upper,
        digits: !args.no_digits,
        symbols: !args.no_symbols,
    };
    let pw = generator::generate(spec);
    let bits = generator::entropy_bits(spec);
    println!("{pw}");
    eprintln!("~{bits:.0} bits of entropy ({})", format.label());
    Ok(())
}
