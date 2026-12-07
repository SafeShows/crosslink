//! Test client that joins as a Pilot and flies fake craft on Keplerian orbits around a
//! fake Earth. Its local clock runs at `sim_rate` × main rate, to emulate a slow PC.

use anyhow::Result;
use crosslink_client::{Client, ConnectLink};
use crosslink_orbit::{Orbit, inertial_to_fixed};
use crosslink_protocol::*;
use std::collections::{HashMap, HashSet};
use std::f64::consts::{PI, TAU};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tracing::info;

pub mod replay;

/// Fake central body until the bot can use a real `SystemSnapshot` (M6).
pub mod body {
    use crosslink_protocol::BodyId;
    pub const ID: BodyId = BodyId(0);
    pub const MU: f64 = 3.986004418e14;
    pub const RADIUS: f64 = 6.371e6;
    pub const ROTATION_PERIOD: f64 = 86164.0;
}

pub struct BotConfig {
    pub link: ConnectLink,
    pub name: String,
    pub craft: usize,
    /// Local clock speed relative to main time; < 1 emulates a slow PC.
    pub sim_rate: f64,
    /// States per second per craft.
    pub hz: f64,
    pub seed: u64,
}

#[derive(Debug, Clone)]
pub struct FakeCraft {
    pub id: CraftId,
    pub orbit: Orbit,
}

impl FakeCraft {
    pub fn state(&self, seq: u32, ut: f64) -> CraftState {
        let (pos, vel) = self.orbit.state_at(ut);
        let (pos_fixed, vel_fixed) = inertial_to_fixed(pos, vel, body::ROTATION_PERIOD, ut);
        CraftState {
            craft_id: self.id,
            owner: None,
            seq,
            ut,
            body_id: body::ID,
            pos_fixed,
            vel_fixed,
            pos_inertial: pos,
            vel_inertial: vel,
            attitude: [0.0, 0.0, 0.0, 1.0],
            spin: [0.0; 3],
            on_rails: true,
            landed: false,
            flags: 0,
        }
    }
}

/// `n` random low orbits (periapsis ≥ 150 km), reproducible from `seed`.
pub fn fleet(seed: u64, n: usize) -> Vec<FakeCraft> {
    let mut rng = Rng(seed);
    (0..n)
        .map(|_| {
            let a = body::RADIUS + 200e3 + rng.f64() * 1800e3;
            let max_e = (1.0 - (body::RADIUS + 150e3) / a).min(0.05);
            FakeCraft {
                id: CraftId(rng.next()),
                orbit: Orbit::new(
                    body::MU,
                    OrbitElements {
                        semi_major_axis: a,
                        eccentricity: rng.f64() * max_e,
                        inclination: rng.f64() * PI,
                        lan: rng.f64() * TAU,
                        arg_periapsis: rng.f64() * TAU,
                        mean_anomaly_at_epoch: rng.f64() * TAU,
                        epoch: 0.0,
                    },
                ),
            }
        })
        .collect()
}

/// What the bot has learned from the server; shared so tests can inspect it.
#[derive(Debug, Default)]
pub struct Seen {
    pub defined: HashSet<CraftId>,
    pub remote: HashMap<CraftId, CraftState>,
    pub main_ut: f64,
    pub local_ut: f64,
}

pub struct Bot {
    client: Client,
    cfg: BotConfig,
    pub fleet: Vec<FakeCraft>,
    pub seen: Arc<Mutex<Seen>>,
}

impl Bot {
    pub async fn connect(cfg: BotConfig) -> Result<Self> {
        let hello = Hello {
            protocol: PROTOCOL_VERSION,
            ksa_build: "crosslink-bot".into(),
            mods: vec![],
            role_request: Role::Pilot,
            name: cfg.name.clone(),
            auth: None,
        };
        let client = Client::connect(&cfg.link, hello).await?;
        info!(
            session = client.welcome.session_id.0,
            "connected to {}", cfg.link
        );
        Ok(Self {
            fleet: fleet(cfg.seed, cfg.craft),
            seen: Arc::default(),
            client,
            cfg,
        })
    }

    pub async fn run(mut self) -> Result<()> {
        let mut ut = self.client.welcome.server_time;
        for c in &self.fleet {
            let def = CraftDefinition {
                craft_id: c.id,
                ut,
                gz_bytes: b"crosslink-bot".to_vec(),
            };
            self.client.send(&StreamMsg::CraftDefinition(def)).await?;
        }

        let conn = self.client.conn.clone();
        let mut rate = 1.0; // main rate × not paused, from the latest Clock
        let mut last = Instant::now();
        let mut seq = 0u32;
        let mut states = tokio::time::interval(Duration::from_secs_f64(1.0 / self.cfg.hz));
        let mut client_time = tokio::time::interval(Duration::from_millis(500));
        let mut status = tokio::time::interval(Duration::from_secs(5));

        loop {
            // Local clock: real time × sim_rate × main rate (PLAN §6.2).
            let now = Instant::now();
            ut += (now - last).as_secs_f64() * self.cfg.sim_rate * rate;
            last = now;
            self.seen.lock().unwrap().local_ut = ut;

            tokio::select! {
                _ = states.tick() => {
                    seq += 1;
                    for c in &self.fleet {
                        self.client.send_datagram(&Datagram::CraftState(c.state(seq, ut)))?;
                    }
                }
                _ = client_time.tick() => {
                    let msg = ClientTime { ut, sim_rate: self.cfg.sim_rate as f32 };
                    self.client.send_datagram(&Datagram::ClientTime(msg))?;
                }
                _ = status.tick() => {
                    let s = self.seen.lock().unwrap();
                    info!(
                        "ut {ut:.1}, main {:.1} (behind {:.1} s), flying {}, seeing {} remote",
                        s.main_ut, s.main_ut - ut, self.fleet.len(), s.remote.len()
                    );
                }
                d = conn.read_datagram() => {
                    let mut s = self.seen.lock().unwrap();
                    match decode_datagram(&d?) {
                        Ok(Datagram::CraftState(st)) => { s.remote.insert(st.craft_id, st); }
                        Ok(Datagram::Clock(c)) => {
                            s.main_ut = c.ut;
                            rate = if c.paused { 0.0 } else { c.rate };
                        }
                        _ => {}
                    }
                }
                m = self.client.recv() => {
                    let mut s = self.seen.lock().unwrap();
                    match m? {
                        StreamMsg::CraftDefinition(d) => { s.defined.insert(d.craft_id); }
                        StreamMsg::CraftRemoved(r) => {
                            s.defined.remove(&r.craft_id);
                            s.remote.remove(&r.craft_id);
                        }
                        StreamMsg::Chat(c) => info!("<{}> {}", c.from, c.text),
                        _ => {}
                    }
                }
            }
        }
    }
}

/// splitmix64: tiny, deterministic, good enough for fake orbits and ids.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn f64(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
}
