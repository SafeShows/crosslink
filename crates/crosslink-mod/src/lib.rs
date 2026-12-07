//! Crosslink game mod (M4): connect to a server, send the controlled craft, show remote craft.
//!
//! `game` is the only module that touches KSA; `net` runs the connection on its own thread.

mod game;
mod net;

use crosslink_client::ConnectLink;
use crosslink_protocol::*;
use game::OrbitSet;
use net::{Event, Net};
use oxidizer_api::imgui::{self, TextBuffer};
use oxidizer_api::{Mod, Obj, log};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::hash::{BuildHasher, Hasher};
use std::io::{Read, Write};
use std::time::{Duration, Instant};

const MOD_ID: &str = "crosslink";
/// A coasting remote craft is re-placed this often (KSA moves it along its orbit in between).
const COAST_REFRESH: Duration = Duration::from_secs(10);

/// How often the local craft's state is sent: 20 Hz under thrust, 2 Hz coasting (PLAN §6).
fn state_interval(coasting: bool) -> Duration {
    Duration::from_millis(if coasting { 500 } else { 50 })
}

/// KSA vehicle id of a remote craft. KSA ids must be unique, and this prefix marks them as ours.
fn remote_id(id: CraftId) -> String {
    format!("xl-{:016x}", id.0)
}

fn gzip(b: &[u8]) -> Vec<u8> {
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    e.write_all(b).expect("writing to a Vec");
    e.finish().expect("writing to a Vec")
}

fn gunzip(b: &[u8]) -> std::io::Result<Vec<u8>> {
    let mut out = Vec::new();
    // Bounded: a definition is at most one frame (16 MiB) compressed.
    flate2::read::GzDecoder::new(b)
        .take(64 << 20)
        .read_to_end(&mut out)?;
    Ok(out)
}

/// Rewrites unit attributes into the form KSA's own saves use. The XmlSerializer writes every
/// unit view of KSA's time and mass values (`Nanos="81111758881" Years="NaN" … Seconds="NaN"`,
/// `Kg="82.5" Tonnes="NaN" …`), but reading builds the value from the unit attributes, so:
/// times become `Years="0" … Seconds="<Nanos/1e9>"` (as in a save), the Int128.MinValue
/// "never" time is dropped (KSA's default), and other NaN attributes are removed.
fn fix_unit_attrs(xml: &[u8]) -> Vec<u8> {
    let xml = String::from_utf8_lossy(xml);
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml.as_ref();
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        let Some(j) = rest[i..].find('>') else { break };
        fix_tag(&rest[i..=i + j], &mut out);
        rest = &rest[i + j + 1..];
    }
    out.push_str(rest);
    out.into_bytes()
}

fn fix_tag(tag: &str, out: &mut String) {
    if !tag.contains("=\"NaN\"") || !tag.ends_with("/>") {
        out.push_str(tag);
        return;
    }
    let body = tag[1..tag.len() - 2].trim_end();
    let (name, attrs) = body.split_once(' ').unwrap_or((body, ""));
    // Attribute values here are numbers or NaN, never containing quotes.
    let attrs: Vec<(&str, &str)> = attrs
        .split('"')
        .collect::<Vec<_>>()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|[k, v]| (k.trim().trim_end_matches('='), *v))
        .collect();
    if let Some((_, nanos)) = attrs.iter().find(|(k, _)| *k == "Nanos") {
        let nanos: f64 = nanos.parse().unwrap_or(0.0);
        if nanos.abs() < 1e27 {
            out.push_str(&format!(
                "<{name} Years=\"0\" Months=\"0\" Weeks=\"0\" Days=\"0\" Hours=\"0\" Minutes=\"0\" Seconds=\"{}\" />",
                nanos / 1e9
            ));
        }
        return;
    }
    out.push('<');
    out.push_str(name);
    for (k, v) in attrs.iter().filter(|(_, v)| *v != "NaN") {
        out.push_str(&format!(" {k}=\"{v}\""));
    }
    out.push_str(" />");
}

fn random_u64() -> u64 {
    std::collections::hash_map::RandomState::new()
        .build_hasher()
        .finish()
}

#[derive(Serialize, Deserialize, Default, Debug, PartialEq)]
struct Settings {
    link: String,
    name: String,
}

