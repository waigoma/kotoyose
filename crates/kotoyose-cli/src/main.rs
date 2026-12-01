use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use kotoyose_domain::ConfigV2;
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
    Version,
}
fn main() -> Result<()> {
    match Cli::parse().command {
        Command::ValidateConfig { path } | Command::Validate { config: path } => {
            ConfigV2::from_yaml_str(
                &fs::read_to_string(path).context("cannot read configuration")?,
            )?;
            println!("Configuration valid");
        }
        Command::Version => println!("kotoyose {}", env!("CARGO_PKG_VERSION")),
    }
    Ok(())
}
