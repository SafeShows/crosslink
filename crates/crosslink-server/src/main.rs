use clap::Parser;
use crosslink_server::{Server, config::Config};
use std::path::PathBuf;

/// Crosslink dedicated server for Kitten Space Agency. Runs without the game installed.
///
/// On first run it writes a config file with defaults next to a data folder, creates a
/// self-signed certificate and prints the connect link players paste into the mod.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// Config file; created with defaults if missing.
    #[arg(
        long,
        short,
        default_value = "crosslink.toml",
        env = "CROSSLINK_CONFIG"
    )]
    config: PathBuf,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,quinn=warn".into()),
        )
        .init();
    let args = Args::parse();
    let (cfg, created) = Config::load_or_create(&args.config)?;
    let server = Server::bind(&cfg)?;

    println!(
        "Crosslink server \"{}\" v{} (protocol v{})",
        cfg.name,
        env!("CARGO_PKG_VERSION"),
        crosslink_protocol::PROTOCOL_VERSION
    );
    if created {
        println!("First run: wrote {} with defaults.", args.config.display());
        println!("  Set public_host in it to the name or IP players use to reach you.");
    }
    println!(
        "  Open this port in your firewall/router: {}/udp (game)",
        server.local_addr().port()
    );
    println!("  Data folder: {}", cfg.data_dir.display());
    println!(
        "  Self-signed certificate valid until {}",
        server.cert_expires.date()
    );
    println!();
    println!("  Connect link: {}", server.link);
    println!();
    server.run().await
}
