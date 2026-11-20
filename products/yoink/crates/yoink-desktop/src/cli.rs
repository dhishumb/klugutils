use crate::{clipboard, storage::FilesystemStorage};
use clap::{Args, Parser, Subcommand};
use std::io::{self, Write};
use std::time::Duration;
use yoink_core::{
    Error, Result,
    generator::{self, Spec},
    model::{Category, Entry},
    storage::VaultReader,
    vault,
};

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
    /// Adopt an existing vault file (e.g. one synced from your cloud drive).
    Adopt(AdoptArgs),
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
    /// Import logins from a Google Password Manager / Chrome CSV export.
    Import(ImportArgs),
}

#[derive(Debug, Args)]
pub struct AdoptArgs {
    /// Path to an existing yoink vault file. Supports `~/`.
    pub path: String,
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

#[derive(Debug, Args)]
pub struct ImportArgs {
    /// Path to the CSV exported from passwords.google.com or
    /// chrome://password-manager/settings (Edge and Brave use the same layout). Supports `~/`.
    pub file: String,
    /// Parse and report what would be imported, but don't touch the vault.
    #[arg(long)]
    pub dry_run: bool,
    /// Tag every imported entry so you can find them later (e.g. --tag google).
    #[arg(long)]
    pub tag: Option<String>,
    /// Import rows even when an identical credential already exists in the vault.
    #[arg(long)]
    pub allow_duplicates: bool,
    /// Delete the CSV after a successful import. It holds your passwords in plaintext.
    #[arg(long)]
    pub delete: bool,
}

pub fn run(cmd: Cmd) -> Result<()> {
    match cmd {
        Cmd::Init => init(),
        Cmd::Adopt(a) => adopt(a),
        Cmd::Ls(a) => ls(a),
        Cmd::Get(a) => get(a),
        Cmd::Add(a) => add(a),
        Cmd::Rm(a) => rm(a),
        Cmd::Gen(a) => generate(a),
        Cmd::Import(a) => import(a),
    }
}

fn adopt(args: AdoptArgs) -> Result<()> {
    use std::fs;
    use std::io::Read;

    let path = expand_tilde(&args.path);
    if !path.exists() {
        return Err(Error::Msg(format!("no file at {}", path.display())));
    }
    if path.is_dir() {
        return Err(Error::Msg(
            "path points to a directory, not a vault file".into(),
        ));
    }
    let mut header = [0u8; 8];
    let mut f = fs::File::open(&path)?;
    f.read_exact(&mut header).map_err(|_| Error::BadFormat)?;
    if &header != yoink_core::crypto::MAGIC {
        return Err(Error::Msg(
            "file is not a yoink vault (wrong magic bytes)".into(),
        ));
    }

    let cfg = crate::config::AppConfig {
        vault_path: Some(path.clone()),
    };
    cfg.save()?;
    println!("Adopted vault at {}", path.display());
    println!("Next: run `yoink ls` or launch the TUI to unlock.");
    Ok(())
}

fn expand_tilde(s: &str) -> std::path::PathBuf {
    if let Some(stripped) = s.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME") {
            return std::path::PathBuf::from(home).join(stripped);
        }
    }
    std::path::PathBuf::from(s)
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

fn storage() -> Result<FilesystemStorage> {
    FilesystemStorage::discover()
}