impl Settings {
    fn load() -> Settings {
        std::fs::read_to_string(oxidizer_api::config_path(MOD_ID))
            .ok()
            .and_then(|s| toml::from_str(&s).ok())
            .unwrap_or_default()
    }

    fn save(&self) {
        if let Ok(s) = toml::to_string(self) {
            let _ = std::fs::write(oxidizer_api::config_path(MOD_ID), s);
        }
    }
}

struct Local {
    craft_id: CraftId,
    ksa_id: String,
    seq: u32,
    next_send: Instant,
}

#[derive(Default)]
struct Remote {
    /// `VehicleData` XML; empty = unknown vehicle, spawn a stand-in.
    xml: Vec<u8>,
    vehicle: Option<Obj>,
    stand_in: bool,
    error: Option<String>,
    state: Option<CraftState>,
    received: Option<Instant>,
    dirty: bool,
    applied: Option<Instant>,
}

/// A pending check that an orbit change moved the vehicle where it should be.
struct OrbitCheck {
    craft: CraftId,
    pos: [f64; 3],
    vel: [f64; 3],
    ut: f64,
}

struct Crosslink {
    visible: bool,
    link: TextBuffer,
    name: TextBuffer,
    status: String,
    net: Option<Net>,
    welcome: Option<Welcome>,
    main: Option<Clock>,
    local: Option<Local>,
    remotes: HashMap<CraftId, Remote>,
    next_client_time: Instant,
    orbit_set: Option<OrbitSet>,
    orbit_check: Option<OrbitCheck>,
    orbit_note: String,
    recording: Option<(std::path::PathBuf, std::io::BufWriter<std::fs::File>)>,
}

impl Mod for Crosslink {
    fn init() -> Self {
        let s = Settings::load();
        Crosslink {
            visible: true,
            link: TextBuffer::new(&s.link),
            name: TextBuffer::new(if s.name.is_empty() { "Pilot" } else { &s.name }),
            status: String::new(),
            net: None,
            welcome: None,
            main: None,
            local: None,
            remotes: HashMap::new(),
            next_client_time: Instant::now(),
            orbit_set: Some(OrbitSet::Teleport),
            orbit_check: None,
            orbit_note: "not tried yet".into(),
            recording: None,
        }
    }

    fn frame(&mut self, _player_time: f64, _dt: f64) {
        self.poll_net();
        if self.welcome.is_some() {
            if game::ksa_online() {
                self.disconnect("KSA's own multiplayer went online; Crosslink disconnected");
                return;
            }
            self.send_local();
            self.update_remotes();
        }
        self.record();
    }

    fn gui(&mut self, _dt: f64) {
        if self.visible {
            if imgui::begin_closable("Crosslink", &mut self.visible) {
                self.window();
            }
            imgui::end();
        }
    }

    fn menu(&mut self) {
        if imgui::menu_item("Crosslink", self.visible) {
            self.visible = !self.visible;
        }
    }

    fn unload(&mut self) {
        self.disconnect("mod unloaded");
    }
}

impl Crosslink {
    fn connect(&mut self) {
        if game::ksa_online() {
            self.status = "KSA's own multiplayer is online; stop it before using Crosslink".into();
            return;
        }
        let link: ConnectLink = match self.link.as_str().trim().parse() {
            Ok(l) => l,
            Err(e) => {
                self.status = format!("bad connect link: {e:#}");
                return;
            }
        };
        let name = self.name.as_str().trim().to_string();
        Settings {
            link: link.to_string(),
            name: name.clone(),
        }
        .save();
        let hello = Hello {
            protocol: PROTOCOL_VERSION,
            ksa_build: game::ksa_build(),
            // ponytail: no mod list yet; every client sends the same empty one.
            mods: vec![],
            role_request: Role::Pilot,
            name,
            auth: None,
        };
        self.status = format!("connecting to {link}…");
        self.net = Some(Net::connect(link, hello));
    }

    /// Closes the connection and removes every remote craft from the game.
    fn disconnect(&mut self, why: &str) {
        self.net = None;
        self.welcome = None;
        self.main = None;
        self.local = None;
        self.orbit_check = None;
        for (_, r) in self.remotes.drain() {
            if let Some(v) = r.vehicle {
                game::destroy(&v);
            }
        }
        self.status = why.to_string();
    }

