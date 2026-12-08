//! Shared server state: sessions, craft, clock. All methods are sync; callers hold the lock
//! only for the call, never across an `.await`.

use crosslink_protocol::*;
use std::collections::HashMap;
use std::net::SocketAddr;
use tokio::sync::{Notify, mpsc};
use tracing::{debug, info, warn};

/// Reliable messages queued per session before it counts as too slow and is dropped.
pub const SESSION_QUEUE: usize = 1024;
pub const MAX_NAME_LEN: usize = 32;
pub const MAX_CHAT_LEN: usize = 500;

/// How a session is reached: datagrams and closing differ per transport.
#[derive(Clone)]
pub enum Peer {
    Quic(quinn::Connection),
    WebTransport(wtransport::Connection),
    /// Datagrams go to the socket's writer task as binary messages (they may be dropped when it
    /// lags, like real datagrams); `close` ends the session.
    WebSocket {
        datagrams: mpsc::Sender<bytes::Bytes>,
        close: std::sync::Arc<Notify>,
        addr: SocketAddr,
    },
}

impl Peer {
    pub fn send_datagram(&self, bytes: bytes::Bytes) {
        match self {
            Peer::Quic(c) => drop(c.send_datagram(bytes)),
            Peer::WebTransport(c) => drop(c.send_datagram(bytes)),
            Peer::WebSocket { datagrams, .. } => drop(datagrams.try_send(bytes)),
        }
    }

    pub fn close(&self, reason: &str) {
        match self {
            Peer::Quic(c) => c.close(1u32.into(), reason.as_bytes()),
            Peer::WebTransport(c) => c.close(1u32.into(), reason.as_bytes()),
            Peer::WebSocket { close, .. } => close.notify_one(),
        }
    }

    pub fn addr(&self) -> SocketAddr {
        match self {
            Peer::Quic(c) => c.remote_address(),
            Peer::WebTransport(c) => c.remote_address(),
            Peer::WebSocket { addr, .. } => *addr,
        }
    }
}

struct Session {
    peer: Peer,
    tx: mpsc::Sender<StreamMsg>,
    role: Role,
    name: String,
}

struct Craft {
    owner: SessionId,
    def: CraftDefinition,
    last_state: Option<CraftState>,
    last_telemetry_seq: Option<u32>,
}

pub struct World {
    sessions: HashMap<SessionId, Session>,
    craft: HashMap<CraftId, Craft>,
    next_session: u64,
    world_id: String,
    /// Main time (PLAN §6.1).
    pub ut: f64,
    pub rate: f64,
    /// KSA build + mod list, fixed by the first pilot of this run.
    game: Option<(String, Vec<ModRef>)>,
}

impl World {
    pub fn new(world_id: String) -> Self {
        Self {
            sessions: HashMap::new(),
            craft: HashMap::new(),
            next_session: 1,
            world_id,
            ut: 0.0,
            rate: 1.0,
            game: None,
        }
    }

    /// Checks a `Hello`, grants a role and registers the session. On success the `Welcome`
    /// and the current craft are already queued on `tx`.
    pub fn admit(
        &mut self,
        hello: &Hello,
        peer: Peer,
        tx: mpsc::Sender<StreamMsg>,
    ) -> Result<SessionId, String> {
        if hello.protocol != PROTOCOL_VERSION {
            return Err(format!(
                "protocol version mismatch: server {PROTOCOL_VERSION}, client {}",
                hello.protocol
            ));
        }
        let name = hello.name.trim();
        if name.is_empty() || name.chars().count() > MAX_NAME_LEN {
            return Err(format!("name must be 1-{MAX_NAME_LEN} characters"));
        }
        // ponytail: no accounts yet, so only the roles that need no login (auth comes in M9).
        let role = match hello.role_request {
            r @ (Role::Pilot | Role::Observer) => r,
            r => {
                return Err(format!(
                    "role {r:?} requires a login, which this server does not offer yet"
                ));
            }
        };
        if role == Role::Pilot {
            match &self.game {
                None => self.game = Some((hello.ksa_build.clone(), hello.mods.clone())),
                Some((build, mods)) if *build == hello.ksa_build && *mods == hello.mods => {}
                Some((build, mods)) => {
                    return Err(format!(
                        "game mismatch: server runs KSA {build} with mods [{}]",
                        mods.iter()
                            .map(|m| format!("{} {}", m.id, m.version))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ));
                }
            }
        }

        let id = SessionId(self.next_session);
        self.next_session += 1;
        let welcome = Welcome {
            session_id: id,
            granted_role: role,
            server_time: self.ut,
            world_id: self.world_id.clone(),
        };
        let _ = tx.try_send(StreamMsg::Welcome(welcome));
        for c in self.craft.values() {
            let _ = tx.try_send(StreamMsg::CraftDefinition(c.def.clone()));
        }
        for c in self.craft.values() {
            if let Some(s) = &c.last_state {
                peer.send_datagram(encode(&Datagram::CraftState(s.clone())));
            }
        }
        info!(session = id.0, name, ?role, addr = %peer.addr(), "joined");
        self.sessions.insert(
            id,
            Session {
                peer,
                tx,
                role,
                name: name.to_owned(),
            },
        );
        Ok(id)
    }