fn require_vault(s: &FilesystemStorage) -> Result<()> {
    if !s.exists() {
        return Err(Error::Msg(format!(
            "no vault at {}. run `yoink init` first.",
            s.vault.display()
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
    let s = storage()?;
    s.ensure_data_dir()?;
    if s.exists() {
        return Err(Error::Msg(format!(
            "vault already exists at {}",
            s.vault.display()
        )));
    }
    let pw1 = read_password("Choose master password: ")?;
    let pw2 = read_password("Confirm master password: ")?;
    if pw1 != pw2 {
        return Err(Error::Msg("passwords did not match".into()));
    }
    if pw1.len() < 8 {
        return Err(Error::Msg(
            "master password must be at least 8 chars".into(),
        ));
    }
    vault::init(&s, pw1.as_bytes())?;
    println!("Created vault at {}", s.vault.display());
    Ok(())
}

fn ls(args: LsArgs) -> Result<()> {
    let s = storage()?;
    require_vault(&s)?;
    let pw = read_password("Master password: ")?;
    let v = vault::load(&s, pw.as_bytes())?;
    let filter = args.category.as_deref().map(parse_category);
    for e in &v.entries {
        if let Some(c) = &filter {
            if &e.category != c {
                continue;
            }
        }
        let short = &e.id.to_string()[..8];
        let user = e.username.as_deref().unwrap_or("-");
        println!(
            "{}  {:<12}  {:<28}  {}",
            short,
            e.category.label(),
            e.title,
            user
        );
    }
    Ok(())
}

fn get(args: GetArgs) -> Result<()> {
    let s = storage()?;
    require_vault(&s)?;
    let pw = read_password("Master password: ")?;
    let v = vault::load(&s, pw.as_bytes())?;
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
        let secs = v.settings.clipboard_clear_secs.max(1);
        clipboard::copy_with_autoclear(&e.password, Duration::from_secs(secs))?;
        println!("Copied password for {} (clears in {secs}s)", e.title);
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
    let s = storage()?;
    require_vault(&s)?;
    let pw = read_password("Master password: ")?;
    let mut v = vault::load(&s, pw.as_bytes())?;
    let category = parse_category(&args.category);
    let title = prompt("Title: ")?;
    let mut e = Entry::new(category.clone(), title);
    match category {
        Category::CreditCard => {
            let mut card = yoink_core::model::CardFields::default();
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
    vault::save(&s, &v, pw.as_bytes())?;
    println!("Added.");
    Ok(())
}

fn rm(args: RmArgs) -> Result<()> {
    let s = storage()?;
    require_vault(&s)?;
    let pw = read_password("Master password: ")?;
    let mut v = vault::load(&s, pw.as_bytes())?;
    let target = v
        .entries
        .iter()
        .find(|e| e.id.to_string().starts_with(&args.id))
        .ok_or(Error::NotFound)?
        .id;
    v.remove(target);
    vault::save(&s, &v, pw.as_bytes())?;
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

fn import(args: ImportArgs) -> Result<()> {
    use std::fs;
    use yoink_core::import::{self, ImportOptions};

    let path = expand_tilde(&args.file);
    if !path.is_file() {
        return Err(Error::Msg(format!("no file at {}", path.display())));
    }
    // Parse before asking for the master password so a bad file fails fast.
    let mut bytes = fs::read(&path)?;
    let (rows, skipped_empty) = import::parse_google_csv(&bytes)?;
    yoink_core::crypto::scrub(&mut bytes);
    if rows.is_empty() {
        println!("Nothing to import: {} rows, all empty.", skipped_empty);
        return Ok(());
    }

    let s = storage()?;
    require_vault(&s)?;
    let pw = read_password("Master password: ")?;
    let mut v = vault::load(&s, pw.as_bytes())?;

    let opts = ImportOptions {
        tag: args.tag.clone(),
        allow_duplicates: args.allow_duplicates,
    };
    let report = import::plan(&v, rows, skipped_empty, &opts);

    println!();
    for e in &report.new_entries {
        let user = e.username.as_deref().unwrap_or("-");
        println!("  + {:<32}  {}", e.title, user);
    }
    for d in &report.duplicates {
        println!("  = {d}  (already in vault, skipped)");
    }
    println!();
    println!(
        "{} new, {} duplicate{}, {} empty row{} skipped",
        report.new_entries.len(),
        report.duplicates.len(),
        if report.duplicates.len() == 1 {
            ""
        } else {
            "s"
        },
        report.skipped_empty,
        if report.skipped_empty == 1 { "" } else { "s" },
    );

    if args.dry_run {
        println!("Dry run — vault not modified.");
        return Ok(());
    }
    if report.new_entries.is_empty() {
        println!("Vault not modified.");
    } else {
        let n = report.new_entries.len();
        for e in report.new_entries {
            v.add(e);
        }
        vault::save(&s, &v, pw.as_bytes())?;
        println!(
            "Imported {n} entr{} into {}",
            if n == 1 { "y" } else { "ies" },
            s.vault.display()
        );
    }

    if args.delete {
        // Best effort: overwrite then unlink. On SSDs / APFS the old
        // blocks may survive regardless, but this beats leaving the
        // plaintext sitting in ~/Downloads.
        let len = fs::metadata(&path).map(|m| m.len()).unwrap_or(0) as usize;
        let _ = fs::write(&path, vec![0u8; len]);
        fs::remove_file(&path)?;
        println!("Deleted {}", path.display());
    } else {
        println!();
        println!(
            "Reminder: {} contains your passwords in plaintext.",
            path.display()
        );
        println!("Delete it (or re-run with --delete) and empty the Trash.");
    }
    Ok(())
}