    fn poll_net(&mut self) {
        let mut events = Vec::new();
        if let Some(net) = &self.net {
            events.extend(net.events.try_iter());
        }
        for e in events {
            match e {
                Event::Connected(w) => {
                    self.status = format!("connected to {} as {:?}", w.world_id, w.granted_role);
                    self.welcome = Some(w);
                }
                Event::Closed(why) => return self.disconnect(&why),
                Event::Stream(StreamMsg::CraftDefinition(d)) => {
                    let r = self.remotes.entry(d.craft_id).or_default();
                    r.xml = gunzip(&d.gz_bytes).unwrap_or_default();
                }
                Event::Stream(StreamMsg::CraftRemoved(c)) => {
                    if let Some(v) = self.remotes.remove(&c.craft_id).and_then(|r| r.vehicle) {
                        game::destroy(&v);
                    }
                }
                Event::Stream(StreamMsg::Chat(c)) => {
                    log(&format!("[crosslink] <{}> {}", c.from, c.text))
                }
                Event::Stream(_) => {}
                Event::Datagram(Datagram::CraftState(s)) => {
                    // States of craft without a definition are ignored (definitions come first).
                    if let Some(r) = self.remotes.get_mut(&s.craft_id)
                        && r.state.as_ref().is_none_or(|old| s.seq > old.seq)
                    {
                        r.state = Some(s);
                        r.received = Some(Instant::now());
                        r.dirty = true;
                    }
                }
                Event::Datagram(Datagram::Clock(c)) => self.main = Some(c),
                Event::Datagram(_) => {}
            }
        }
    }

    fn send_local(&mut self) {
        let Some(net) = &self.net else { return };
        let now = Instant::now();
        if now >= self.next_client_time {
            self.next_client_time = now + Duration::from_millis(500);
            net.datagram(Datagram::ClientTime(ClientTime {
                ut: game::ut(),
                sim_rate: game::sim_rate(),
            }));
        }
        let Some(v) = game::controlled() else { return };
        let s = game::sample(&v);
        if s.ksa_id.starts_with("xl-") {
            return; // flying a remote craft's copy: not ours to send
        }
        if self.local.as_ref().is_none_or(|l| l.ksa_id != s.ksa_id) {
            if let Some(old) = self.local.take() {
                net.send(StreamMsg::CraftRemoved(CraftRemoved {
                    craft_id: old.craft_id,
                }));
            }
            let xml = game::vehicle_xml(&v).unwrap_or_else(|e| {
                log(&format!(
                    "[crosslink] cannot serialize {}: {e:#}; others see a stand-in",
                    s.ksa_id
                ));
                Vec::new()
            });
            let craft_id = CraftId(random_u64());
            net.send(StreamMsg::CraftDefinition(CraftDefinition {
                craft_id,
                ut: game::ut(),
                gz_bytes: gzip(&xml),
            }));
            self.local = Some(Local {
                craft_id,
                ksa_id: s.ksa_id.clone(),
                seq: 0,
                next_send: now,
            });
        }
        let local = self.local.as_mut().expect("set above");
        if now < local.next_send {
            return;
        }
        local.next_send = now + state_interval(s.coasting());
        local.seq += 1;
        net.datagram(Datagram::CraftState(CraftState {
            craft_id: local.craft_id,
            owner: None,
            seq: local.seq,
            ut: game::ut(),
            body_id: BodyId(s.body),
            // ponytail: body-fixed frame left empty until the SystemSnapshot gives rotation (M6).
            pos_fixed: [0.0; 3],
            vel_fixed: [0.0; 3],
            pos_inertial: s.pos,
            vel_inertial: s.vel,
            attitude: s.attitude,
            spin: [0.0; 3],
            on_rails: s.coasting(),
            landed: s.landed(),
            flags: 0,
        }));
    }

