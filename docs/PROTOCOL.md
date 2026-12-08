# Crosslink wire protocol

Source of truth: `crates/crosslink-protocol`. This file must change in the same commit as the
crate.

**Protocol version: 1** (`PROTOCOL_VERSION`)

## Transports

| | Game ↔ server | Browser ↔ server |
|---|---|---|
| Connection | QUIC, ALPN `xlnk/1`, port 50200/udp | WebTransport 50201/udp, or WebSocket on 50202/tcp |
| Unreliable | QUIC datagram | WebTransport datagram (WS: binary message) |
| Reliable | QUIC bidirectional stream | WebTransport stream (WS: binary message) |

Browsers:
- WebTransport: the browser opens one bidirectional stream and sends `Hello` first, exactly
  like a game client. With a self-signed cert it pins it with `serverCertificateHashes`
  (hash from `GET /api/info`).
- WebSocket (`wss://<host>:50202/ws`): each binary message is one encoded unit, either a
  datagram (starts with `XLNK`) or one stream frame (u32 length + postcard). They can't be
  confused: `XLNK` read as a frame length is far above `MAX_FRAME_SIZE`.
- The server refuses browser sessions unless it runs with `--dev-no-auth` (logins come in M9)
  and the `Origin` is the server's own page or listed in `web_origins`. Browsers are always
  granted `Observer`, whatever they ask for.
- `GET /api/info` returns `{ name, world_id, wt_port, cert_sha256, browser_feed }` as JSON.

## Encoding

