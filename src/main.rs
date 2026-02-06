use anyhow::Result;
use clap::Parser;
use rvc::Cli;

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    rvc::app::run(cli).await
}