    fn update_remotes(&mut self) {
        let ut = game::ut();
        self.check_orbit(ut);
        let now = Instant::now();
        for (id, r) in &mut self.remotes {
            if r.vehicle.is_none() && r.error.is_none() {
                match game::spawn(&remote_id(*id), &r.xml) {
                    Ok((v, stand_in)) => {
                        r.vehicle = Some(v);
                        r.stand_in = stand_in;
                    }
                    Err(e) => r.error = Some(format!("{e:#}")),
                }
            }
            let (Some(v), Some(s), Some(how)) = (&r.vehicle, &r.state, self.orbit_set) else {
                continue;
            };
            // Coasting craft move along their orbit by themselves; re-place them only now and then.
            let due = !s.on_rails || r.applied.is_none_or(|t| now - t >= COAST_REFRESH);
            if !r.dirty || !due {
                continue;
            }
            r.dirty = false;
            r.applied = Some(now);
            // ponytail: the state is placed at local "now", ignoring latency and clock offsets
            // (≤ ~100 ms of drift); time sync comes in M8.
            match game::set_orbit(v, how, s.body_id.0, s.pos_inertial, s.vel_inertial) {
                Ok(()) if self.orbit_check.is_none() && self.orbit_note != "works" => {
                    self.orbit_check = Some(OrbitCheck {
                        craft: *id,
                        pos: s.pos_inertial,
                        vel: s.vel_inertial,
                        ut,
                    });
                }
                Ok(()) => {}
                Err(e) => r.error = Some(format!("{e:#}")),
            }
        }
    }

    /// One frame after an orbit change, checks the vehicle moved there; if not, tries the next way.
    fn check_orbit(&mut self, ut: f64) {
        let Some(c) = &self.orbit_check else { return };
        if ut <= c.ut {
            return; // paused: wait
        }
        let Some(v) = self.remotes.get(&c.craft).and_then(|r| r.vehicle.as_ref()) else {
            self.orbit_check = None;
            return;
        };
        let dt = ut - c.ut;
        let at = game::position(v);
        let err = (0..3)
            .map(|i| (at[i] - (c.pos[i] + c.vel[i] * dt)).powi(2))
            .sum::<f64>()
            .sqrt();
        let how = self.orbit_set;
        if err < 1000.0 {
            self.orbit_note = "works".into();
            log(&format!(
                "[crosslink] orbit set with {how:?}: off by {err:.1} m"
            ));
        } else {
            self.orbit_set = match how {
                Some(OrbitSet::Teleport) => Some(OrbitSet::SetProperty),
                _ => None,
            };
            self.orbit_note = format!(
                "{how:?} left it {err:.0} m away; now trying {:?}",
                self.orbit_set
            );
            log(&format!("[crosslink] {}", self.orbit_note));
            for r in self.remotes.values_mut() {
                r.dirty = true;
                r.applied = None;
            }
        }
        self.orbit_check = None;
    }

    fn record(&mut self) {
        let Some((_, w)) = &mut self.recording else {
            return;
        };
        let Some(v) = game::controlled() else { return };
        let s = game::sample(&v);
        let [px, py, pz] = s.pos;
        let [vx, vy, vz] = s.vel;
        let [qx, qy, qz, qw] = s.attitude;
        let _ = writeln!(
            w,
            "{},{},{},{px},{py},{pz},{vx},{vy},{vz},{qx},{qy},{qz},{qw}",
            game::ut(),
            s.situation,
            s.body
        );
    }

    fn toggle_recording(&mut self) {
        if let Some((path, mut w)) = self.recording.take() {
            let _ = w.flush();
            self.status = format!("recording saved to {}", path.display());
            return;
        }
        let dir = oxidizer_api::config_path(MOD_ID).with_file_name("crosslink-recordings");
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let path = dir.join(format!("{secs}.csv"));
        let file = std::fs::create_dir_all(&dir).and_then(|_| std::fs::File::create(&path));
        match file {
            Ok(f) => {
                let mut w = std::io::BufWriter::new(f);
                // The build lets `crosslink-bot --replay` join as the same game; the
                // definition next to it lets others see the real vehicle.
                let _ = writeln!(w, "# ksa_build={}", game::ksa_build());
                let _ = writeln!(w, "ut,situation,body,px,py,pz,vx,vy,vz,qx,qy,qz,qw");
                if let Some(v) = game::controlled() {
                    match game::vehicle_xml(&v) {
                        Ok(xml) => {
                            let _ = std::fs::write(path.with_extension("xml.gz"), gzip(&xml));
                        }
                        Err(e) => log(&format!("[crosslink] recording without definition: {e:#}")),
                    }
                }
                self.recording = Some((path, w));
            }
            Err(e) => self.status = format!("cannot record to {}: {e}", path.display()),
        }
    }

