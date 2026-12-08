//! M3 acceptance: two bots see each other's craft at the correct positions at matching ut.

use crosslink_bot::{Bot, BotConfig, FakeCraft, Seen, body};
use crosslink_client::ConnectLink;
use crosslink_orbit::{inertial_to_fixed, norm, sub};
use crosslink_server::{Server, config::Config};
use std::sync::{Arc, Mutex};
use std::time::Duration;

async fn start_server() -> (ConnectLink, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let (mut cfg, _) = Config::load_or_create(&dir.path().join("crosslink.toml")).unwrap();
    cfg.public_host = "127.0.0.1".into();
    cfg.bind = [127, 0, 0, 1].into();
    cfg.game_port = 0;
    cfg.wt_port = 0;
    cfg.web_port = 0;
    let server = Server::bind(&cfg).unwrap();
    let link = server.link.clone();
    tokio::spawn(server.run());
    (link, dir)
}

fn cfg(link: &ConnectLink, name: &str, craft: usize, seed: u64) -> BotConfig {
    BotConfig {
        link: link.clone(),
        name: name.into(),
        craft,
        sim_rate: 1.0,
        hz: 10.0,
        seed,
    }
}

fn sees_all(seen: &Mutex<Seen>, fleet: &[FakeCraft]) -> bool {
    let s = seen.lock().unwrap();
    fleet
        .iter()
        .all(|c| s.remote.contains_key(&c.id) && s.defined.contains(&c.id))
}

/// Every state the watcher holds for `fleet` must be exactly where that orbit puts the craft
/// at the state's own ut, in both frames, and that ut must be close to the watcher's own time.
fn check(seen: &Mutex<Seen>, fleet: &[FakeCraft]) {
    let s = seen.lock().unwrap();
    for c in fleet {
        let st = &s.remote[&c.id];
        let (pos, vel) = c.orbit.state_at(st.ut);
        let (pf, vf) = inertial_to_fixed(pos, vel, body::ROTATION_PERIOD, st.ut);
        assert!(
            norm(sub(st.pos_inertial, pos)) < 1e-6,
            "inertial position off"
        );
        assert!(
            norm(sub(st.vel_inertial, vel)) < 1e-9,
            "inertial velocity off"
        );
        assert!(norm(sub(st.pos_fixed, pf)) < 1e-6, "fixed position off");
        assert!(norm(sub(st.vel_fixed, vf)) < 1e-9, "fixed velocity off");
        assert!(norm(pos) > body::RADIUS + 150e3, "craft below 150 km");
        // Same subspace: the remote state is at most a few ticks older than our own clock.
        let lag = s.local_ut - st.ut;
        assert!(
            lag.abs() < 0.5,
            "remote ut {} vs local {}",
            st.ut,
            s.local_ut
        );
    }
}

#[tokio::test]
async fn two_bots_see_each_other_at_correct_positions() {
    let (link, _dir) = start_server().await;
    let a = Bot::connect(cfg(&link, "A", 3, 1)).await.unwrap();
    let b = Bot::connect(cfg(&link, "B", 2, 2)).await.unwrap();
    let (a_fleet, b_fleet) = (a.fleet.clone(), b.fleet.clone());
    let (a_seen, b_seen): (Arc<Mutex<Seen>>, _) = (a.seen.clone(), b.seen.clone());
    tokio::spawn(a.run());
    tokio::spawn(b.run());

    let ready = tokio::time::timeout(Duration::from_secs(10), async {
        while !(sees_all(&a_seen, &b_fleet) && sees_all(&b_seen, &a_fleet)) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    assert!(ready.is_ok(), "bots did not see each other's craft");

    // Check a few times while the craft move.
    for _ in 0..5 {
        check(&a_seen, &b_fleet);
        check(&b_seen, &a_fleet);
        tokio::time::sleep(Duration::from_millis(300)).await;
    }

    // Nobody receives its own craft back.
    let a_own = a_fleet
        .iter()
        .any(|c| a_seen.lock().unwrap().remote.contains_key(&c.id));
    assert!(!a_own, "A received its own craft");
}
