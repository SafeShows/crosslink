use clap::Parser;
use crosslink_bot::{Bot, BotConfig};
use crosslink_client::ConnectLink;

/// Fake Crosslink pilot: joins a server and flies craft on fake orbits.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// Connect link printed by crosslink-server (crosslink://host:port?...#sha256=...).
    link: ConnectLink,
    /// Player name; default bot-<seed>.
    #[arg(long)]
    name: Option<String>,
    /// Number of craft to fly.
    #[arg(long, default_value_t = 3)]
    craft: usize,
    /// Local clock speed vs. main time; 0.5 emulates a PC that runs physics at half speed.
    #[arg(long, default_value_t = 1.0)]
    sim_rate: f64,
    /// States per second per craft (PLAN: 2 Hz for craft on rails).
    #[arg(long, default_value_t = 2.0)]
    hz: f64,
    /// Seed for orbits and craft ids; default random. Bots on one server need different seeds.
    #[arg(long)]
    seed: Option<u64>,
    /// Fly a recording from the game mod ("Record local craft") instead of fake craft.
    #[arg(long)]
    replay: Option<std::path::PathBuf>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,quinn=warn".into()),
        )
        .init();
    let a = Args::parse();
    anyhow::ensure!(
        a.sim_rate > 0.0 && a.hz > 0.0,
        "--sim-rate and --hz must be > 0"
    );
    let seed = a.seed.unwrap_or_else(|| {
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        t.as_nanos() as u64 ^ (std::process::id() as u64) << 32
    });
    if let Some(csv) = &a.replay {
        let name = a.name.unwrap_or_else(|| "replay".into());
        return crosslink_bot::replay::replay(a.link, name, csv).await;
    }
    let cfg = BotConfig {
        name: a
            .name
            .unwrap_or_else(|| format!("bot-{:04x}", seed & 0xffff)),
        link: a.link,
        craft: a.craft,
        sim_rate: a.sim_rate,
        hz: a.hz,
        seed,
    };
    Bot::connect(cfg).await?.run().await
}