    fn window(&mut self) {
        if self.net.is_none() {
            imgui::input_text("Connect link", &mut self.link, 0);
            imgui::input_text("Name", &mut self.name, 0);
            if imgui::button("Connect") {
                self.connect();
            }
        } else if let Some(w) = &self.welcome {
            imgui::text(&format!(
                "{} - session {} ({:?})",
                w.world_id, w.session_id.0, w.granted_role
            ));
            let ut = game::ut();
            match &self.main {
                Some(c) => imgui::text(&format!(
                    "Server time {:.1}  Local {:.1}  Offset {:+.1} s{}",
                    c.ut,
                    ut,
                    ut - c.ut,
                    if c.paused { "  (server paused)" } else { "" }
                )),
                None => imgui::text(&format!("Local time {ut:.1}")),
            }
            if let Some(l) = &self.local {
                imgui::text(&format!(
                    "Sending {} as {:016x} (#{})",
                    l.ksa_id, l.craft_id.0, l.seq
                ));
            }
            imgui::text(&format!(
                "Orbit updates: {:?}, {}",
                self.orbit_set, self.orbit_note
            ));
            imgui::separator();
            imgui::text(&format!("Remote craft: {}", self.remotes.len()));
            for (id, r) in &self.remotes {
                let age = r.received.map_or("no state".into(), |t| {
                    format!("{:.1} s ago", t.elapsed().as_secs_f32())
                });
                let what = match (&r.error, r.stand_in) {
                    (Some(e), _) => format!("error: {e}"),
                    (None, true) => "stand-in copy".into(),
                    (None, false) => String::new(),
                };
                imgui::text(&format!("  {}  {age}  {what}", remote_id(*id)));
            }
            imgui::separator();
            if imgui::button("Disconnect") {
                self.disconnect("disconnected");
            }
        } else {
            imgui::text("Connecting…");
            if imgui::button("Cancel") {
                self.disconnect("cancelled");
            }
        }
        let label = if self.recording.is_some() {
            "Stop recording"
        } else {
            "Record local craft"
        };
        if imgui::button(label) {
            self.toggle_recording();
        }
        if let Some((p, _)) = &self.recording {
            imgui::text(&format!("Recording to {}", p.display()));
        }
        if !self.status.is_empty() {
            imgui::text_wrapped(&self.status);
        }
    }
}

oxidizer_api::oxidizer_mod!(Crosslink);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gzip_round_trip() {
        let xml = b"<VehicleData Id=\"x\"/>".repeat(100);
        assert_eq!(gunzip(&gzip(&xml)).unwrap(), xml);
        assert!(gunzip(b"not gzip").is_err());
        assert_eq!(gunzip(&gzip(b"")).unwrap(), b"");
    }

    #[test]
    fn unit_attrs_like_a_save() {
        let xml = br#"<A><T Nanos="81500000000" Years="NaN" Seconds="NaN" /><M Kg="1.5" G="NaN"/><N Nanos="-170141183460469231731687303715884105728" Years="NaN" /><P X="1" /></A>"#;
        assert_eq!(
            String::from_utf8(fix_unit_attrs(xml)).unwrap(),
            r#"<A><T Years="0" Months="0" Weeks="0" Days="0" Hours="0" Minutes="0" Seconds="81.5" /><M Kg="1.5" /><P X="1" /></A>"#
        );
    }

    #[test]
    fn rates_and_ids() {
        assert_eq!(state_interval(false), Duration::from_millis(50));
        assert_eq!(state_interval(true), Duration::from_millis(500));
        assert_eq!(remote_id(CraftId(0xab)), "xl-00000000000000ab");
    }

    #[test]
    fn settings_toml() {
        let s = Settings {
            link: "xlnk://h:1#sha256=ab\"c".into(),
            name: "Jeb".into(),
        };
        assert_eq!(
            toml::from_str::<Settings>(&toml::to_string(&s).unwrap()).unwrap(),
            s
        );
    }
}
