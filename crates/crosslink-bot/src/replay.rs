//! `--replay`: joins as a second pilot that flies a recording made by the game mod's
//! "Record local craft" button, so one person can test the mod against real KSA states.

use anyhow::{Context, Result, bail, ensure};
use crosslink_client::{Client, ConnectLink};
use crosslink_protocol::*;
use std::collections::HashSet;
use std::path::Path;
use std::time::{Duration, Instant};
use tracing::info;

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub ut: f64,
    pub situation: String,
    pub body: u32,
    pub pos: [f64; 3],
    pub vel: [f64; 3],
    pub attitude: [f32; 4],
}

impl Row {
    fn coasting(&self) -> bool {
        self.situation == "Freefall"
    }
}

#[derive(Debug)]
pub struct Recording {
    pub ksa_build: String,
    pub rows: Vec<Row>,
}

/// Parses the mod's CSV: `# ksa_build=…`, a header line, then one row per frame.
pub fn parse(text: &str) -> Result<Recording> {
    let mut ksa_build = String::new();
    let mut rows = Vec::new();
    for (n, line) in text.lines().enumerate() {
        if let Some(b) = line.strip_prefix("# ksa_build=") {
            ksa_build = b.trim().to_string();
            continue;
        }
        if line.is_empty() || line.starts_with('#') || line.starts_with("ut,") {
            continue;
        }
        let f: Vec<&str> = line.split(',').collect();
        ensure!(
            f.len() == 13,
            "line {}: expected 13 fields, got {}",
            n + 1,
            f.len()
        );
        let num = |i: usize| -> Result<f64> {
            f[i].parse()
                .with_context(|| format!("line {}: field {}", n + 1, i + 1))
        };
        let v3 = |i: usize| -> Result<[f64; 3]> { Ok([num(i)?, num(i + 1)?, num(i + 2)?]) };
        rows.push(Row {
            ut: num(0)?,
            situation: f[1].to_string(),
            body: f[2]
                .parse()
                .with_context(|| format!("line {}: body", n + 1))?,
            pos: v3(3)?,
            vel: v3(6)?,
            attitude: [
                num(9)? as f32,
                num(10)? as f32,
                num(11)? as f32,
                num(12)? as f32,
            ],
        });
    }
    ensure!(rows.len() >= 2, "recording has fewer than 2 rows");
    ensure!(
        !ksa_build.is_empty(),
        "recording has no `# ksa_build=` line"
    );
    Ok(Recording { ksa_build, rows })
}

/// The row to show `elapsed` seconds into a replay that loops forever.
pub fn row_at(rows: &[Row], elapsed: f64) -> &Row {
    let t0 = rows[0].ut;
    let span = rows[rows.len() - 1].ut - t0;
    let t = if span > 0.0 { t0 + elapsed % span } else { t0 };
    let i = rows.partition_point(|r| r.ut <= t);
    &rows[i.saturating_sub(1)]
}

