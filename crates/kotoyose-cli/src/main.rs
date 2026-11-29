use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use kotoyose_cli::migrate::migrate_v1_yaml;
use kotoyose_domain::ConfigV2;
use std::{fs, path::PathBuf};

#[derive(Parser)]
#[command(name = "kotoyose", version, about = "Kotoyose v2 configuration tools")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    MigrateConfig {
        input: PathBuf,
        #[arg(long)]
        out: Option<PathBuf>,
        #[arg(long)]
        check: bool,
    },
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
        Command::MigrateConfig { input, out, check } => {
            let source = fs::read_to_string(input).context("cannot read input configuration")?;
            let report = migrate_v1_yaml(&source)?;
            for warning in &report.warnings {
                eprintln!("warning: {warning}");
            }
            if check {
                println!("Configuration migration validated");
            } else if let Some(out) = out {
                // 秘密値を含み得るため、新規ファイルは所有者だけに読み書きを許す。
                let mut options = fs::OpenOptions::new();
                options.write(true).create_new(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    options.mode(0o600);
                }
                let mut file = options.open(out).context(
                    "cannot create output configuration (existing files are not overwritten)",
                )?;
                use std::io::Write;
                file.write_all(report.config.to_yaml_string()?.as_bytes())
                    .context("cannot write output configuration")?;
            } else {
                print!("{}", report.config.to_yaml_string()?);
            }
        }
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