    pub fn world_id(&self) -> &str {
        &self.world_id
    }

    pub fn remove_session(&mut self, id: SessionId) {
        let Some(s) = self.sessions.remove(&id) else {
            return;
        };
        info!(session = id.0, name = s.name, "left");
        // ponytail: craft vanish with their owner; server orbit authority takes over in M7.
        let owned: Vec<CraftId> = self
            .craft
            .iter()
            .filter(|(_, c)| c.owner == id)
            .map(|(k, _)| *k)
            .collect();
        for craft_id in owned {
            self.craft.remove(&craft_id);
            self.broadcast(StreamMsg::CraftRemoved(CraftRemoved { craft_id }), None);
        }
    }

    pub fn pilots(&self) -> usize {
        self.sessions
            .values()
            .filter(|s| s.role == Role::Pilot)
            .count()
    }

    /// Advances main time by `dt` real seconds if any pilot is connected, then broadcasts it.
    pub fn tick_clock(&mut self, dt: f64) {
        let paused = self.pilots() == 0;
        if !paused {
            self.ut += dt * self.rate;
        }
        let msg = encode(&Datagram::Clock(Clock {
            ut: self.ut,
            rate: self.rate,
            paused,
        }));
        for s in self.sessions.values() {
            s.peer.send_datagram(msg.clone());
        }
    }

    pub fn on_stream(&mut self, from: SessionId, msg: StreamMsg) {
        let Some(s) = self.sessions.get(&from) else {
            return;
        };
        let (role, name) = (s.role, s.name.clone());
        match msg {
            StreamMsg::CraftDefinition(def) if role == Role::Pilot => {
                match self.craft.get_mut(&def.craft_id) {
                    Some(c) if c.owner != from => {
                        warn!(
                            session = from.0,
                            craft = def.craft_id.0,
                            "definition for someone else's craft, ignored"
                        );
                        return;
                    }
                    Some(c) => c.def = def.clone(),
                    None => {
                        self.craft.insert(
                            def.craft_id,
                            Craft {
                                owner: from,
                                def: def.clone(),
                                last_state: None,
                                last_telemetry_seq: None,
                            },
                        );
                    }
                }
                self.broadcast(StreamMsg::CraftDefinition(def), Some(from));
            }
            StreamMsg::CraftRemoved(r) => {
                if self.craft.get(&r.craft_id).is_some_and(|c| c.owner == from) {
                    self.craft.remove(&r.craft_id);
                    self.broadcast(StreamMsg::CraftRemoved(r), Some(from));
                }
            }
            StreamMsg::Chat(Chat { text, .. }) => {
                let text: String = text.chars().take(MAX_CHAT_LEN).collect();
                self.broadcast(StreamMsg::Chat(Chat { from: name, text }), None);
            }
            other => debug!(
                session = from.0,
                ?role,
                "ignored {:?}",
                std::mem::discriminant(&other)
            ),
        }
    }

    pub fn on_datagram(&mut self, from: SessionId, msg: Datagram) {
        match msg {
            Datagram::CraftState(mut st) => {
                let Some(c) = self.craft.get_mut(&st.craft_id) else {
                    return;
                };
                if c.owner != from {
                    warn!(
                        session = from.0,
                        craft = st.craft_id.0,
                        "state for someone else's craft, dropped"
                    );
                    return;
                }
                if c.last_state.as_ref().is_some_and(|l| st.seq <= l.seq) {
                    return; // stale or duplicate
                }
                st.owner = Some(from);
                c.last_state = Some(st.clone());
                self.relay(from, &Datagram::CraftState(st));
            }
            Datagram::CraftTelemetry(t) => {
                let Some(c) = self.craft.get_mut(&t.craft_id) else {
                    return;
                };
                if c.owner != from || c.last_telemetry_seq.is_some_and(|l| t.seq <= l) {
                    return;
                }
                c.last_telemetry_seq = Some(t.seq);
                self.relay(from, &Datagram::CraftTelemetry(t));
            }
            // Recorded for subspaces in M8.
            Datagram::ClientTime(_) | Datagram::Clock(_) => {}
        }
    }

    fn relay(&self, from: SessionId, msg: &Datagram) {
        let bytes = encode(msg);
        for (id, s) in &self.sessions {
            if *id != from {
                s.peer.send_datagram(bytes.clone());
            }
        }
    }

    fn broadcast(&self, msg: StreamMsg, except: Option<SessionId>) {
        for (id, s) in &self.sessions {
            if Some(*id) != except && s.tx.try_send(msg.clone()).is_err() {
                warn!(session = id.0, "too slow to keep up, disconnecting");
                s.peer.close("too slow");
            }
        }
    }
}

fn encode(msg: &Datagram) -> bytes::Bytes {
    encode_datagram(msg)
        .expect("server-built datagrams always fit")
        .into()
}