All payloads are [postcard](https://docs.rs/postcard) (serde). Integers are varints, `f32`/`f64`
are little-endian IEEE 754, strings are UTF-8 with a varint length, `Option` is a `0`/`1` tag
followed by the value, enums are a varint variant index followed by the fields.

**Datagram** = `"XLNK"` (4 bytes) ++ postcard(`Datagram`). At most **1,200 bytes** in total,
including the magic. A receiver drops anything with the wrong magic or over the limit.

**Stream frame** = payload length as `u32` little-endian (4 bytes) ++ postcard(`StreamMsg`).
The payload is at most **16 MiB**. A receiver must reject a frame whose length is too large
before it buffers the payload. Frames are packed back to back on the stream.

## Compatibility rules

- Variants are encoded by **index**. New variants are only ever **appended** to an enum.
- Reordering or removing variants, or adding, removing or reordering fields, is a breaking
  change and bumps `PROTOCOL_VERSION`.
- The client opens one bidirectional stream; both directions of reliable traffic use it.
  The first frame a client sends on it is `Hello`. The server answers `Welcome`
  or `Reject`. After a `Reject` (for example when `protocol` does not match) the server closes
  the connection.

## Units and conventions

- SI units: metres, m/s, seconds, kg. Angles are radians.
- Universe time `ut` is an `f64` number of seconds. This is provisional until the Oxidizer
  spike (PLAN §11, item 5) confirms how KSA represents it.
- `Vec3` = `[f64; 3]`. Attitude is a unit quaternion `[x, y, z, w]` as `f32`, and `spin`
  (rad/s) is `[f32; 3]`.
- IDs are newtypes. The server assigns `SessionId(u64)` and `BodyId(u32)`. The sender picks
  `CraftId(u64)`, `CmdId(u64)` and `ReqId(u64)` at random.
  Until the `SystemSnapshot` exists (M6), game clients use KSA's `Astronomical.LookupIndex` of
  the parent body as `BodyId`; it matches between clients with the same build and mods.
- `CraftDefinition.gz_bytes` from a game client is gzip of the vehicle's KSA `VehicleData` XML
  (as in a save). Empty XML means "unknown vehicle": receivers show a stand-in.
- Positions and velocities from game clients are KSA CCI (inertial, centred on the parent
  body); `pos_fixed`/`vel_fixed` stay zero until M6.
- A pilot creates a craft by sending `CraftDefinition` with a new random `craft_id`; the
  server makes that session the owner. The server drops `CraftState`/`CraftTelemetry` for a
  craft it has no definition for, or that the sender does not own, so a client sends the
  definition first and waits briefly (or for any server message) before sending states.
- When the owner disconnects, the server removes the owner's craft and sends `CraftRemoved`.
  This is temporary: from M7 the server propagates the orbit of those craft instead.
- Fields documented as "filled in by the server" (`CraftState.owner`, `Command.issued_by`,
  `Chat.from`) are overwritten by the server and never trusted from a client.
- Offers carry `expires_in_s` (seconds left, relative), not an absolute time, so differences
  between clients' clocks don't matter. This differs from the `expires_ut` / `expires_at` in
  PLAN §5.4.

## Datagram messages (`Datagram`)

| # | Variant | Fields | Direction / rate |
|---|---|---|---|
| 0 | `CraftState` | `craft_id, owner: Option<SessionId>, seq: u32, ut, body_id, pos_fixed, vel_fixed, pos_inertial, vel_inertial, attitude, spin, on_rails, landed, flags: u32` | both; 20 Hz active, 2 Hz others |
| 1 | `CraftTelemetry` | `craft_id, seq: u32, delta_v: f32, propellant: f32, twr: f32` | both; full state at least every 1 s |
| 2 | `Clock` | `ut, rate: f64, paused` | server → all, ~5 Hz |
| 3 | `ClientTime` | `ut, sim_rate: f32` | client → server, ~2 Hz |

Each craft has a `seq` that only goes up; a receiver drops a state whose `seq` is not newer than
the last one it kept.

## Stream messages (`StreamMsg`)

| # | Variant | Fields |
|---|---|---|
| 0 | `Hello` | `protocol: u16, ksa_build, mods: Vec<ModRef{id, version}>, role_request: Role, name, auth: Option<String>` |
| 1 | `Welcome` | `session_id, granted_role: Role, server_time: f64, world_id: String` |
| 2 | `Reject` | `reason: String` |
| 3 | `CraftDefinition` | `craft_id, ut, gz_bytes: Vec<u8>` |
| 4 | `CraftRemoved` | `craft_id` |
| 5 | `WarpRequest` | `rate: f64` |
| 6 | `WarpVote` | `rate: f64, approve: bool` |
| 7 | `SubspaceInfo` | `offset_s: f64, state: SubspaceState` |
| 8 | `SyncRequest` | — |
| 9 | `SyncHold` | `with_session, until_ut` |
| 10 | `AuthorityChange` | `craft_id, authority: Authority, ut, state: CraftState` |
| 11 | `SystemSnapshot` | `system_id: String, bodies: Vec<BodyInfo>` |
| 12 | `Command` | `cmd_id, target_craft, kind: CommandKind, issued_by: Option<SessionId>` |
| 13 | `CommandAck` | `cmd_id, status: CommandStatus` |
| 14 | `Chat` | `from: String, text: String` |
| 15 | `DockRequest` | `req_id, from_craft, to_craft` |
| 16 | `DockOffer` | `req_id, from_owner, from_craft, to_craft, expires_in_s: u32` |
| 17 | `DockAnswer` | `req_id, accept, pilot_after: PilotChoice, undock_return: UndockReturn` |
| 18 | `DockAgreed` | `req_id, pilot_after: SessionId, undock_return` |
| 19 | `DockCancelled` | `req_id, reason` |
| 20 | `HandoffRequest` | `req_id, craft_id, kind: HandoffKind, to_session, duration_s: Option<u32>` |
| 21 | `HandoffOffer` | `req_id, from, craft_id, kind, duration_s: Option<u32>, expires_in_s: u32` |
| 22 | `HandoffAnswer` | `req_id, accept, duration_s: Option<u32>` |
| 23 | `HandoffDone` | `req_id, craft_id, new_owner, until_ut: Option<f64>` |
| 24 | `HandoffCancelled` | `req_id, reason` |

`SystemSnapshot` is accepted only from a game client whose account has the `FlightDirector`
role.

### Enums

| Enum | Variants (index order) |
|---|---|
| `Role` | `Pilot, Observer, Controller, FlightDirector, Simulator` |
| `SubspaceState` | `Synced, Behind, CatchingUp, Held` |
| `Authority` | `Owner(SessionId), ServerOrbit, Simulator` |
| `CommandKind` | `ManeuverNode{ut, dv_prograde, dv_normal, dv_radial}, GoNoGoPoll{question}, Abort, Message{text}` |
| `CommandStatus` | `Delivered, Accepted, Rejected, Expired` |
| `PilotChoice` | `Me, Them` |
| `UndockReturn` | `OriginalOwners, Pilot` |
| `HandoffKind` | `Take, Give` |

### Structs used inside messages

- `BodyInfo { id, name, parent: Option<BodyId>, radius, gm, rotation_period, axial_tilt, orbit: Option<OrbitElements> }`.
  For the root body, `parent` and `orbit` are `None`.
- `OrbitElements { semi_major_axis, eccentricity, inclination, lan, arg_periapsis, mean_anomaly_at_epoch, epoch }`.
