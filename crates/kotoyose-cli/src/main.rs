use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use kotoyose_domain::{ConfigV2, suggest_components};
use std::{fs, path::PathBuf};

#[derive(Parser)]
#[command(name = "kotoyose", version, about = "Kotoyose configuration tools")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    ValidateConfig {
        path: PathBuf,
    },
    Validate {
        #[arg(long)]
        config: PathBuf,
    },
    SuggestComponents {
        path: PathBuf,
    },
    Version,
}
fn main() -> Result<()> {
    match Cli::parse().command {
        Command::ValidateConfig { path } | Command::Validate { config: path } => {
            let config = ConfigV2::from_yaml_str(
                &fs::read_to_string(path).context("cannot read configuration")?,
            )?;
            for warning in config.warnings() {
                eprintln!("warning: {warning}");
            }
            println!("Configuration valid");
        }
        Command::SuggestComponents { path } => {
            let config = ConfigV2::from_yaml_str(
                &fs::read_to_string(path).context("cannot read configuration")?,
            )?;
            print!(
                "{}",
                serde_yaml_ng::to_string(&suggest_components(&config))?
            );
        }
        Command::Version => println!("kotoyose {}", env!("CARGO_PKG_VERSION")),
    }
    Ok(())
}
