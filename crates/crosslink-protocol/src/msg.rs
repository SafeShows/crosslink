//! Message types (PLAN §5.4). Units are SI; universe time (`ut`) is `f64` seconds.

use serde::{Deserialize, Serialize};

pub type Vec3 = [f64; 3];
/// Unit quaternion `[x, y, z, w]`.
pub type Quat = [f32; 4];

macro_rules! id {
    ($($(#[$m:meta])* $name:ident($t:ty);)*) => {$(
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        pub struct $name(pub $t);
    )*};
}

id! {
    /// Chosen by the pilot as a random `u64` when it first sends the `CraftDefinition`.
    CraftId(u64);
    /// One connection; assigned by the server in `Welcome`.
    SessionId(u64);
    /// Index of a body in the current `SystemSnapshot`.
    BodyId(u32);
    /// Chosen by the sender as a random `u64` (collisions are negligible).
    CmdId(u64);
    /// Chosen by the requesting client as a random `u64`; reused by the server in offers.
    ReqId(u64);
}

/// Granted by the server, never trusted from the client (PLAN §5.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Role {
    Pilot,
    Observer,
    Controller,
    FlightDirector,
    Simulator,
}

// ---------------------------------------------------------------- datagrams

/// Unreliable, latest-wins messages. One per datagram, ≤ `MAX_DATAGRAM_SIZE` encoded.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Datagram {
    CraftState(CraftState),
    CraftTelemetry(CraftTelemetry),
    Clock(Clock),
    ClientTime(ClientTime),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CraftState {
    pub craft_id: CraftId,
    /// Filled in by the server when relaying; `None` = server-owned.
    pub owner: Option<SessionId>,
    /// Per-craft, monotonically increasing; receivers drop stale ones.
    pub seq: u32,
    /// Universe time this state is valid for.
    pub ut: f64,
    pub body_id: BodyId,
    pub pos_fixed: Vec3,
    pub vel_fixed: Vec3,
    pub pos_inertial: Vec3,
    pub vel_inertial: Vec3,
    pub attitude: Quat,
    /// Angular velocity, rad/s.
    pub spin: [f32; 3],
    pub on_rails: bool,
    pub landed: bool,
    pub flags: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CraftTelemetry {
    pub craft_id: CraftId,
    pub seq: u32,
    /// m/s
    pub delta_v: f32,
    /// kg
    pub propellant: f32,
    pub twr: f32,
}

/// Server ("main") time, ~5 Hz.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Clock {
    pub ut: f64,
    pub rate: f64,
    pub paused: bool,
}

/// Where this client actually is, ~2 Hz.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClientTime {
    pub ut: f64,
    pub sim_rate: f32,
}

// ------------------------------------------------------------------ streams

