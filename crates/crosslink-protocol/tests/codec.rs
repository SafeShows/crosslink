// Runs natively (`cargo test`) and in wasm (`wasm-pack test --node`).
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test as test;

use crosslink_protocol::*;

fn state() -> CraftState {
    CraftState {
        craft_id: CraftId(u64::MAX),
        owner: Some(SessionId(u64::MAX)),
        seq: u32::MAX,
        ut: 1.234e9,
        body_id: BodyId(u32::MAX),
        pos_fixed: [6.4e6, -1.0, f64::MAX],
        vel_fixed: [7.8e3, 0.5, -0.25],
        pos_inertial: [f64::MIN, 2.0, 3.0],
        vel_inertial: [1.0, 2.0, 3.0],
        attitude: [0.0, 0.0, 0.0, 1.0],
        spin: [0.1, 0.2, 0.3],
        on_rails: true,
        landed: false,
        flags: u32::MAX,
    }
}

fn datagrams() -> Vec<Datagram> {
    vec![
        Datagram::CraftState(state()),
        Datagram::CraftTelemetry(CraftTelemetry {
            craft_id: CraftId(7),
            seq: 3,
            delta_v: 3400.0,
            propellant: 1200.5,
            twr: 1.4,
        }),
        Datagram::Clock(Clock {
            ut: 100.0,
            rate: 4.0,
            paused: false,
        }),
        Datagram::ClientTime(ClientTime {
            ut: 99.5,
            sim_rate: 0.6,
        }),
    ]
}

fn stream_msgs() -> Vec<StreamMsg> {
    let s = SessionId(1);
    let r = ReqId(0xDEAD_BEEF);
    let c = CraftId(42);
    vec![
        StreamMsg::Hello(Hello {
            protocol: PROTOCOL_VERSION,
            ksa_build: "2026.12.1".into(),
            mods: vec![ModRef {
                id: "Core".into(),
                version: "1".into(),
            }],
            role_request: Role::Pilot,
            name: "Jeb".into(),
            auth: Some("ticket".into()),
        }),
        StreamMsg::Welcome(Welcome {
            session_id: s,
            granted_role: Role::FlightDirector,
            server_time: 5.0,
            world_id: "w".into(),
        }),
        StreamMsg::Reject(Reject {
            reason: "version mismatch".into(),
        }),
        StreamMsg::CraftDefinition(CraftDefinition {
            craft_id: c,
            ut: 1.0,
            gz_bytes: vec![0x1f, 0x8b, 0, 255],
        }),
        StreamMsg::CraftRemoved(CraftRemoved { craft_id: c }),
        StreamMsg::WarpRequest(WarpRequest { rate: 10.0 }),
        StreamMsg::WarpVote(WarpVote {
            rate: 10.0,
            approve: true,
        }),
        StreamMsg::SubspaceInfo(SubspaceInfo {
            offset_s: 3.5,
            state: SubspaceState::Behind,
        }),
        StreamMsg::SyncRequest,
        StreamMsg::SyncHold(SyncHold {
            with_session: s,
            until_ut: 50.0,
        }),
        StreamMsg::AuthorityChange(AuthorityChange {
            craft_id: c,
            authority: Authority::Owner(s),
            ut: 3.0,
            state: state(),
        }),
        StreamMsg::SystemSnapshot(SystemSnapshot {
            system_id: "SolSystem".into(),
            bodies: vec![
                BodyInfo {
                    id: BodyId(0),
                    name: "Sun".into(),
                    parent: None,
                    radius: 6.96e8,
                    gm: 1.327e20,
                    rotation_period: 2.2e6,
                    axial_tilt: 0.12,
                    orbit: None,
                },
                BodyInfo {
                    id: BodyId(3),
                    name: "Earth".into(),
                    parent: Some(BodyId(0)),
                    radius: 6.371e6,
                    gm: 3.986e14,
                    rotation_period: 86164.0,
                    axial_tilt: 0.409,
                    orbit: Some(OrbitElements {
                        semi_major_axis: 1.496e11,
                        eccentricity: 0.0167,
                        inclination: 0.0,
                        lan: 0.0,
                        arg_periapsis: 1.8,
                        mean_anomaly_at_epoch: 0.1,
                        epoch: 0.0,
                    }),
                },
            ],
        }),
        StreamMsg::Command(Command {
            cmd_id: CmdId(9),
            target_craft: c,
            kind: CommandKind::ManeuverNode {
                ut: 10.0,
                dv_prograde: 100.0,
                dv_normal: -1.0,
                dv_radial: 0.0,
            },
            issued_by: Some(s),
        }),
        StreamMsg::Command(Command {
            cmd_id: CmdId(10),
            target_craft: c,
            kind: CommandKind::GoNoGoPoll {
                question: "Go for TLI?".into(),
            },
            issued_by: None,
        }),
        StreamMsg::Command(Command {
            cmd_id: CmdId(11),
            target_craft: c,
            kind: CommandKind::Abort,
            issued_by: None,
        }),
        StreamMsg::Command(Command {
            cmd_id: CmdId(12),
            target_craft: c,
            kind: CommandKind::Message { text: "hi".into() },
            issued_by: None,
        }),
        StreamMsg::CommandAck(CommandAck {
            cmd_id: CmdId(9),
            status: CommandStatus::Accepted,
        }),
        StreamMsg::Chat(Chat {
            from: "Val".into(),
            text: "ünïcödé 🚀".into(),
        }),
        StreamMsg::DockRequest(DockRequest {
            req_id: r,
            from_craft: c,
            to_craft: CraftId(43),
        }),
        StreamMsg::DockOffer(DockOffer {
            req_id: r,
            from_owner: s,
            from_craft: c,
            to_craft: CraftId(43),
            expires_in_s: 60,
        }),
        StreamMsg::DockAnswer(DockAnswer {
            req_id: r,
            accept: true,
            pilot_after: PilotChoice::Them,
            undock_return: UndockReturn::OriginalOwners,
        }),
        StreamMsg::DockAgreed(DockAgreed {
            req_id: r,
            pilot_after: s,
            undock_return: UndockReturn::Pilot,
        }),
        StreamMsg::DockCancelled(DockCancelled {
            req_id: r,
            reason: "timeout".into(),
        }),
        StreamMsg::HandoffRequest(HandoffRequest {
            req_id: r,
            craft_id: c,
            kind: HandoffKind::Take,
            to_session: SessionId(2),
            duration_s: Some(600),
        }),
        StreamMsg::HandoffOffer(HandoffOffer {
            req_id: r,
            from: s,
            craft_id: c,
            kind: HandoffKind::Give,
            duration_s: None,
            expires_in_s: 60,
        }),
        StreamMsg::HandoffAnswer(HandoffAnswer {
            req_id: r,
            accept: false,
            duration_s: None,
        }),
        StreamMsg::HandoffDone(HandoffDone {
            req_id: r,
            craft_id: c,
            new_owner: SessionId(2),
            until_ut: Some(700.0),
        }),
        StreamMsg::HandoffCancelled(HandoffCancelled {
            req_id: r,
            reason: "declined".into(),
        }),
    ]
}