pub async fn replay(link: ConnectLink, name: String, csv: &Path) -> Result<()> {
    let rec = parse(
        &std::fs::read_to_string(csv).with_context(|| format!("reading {}", csv.display()))?,
    )?;
    // Saved by the mod next to the CSV; without it the game shows a stand-in vehicle.
    let gz_bytes = std::fs::read(csv.with_extension("xml.gz")).unwrap_or_default();
    info!(
        "replaying {} rows ({:.0} s), definition {} bytes",
        rec.rows.len(),
        rec.rows[rec.rows.len() - 1].ut - rec.rows[0].ut,
        gz_bytes.len()
    );
    let hello = Hello {
        protocol: PROTOCOL_VERSION,
        ksa_build: rec.ksa_build.clone(),
        mods: vec![],
        role_request: Role::Pilot,
        name,
        auth: None,
    };
    let mut client = Client::connect(&link, hello).await?;
    info!("connected to {link}");
    let craft_id = CraftId(rand_id());
    let start_ut = rec.rows[0].ut;
    client
        .send(&StreamMsg::CraftDefinition(CraftDefinition {
            craft_id,
            ut: start_ut,
            gz_bytes,
        }))
        .await?;

    let conn = client.conn.clone();
    let start = Instant::now();
    let mut seq = 0u32;
    let mut next_state = start;
    let mut tick = tokio::time::interval(Duration::from_millis(50));
    let mut client_time = tokio::time::interval(Duration::from_millis(500));
    let mut status = tokio::time::interval(Duration::from_secs(5));
    let mut remote: HashSet<CraftId> = HashSet::new();
    let mut main_ut = 0.0;
    loop {
        let row = row_at(&rec.rows, start.elapsed().as_secs_f64());
        tokio::select! {
            _ = tick.tick() => {
                let now = Instant::now();
                if now < next_state { continue; }
                // Same rates as the mod: 20 Hz under thrust, 2 Hz coasting.
                next_state = now + Duration::from_millis(if row.coasting() { 500 } else { 50 });
                seq += 1;
                client.send_datagram(&Datagram::CraftState(CraftState {
                    craft_id,
                    owner: None,
                    seq,
                    ut: row.ut,
                    body_id: BodyId(row.body),
                    pos_fixed: [0.0; 3],
                    vel_fixed: [0.0; 3],
                    pos_inertial: row.pos,
                    vel_inertial: row.vel,
                    attitude: row.attitude,
                    spin: [0.0; 3],
                    on_rails: row.coasting(),
                    landed: false,
                    flags: 0,
                }))?;
            }
            _ = client_time.tick() => {
                client.send_datagram(&Datagram::ClientTime(ClientTime { ut: row.ut, sim_rate: 1.0 }))?;
            }
            _ = status.tick() => {
                info!(
                    "ut {:.1} ({}), main {main_ut:.1}, seeing {} remote craft",
                    row.ut, row.situation, remote.len()
                );
            }
            d = conn.read_datagram() => match decode_datagram(&d?) {
                Ok(Datagram::CraftState(s)) => {
                    if remote.insert(s.craft_id) {
                        info!("remote craft {:016x}: r = {:.0} m around body {}", s.craft_id.0,
                            s.pos_inertial.iter().map(|x| x * x).sum::<f64>().sqrt(), s.body_id.0);
                    }
                }
                Ok(Datagram::Clock(c)) => main_ut = c.ut,
                _ => {}
            },
            m = client.recv() => match m? {
                StreamMsg::CraftDefinition(d) => info!("definition of {:016x}: {} bytes", d.craft_id.0, d.gz_bytes.len()),
                StreamMsg::CraftRemoved(r) => { remote.remove(&r.craft_id); }
                StreamMsg::Chat(c) => info!("<{}> {}", c.from, c.text),
                StreamMsg::Reject(r) => bail!("rejected: {}", r.reason),
                _ => {}
            },
        }
    }
}

fn rand_id() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    std::collections::hash_map::RandomState::new()
        .build_hasher()
        .finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    const CSV: &str = "# ksa_build=abc\nut,situation,body,px,py,pz,vx,vy,vz,qx,qy,qz,qw\n\
        10,Freefall,3,1,2,3,4,5,6,0,0,0,1\n\
        11,Maneuvering,3,1,2,3,4,5,6,0,0,0,1\n\
        12,Freefall,3,7,8,9,4,5,6,0,0,0,1\n";

    #[test]
    fn parses_and_loops() {
        let r = parse(CSV).unwrap();
        assert_eq!(r.ksa_build, "abc");
        assert_eq!(r.rows.len(), 3);
        assert_eq!(r.rows[2].pos, [7.0, 8.0, 9.0]);
        assert_eq!(row_at(&r.rows, 0.0).ut, 10.0);
        assert_eq!(row_at(&r.rows, 1.5).situation, "Maneuvering");
        assert_eq!(row_at(&r.rows, 2.5).ut, 10.0, "loops after the last row");
        assert!(parse("ut,x\n1,2\n").is_err());
    }
}