/// Reliable, ordered messages, sent as length-prefixed frames on a stream.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum StreamMsg {
    Hello(Hello),
    Welcome(Welcome),
    Reject(Reject),

    CraftDefinition(CraftDefinition),
    CraftRemoved(CraftRemoved),

    WarpRequest(WarpRequest),
    WarpVote(WarpVote),
    SubspaceInfo(SubspaceInfo),
    SyncRequest,
    SyncHold(SyncHold),

    AuthorityChange(AuthorityChange),
    SystemSnapshot(SystemSnapshot),

    Command(Command),
    CommandAck(CommandAck),
    Chat(Chat),

    DockRequest(DockRequest),
    DockOffer(DockOffer),
    DockAnswer(DockAnswer),
    DockAgreed(DockAgreed),
    DockCancelled(DockCancelled),
    HandoffRequest(HandoffRequest),
    HandoffOffer(HandoffOffer),
    HandoffAnswer(HandoffAnswer),
    HandoffDone(HandoffDone),
    HandoffCancelled(HandoffCancelled),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModRef {
    pub id: String,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hello {
    pub protocol: u16,
    pub ksa_build: String,
    /// In load order.
    pub mods: Vec<ModRef>,
    pub role_request: Role,
    pub name: String,
    /// Login ticket / token; `None` = anonymous.
    pub auth: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Welcome {
    pub session_id: SessionId,
    pub granted_role: Role,
    pub server_time: f64,
    pub world_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Reject {
    /// Shown to the user.
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CraftDefinition {
    pub craft_id: CraftId,
    pub ut: f64,
    /// Gzipped game craft definition, opaque to the server.
    pub gz_bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CraftRemoved {
    pub craft_id: CraftId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WarpRequest {
    pub rate: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WarpVote {
    pub rate: f64,
    pub approve: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SubspaceState {
    Synced,
    Behind,
    CatchingUp,
    Held,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubspaceInfo {
    /// `main_ut - client_ut`.
    pub offset_s: f64,
    pub state: SubspaceState,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SyncHold {
    pub with_session: SessionId,
    pub until_ut: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Authority {
    Owner(SessionId),
    ServerOrbit,
    Simulator,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuthorityChange {
    pub craft_id: CraftId,
    pub authority: Authority,
    pub ut: f64,
    pub state: CraftState,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SystemSnapshot {
    pub system_id: String,
    pub bodies: Vec<BodyInfo>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BodyInfo {
    pub id: BodyId,
    pub name: String,
    /// `None` for the root body (star).
    pub parent: Option<BodyId>,
    /// m
    pub radius: f64,
    /// Gravitational parameter, m³/s².
    pub gm: f64,
    /// s
    pub rotation_period: f64,
    /// rad
    pub axial_tilt: f64,
    /// `None` for the root body.
    pub orbit: Option<OrbitElements>,
}

/// Classical Keplerian elements around `parent`. Angles in radians, distances in metres.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrbitElements {
    pub semi_major_axis: f64,
    pub eccentricity: f64,
    pub inclination: f64,
    pub lan: f64,
    pub arg_periapsis: f64,
    pub mean_anomaly_at_epoch: f64,
    pub epoch: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Command {
    pub cmd_id: CmdId,
    pub target_craft: CraftId,
    pub kind: CommandKind,
    /// Filled in by the server.
    pub issued_by: Option<SessionId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum CommandKind {
    ManeuverNode {
        ut: f64,
        dv_prograde: f64,
        dv_normal: f64,
        dv_radial: f64,
    },
    GoNoGoPoll {
        question: String,
    },
    Abort,
    Message {
        text: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CommandStatus {
    Delivered,
    Accepted,
    Rejected,
    Expired,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommandAck {
    pub cmd_id: CmdId,
    pub status: CommandStatus,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Chat {
    /// Filled in by the server.
    pub from: String,
    pub text: String,
}

// ------------------------------------------------- docking and handoff (§7.3)

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PilotChoice {
    Me,
    Them,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UndockReturn {
    OriginalOwners,
    Pilot,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DockRequest {
    pub req_id: ReqId,
    pub from_craft: CraftId,
    pub to_craft: CraftId,
}

/// Server -> both owners.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DockOffer {
    pub req_id: ReqId,
    pub from_owner: SessionId,
    pub from_craft: CraftId,
    pub to_craft: CraftId,
    /// Seconds of real time left to answer (relative, so client clock skew does not matter).
    pub expires_in_s: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DockAnswer {
    pub req_id: ReqId,
    pub accept: bool,
    pub pilot_after: PilotChoice,
    pub undock_return: UndockReturn,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DockAgreed {
    pub req_id: ReqId,
    pub pilot_after: SessionId,
    pub undock_return: UndockReturn,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DockCancelled {
    pub req_id: ReqId,
    pub reason: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HandoffKind {
    Take,
    Give,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HandoffRequest {
    pub req_id: ReqId,
    pub craft_id: CraftId,
    pub kind: HandoffKind,
    pub to_session: SessionId,
    /// `None` = until ended by either side.
    pub duration_s: Option<u32>,
}

/// Server -> other party.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HandoffOffer {
    pub req_id: ReqId,
    pub from: SessionId,
    pub craft_id: CraftId,
    pub kind: HandoffKind,
    pub duration_s: Option<u32>,
    /// Seconds of real time left to answer.
    pub expires_in_s: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HandoffAnswer {
    pub req_id: ReqId,
    pub accept: bool,
    pub duration_s: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HandoffDone {
    pub req_id: ReqId,
    pub craft_id: CraftId,
    pub new_owner: SessionId,
    /// Universe time the handoff ends, if timed.
    pub until_ut: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HandoffCancelled {
    pub req_id: ReqId,
    pub reason: String,
}