#[test]
fn datagram_round_trip() {
    for msg in datagrams() {
        let buf = encode_datagram(&msg).unwrap();
        assert_eq!(&buf[..4], b"XLNK");
        assert_eq!(decode_datagram(&buf).unwrap(), msg);
    }
}

#[test]
fn every_datagram_fits() {
    // Worst-case values (u64::MAX ids, f64::MAX) must still fit with room to spare.
    for msg in datagrams() {
        let len = encode_datagram(&msg).unwrap().len();
        assert!(len <= MAX_DATAGRAM_SIZE, "{msg:?} is {len} bytes");
    }
}

#[test]
fn datagram_rejects_bad_magic_and_oversize() {
    let mut buf = encode_datagram(&datagrams()[0]).unwrap();
    buf[0] = b'K';
    assert_eq!(decode_datagram(&buf), Err(CodecError::BadMagic));
    let big = vec![0u8; MAX_DATAGRAM_SIZE + 1];
    assert!(matches!(
        decode_datagram(&big),
        Err(CodecError::TooLarge { .. })
    ));
}

#[test]
fn frame_round_trip_all_variants() {
    for msg in stream_msgs() {
        let buf = encode_frame(&msg).unwrap();
        let (back, used) = decode_frame(&buf).unwrap().unwrap();
        assert_eq!(back, msg);
        assert_eq!(used, buf.len());
    }
}

#[test]
fn frames_decode_from_a_concatenated_stream_in_pieces() {
    let msgs = stream_msgs();
    let wire: Vec<u8> = msgs.iter().flat_map(|m| encode_frame(m).unwrap()).collect();

    // Feed 7 bytes at a time, like a socket would.
    let (mut buf, mut out) = (Vec::new(), Vec::new());
    for chunk in wire.chunks(7) {
        buf.extend_from_slice(chunk);
        while let Some((msg, used)) = decode_frame(&buf).unwrap() {
            out.push(msg);
            buf.drain(..used);
        }
    }
    assert_eq!(out, msgs);
    assert!(buf.is_empty());
}

#[test]
fn frame_rejects_oversize_length_before_reading_payload() {
    let len = (MAX_FRAME_SIZE as u32 + 1).to_le_bytes();
    assert!(matches!(
        decode_frame(&len),
        Err(CodecError::TooLarge { .. })
    ));
}

#[test]
fn garbage_is_an_error_not_a_panic() {
    assert!(decode_datagram(b"XLNK\xff\xff\xff\xff\xff").is_err());
    assert!(decode_frame(&[3, 0, 0, 0, 0xff, 0xff, 0xff]).is_err());
}
