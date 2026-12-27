//! `mandara icons`: Mandara's icon set, without a running shell.

use std::sync::atomic::AtomicBool;

use anyhow::Result;
use mandara_services::icons::standard::{self, Outcome};

#[derive(clap::Args, Debug)]
pub struct IconsArgs {
    #[command(subcommand)]
    action: Option<Action>,
}

#[derive(clap::Subcommand, Debug)]
enum Action {
    /// Install the set where it is missing and use it, once: does nothing
    /// when it was offered before, and keeps an icon theme you chose. Used
    /// by `mandara install`.
    Setup,
    /// Install the set where it is missing, without changing what you use.
    Install,
    /// Don't install it by itself (Studio → Maintenance still can).
    Skip,
}

pub fn main(args: IconsArgs) -> Result<()> {
    let name = standard::name();
    let stop = AtomicBool::new(false);
    match args.action {
        None => println!("{name}: {}", if standard::installed() { "installed" } else { "not installed: `mandara icons install`" }),
        Some(Action::Setup) => match standard::set_up(&|_| {}, &stop).map_err(anyhow::Error::msg)? {
            Outcome::Before => println!("{name} was offered before: your icons stay as they are"),
            Outcome::Yours => println!("you chose your own icon theme: it stays"),
            Outcome::InUse => println!("Mandara uses the {name} icons"),
        },
        Some(Action::Install) => match standard::ensure(&|_| {}, &stop).map_err(anyhow::Error::msg)? {
            true => {
                println!("{name} is installed");
                // A running shell looks its icons up again.
                if std::env::var_os("MANDARA_NO_IPC").is_none() {
                    let _ = crate::ipc::send(&mandara_config::paths::ipc_socket(), &["icons".to_string(), "reload".to_string()]);
                }
            }
            false => println!("{name} was already installed"),
        },
        Some(Action::Skip) => {
            standard::skip().map_err(anyhow::Error::msg)?;
            println!("{name} won't be installed by itself");
        }
    }
    Ok(())
}
