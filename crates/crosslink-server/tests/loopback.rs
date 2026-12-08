//! M2 acceptance: two in-process clients over loopback QUIC.
//! A's states reach B; B cannot send states for A's craft; an observer does not start the clock.

use anyhow::Result;
use crosslink_client::{Client, ConnectLink, Rejected};
use crosslink_protocol::*;
use crosslink_server::{Server, config::Config};
use std::time::Duration;
use tokio::time::timeout;

const T: Duration = Duration::from_secs(5);

async fn start() -> (ConnectLink, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let (mut cfg, created) = Config::load_or_create(&dir.path().join("crosslink.toml")).unwrap();
    assert!(created);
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

fn hello(name: &str, role: Role) -> Hello {
    Hello {
        protocol: PROTOCOL_VERSION,
        ksa_build: "test-build".into(),
        mods: vec![ModRef {
            id: "Core".into(),
            version: "1".into(),
        }],
        role_request: role,
        name: name.into(),
        auth: None,
    }
}

fn state(craft: u64, seq: u32, x: f64) -> CraftState {
    CraftState {
        craft_id: CraftId(craft),
        owner: None,
        seq,
        ut: seq as f64,
        body_id: BodyId(3),
        pos_fixed: [x, 0.0, 0.0],
        vel_fixed: [0.0; 3],
        pos_inertial: [x, 0.0, 0.0],
        vel_inertial: [0.0, 7800.0, 0.0],
        attitude: [0.0, 0.0, 0.0, 1.0],
        spin: [0.0; 3],
        on_rails: true,
        landed: false,
        flags: 0,
    }
}

fn define(craft: u64) -> StreamMsg {
    StreamMsg::CraftDefinition(CraftDefinition {
        craft_id: CraftId(craft),
        ut: 0.0,
        gz_bytes: vec![1, 2, 3],
    })
}

/// Next datagram matching `f`, skipping others (mostly `Clock`).
async fn next_dgram<T>(c: &Client, f: impl Fn(Datagram) -> Option<T>) -> T {
    timeout(T, async {
        loop {
            if let Some(v) = f(c.recv_datagram().await.unwrap()) {
                return v;
            }
        }
    })
    .await
    .expect("timed out waiting for datagram")
}

fn craft_state(d: Datagram) -> Option<CraftState> {
    match d {
        Datagram::CraftState(s) => Some(s),
        _ => None,
    }
}

#[tokio::test]
async fn states_relay_and_ownership_is_enforced() -> Result<()> {
    let (link, _dir) = start().await;
    let mut a = Client::connect(&link, hello("A", Role::Pilot)).await?;
    let mut b = Client::connect(&link, hello("B", Role::Pilot)).await?;
    let obs = Client::connect(&link, hello("O", Role::Observer)).await?;
    assert_eq!(a.welcome.granted_role, Role::Pilot);
    assert_ne!(a.welcome.session_id, b.welcome.session_id);
    assert!(
        a.conn.max_datagram_size().unwrap() >= MAX_DATAGRAM_SIZE,
        "QUIC path cannot carry MAX_DATAGRAM_SIZE"
    );

    // A registers craft 1; B learning about it proves the server processed it.
    a.send(&define(1)).await?;
    match timeout(T, b.recv()).await?? {
        StreamMsg::CraftDefinition(d) => assert_eq!(d.craft_id, CraftId(1)),
        other => panic!("expected definition, got {other:?}"),
    }

    // A's state reaches B, stamped with A as owner.
    a.send_datagram(&Datagram::CraftState(state(1, 1, 100.0)))?;
    let got = next_dgram(&b, craft_state).await;
    assert_eq!(
        (got.craft_id, got.seq, got.pos_fixed[0]),
        (CraftId(1), 1, 100.0)
    );
    assert_eq!(got.owner, Some(a.welcome.session_id));

    // B tries to hijack craft 1 (higher seq, marker position), and to claim it via a definition.
    b.send(&define(1)).await?;
    b.send_datagram(&Datagram::CraftState(state(1, 99, -1.0)))?;
    tokio::time::sleep(Duration::from_millis(200)).await;
    a.send_datagram(&Datagram::CraftState(state(1, 2, 200.0)))?;

    // The observer sees A's states only, and the stale seq-1-after-2 resend is dropped too.
    a.send_datagram(&Datagram::CraftState(state(1, 1, 300.0)))?;
    let mut seen = Vec::new();
    let _ = timeout(Duration::from_millis(700), async {
        loop {
            if let Datagram::CraftState(s) = obs.recv_datagram().await.unwrap() {
                seen.push((s.seq, s.pos_fixed[0]));
            }
        }
    })
    .await;
    assert_eq!(seen, vec![(1, 100.0), (2, 200.0)]);

    // A still owns craft 1: B's definition was not relayed to A.
    let leaked = timeout(Duration::from_millis(300), a.recv()).await;
    assert!(leaked.is_err(), "A received {leaked:?}");

    // When A leaves, its craft is removed for everyone.
    a.conn.close(0u32.into(), b"");
    match timeout(T, b.recv()).await?? {
        StreamMsg::CraftRemoved(r) => assert_eq!(r.craft_id, CraftId(1)),
        other => panic!("expected removal, got {other:?}"),
    }
    Ok(())
}

#[tokio::test]
async fn observer_does_not_start_the_clock() -> Result<()> {
    let (link, _dir) = start().await;
    let clock = |d| match d {
        Datagram::Clock(c) => Some(c),
        _ => None,
    };

    let obs = Client::connect(&link, hello("O", Role::Observer)).await?;
    let c1 = next_dgram(&obs, clock).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let c2 = next_dgram(&obs, clock).await;
    assert!(c1.paused && c2.paused);
    assert_eq!(c1.ut, c2.ut, "main time moved with only an observer");

    let pilot = Client::connect(&link, hello("P", Role::Pilot)).await?;
    let running = next_dgram(&obs, |d| clock(d).filter(|c| !c.paused)).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let later = next_dgram(&obs, clock).await;
    assert!(
        later.ut > running.ut,
        "main time did not advance with a pilot"
    );

    // Back to observer only: paused again.
    pilot.conn.close(0u32.into(), b"");
    next_dgram(&obs, |d| clock(d).filter(|c| c.paused)).await;
    Ok(())
}

#[tokio::test]
async fn bad_hellos_are_rejected_with_a_reason() -> Result<()> {
    let (link, _dir) = start().await;
    let reason = |r: anyhow::Result<Client>| match r {
        Err(e) => e.downcast::<Rejected>().expect("not a Reject").0,
        Ok(_) => panic!("accepted"),
    };

    let mut old = hello("A", Role::Pilot);
    old.protocol = PROTOCOL_VERSION + 1;
    assert!(reason(Client::connect(&link, old).await).contains("protocol"));

    let fd = hello("A", Role::FlightDirector);
    assert!(reason(Client::connect(&link, fd).await).contains("login"));

    // The first pilot fixes the game build + mods; a different one is turned away.
    let _first = Client::connect(&link, hello("A", Role::Pilot)).await?;
    let mut other = hello("B", Role::Pilot);
    other.mods.push(ModRef {
        id: "Extra".into(),
        version: "1".into(),
    });
    assert!(reason(Client::connect(&link, other).await).contains("mismatch"));
    Ok(())
}

#[tokio::test]
async fn wrong_cert_hash_is_refused() {
    let (mut link, _dir) = start().await;
    link.cert_sha256 = Some([0; 32]);
    assert!(
        Client::connect(&link, hello("A", Role::Pilot))
            .await
            .is_err()
    );
}
