//! `mandara companion`: list, check, install and remove the first-party
//! companion executables that live beside `mandara` (`mandara-agent`, the
//! on-device AI agent; `mandara-wallgen`, the wallpaper generator;
//! `mandara-boot-look`, Boot look). Plain file work on this install; no
//! running shell is needed. Logic in
//! `mandara_services::self_update::companions`.

use anyhow::{Result, bail};
use clap::{Args, Subcommand};
use mandara_i18n::tr;
use mandara_services::self_update::{Progress, companions, human_size};

#[derive(Args)]
pub struct CompanionArgs {
    #[command(subcommand)]
    action: Option<Action>,
}

#[derive(Subcommand)]
enum Action {
    /// Every companion and whether it is installed (the default).
    List {
        /// Machine-readable answer.
        #[arg(long)]
        json: bool,
    },
    /// One companion's status: installed version, protocol, where it lives.
    Status {
        /// Companion id (`agent`); every companion when omitted.
        id: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Install a companion for exactly this version of Mandara, from its
    /// signed release (also how to repair or update one).
    Install { id: String },
    /// Remove a companion (and its rollback copy).
    Remove { id: String },
}

fn find(id: &str) -> Result<&'static companions::Companion> {
    companions::find(id).ok_or_else(|| {
        let known: Vec<&str> = companions::ALL.iter().map(|c| c.id).collect();
        anyhow::anyhow!("no companion called {id:?} (known: {})", known.join(", "))
    })
}

fn print_progress(p: Progress) {
    if let Progress::Step(s) = p {
        eprintln!("  {s}");
    }
}

fn line(s: &companions::Status) -> String {
    let size = s.size.map(|b| format!(" · {}", human_size(b))).unwrap_or_default();
    format!("{:<8} {:<16} {}{size}", s.id, s.binary, s.describe())
}

pub fn main(args: CompanionArgs) -> Result<()> {
    match args.action.unwrap_or(Action::List { json: false }) {
        Action::List { json } | Action::Status { id: None, json } => {
            let all = companions::statuses();
            if json {
                println!("{}", serde_json::to_string_pretty(&all)?);
            } else {
                for s in &all {
                    println!("{}", line(s));
                }
            }
            Ok(())
        }
        Action::Status { id: Some(id), json } => {
            let s = companions::status(find(&id)?);
            if json {
                println!("{}", serde_json::to_string_pretty(&s)?);
            } else {
                println!("{} ({})", tr(s.title), s.id);
                println!("  {}", s.describe());
                if !s.path.as_os_str().is_empty() {
                    println!("  {}", s.path.display());
                }
                if let Some(why) = &s.note {
                    println!("  {why}");
                }
            }
            Ok(())
        }
        Action::Install { id } => {
            let c = find(&id)?;
            let path = companions::install(c, &print_progress).map_err(anyhow::Error::msg)?;
            let s = companions::status(c);
            println!("installed {} ({})", path.display(), s.describe());
            if !s.usable() {
                bail!("{} isn't ready for this Mandara: {}", path.display(), s.describe());
            }
            Ok(())
        }
        Action::Remove { id } => {
            let path = companions::remove(find(&id)?).map_err(anyhow::Error::msg)?;
            println!("removed {}", path.display());
            Ok(())
        }
    }
}
