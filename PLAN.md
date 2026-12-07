# Crosslink — Implementation Plan
 
Crosslink is a multiplayer mod for **Kitten Space Agency (KSA)** with a built-in, browser-based
**mission control**. It is an independent alternative to KSAMultiplayer (KSAMP), written in Rust.
 
**Servers are self-hosted.** Anyone can download one binary, run it, and get a game server plus
mission control, with no dependency on the project's own infrastructure.
 
This file is the working plan for Claude Code. Work milestone by milestone; do not start a
milestone before the previous one's acceptance criteria pass.
 
---
 
## 1. Goals
 
1. Players in KSA see and interact with each other's craft through a dedicated server.
2. The dedicated server runs **without the game installed** (Linux, Windows, Docker).
3. **Anyone can host:** one binary, sensible defaults, working in minutes, with or without a domain.
4. A **web mission control** (behind login) is embedded in every server: live telemetry, map,
   and commands to pilots — no game needed in the browser.
5. Mission control / observer roles are part of the protocol from day one.
6. Each server is fully independent. Project-run services (server list, hosted mission control)
   are optional extras; nothing breaks if they are down.
7. **A slow PC never holds back other players.** The server owns the clock and never waits for
   clients; slow clients fall behind in their own subspace and catch up (§6).
8. The universe persists: craft keep orbiting when their pilot is offline (server-side orbit
   propagation, §7).
 
### Non-goals (for now)
- Compatibility with KSAMP servers or its wire format.
- Interoperating with **KSA's own multiplayer** (RakNet, host-authoritative, found in M4). Crosslink
  stays a separate system: its own game-free server, subspaces, persistent universe and mission
  control. The mod checks `KSA.Networking.Network.IsOnline` and refuses to connect while a KSA
  session is active (and tells the player why). Revisit if official multiplayer grows these
  features.
- Rigid-body physics inside `crosslink-server`. Active flight is simulated by the owning game.
  Full physics on the server only exists as the optional headless mode (§12), which runs the
  host's own KSA copy.
- Shipping or redistributing any KSA game files or assets.
- Central **roles or permissions**. Identity can be central (Crosslink ID, §8.5), but what a
  player may do is always decided by each server.
- A general-purpose identity provider. Crosslink ID (§8.5) is a small purpose-built service:
  only the flows Crosslink needs, no passwords, no third-party IdP software.
 
---
 
## 2. Stack
 
| Area | Choice |
|---|---|
| Language | Rust (edition 2024), Cargo workspace |
| Game integration | **Oxidizer** (Rust modding for KSA) — API coverage must be verified first (see §11) |
| Game ↔ server transport | QUIC via `quinn` |
| Browser ↔ server transport | WebTransport via `wtransport`, **WebSocket fallback** (`axum` WS) |
| HTTP / auth / API | `axum` + `tokio` + `rustls` |
| Certificates | Built-in ACME (`instant-acme` or `rustls-acme`), BYO cert, or self-signed (`rcgen`) |
| Serialization | `postcard` + `serde` (also compiled to WASM for the browser) |
| Browser codec | `crosslink-protocol` built to WASM with `wasm-bindgen` |
| Web frontend | Nuxt 4 / Vue 3, TypeScript, built static (`nuxt generate`), **pnpm** |
| Licence | **AGPL-3.0-only** for every crate, the mod and the web UI |
| Hosting / CI | Public repo `github.com/safeshows/crosslink`, GitHub Actions |
| Containers | OCI `Containerfile` + `compose.yaml` that run under both Podman and Docker (Coolify uses Docker) |
| UI embedding | `rust-embed` (static web build compiled into the server binary) |
| Server storage | Files + SQLite (`sqlx`) for accounts, invites, bans, audit log |
| Map / charts | canvas/SVG ground track first, three.js orbit view later; uPlot for telemetry |
| Orbit propagation | `crosslink-orbit` (pure Rust, `f64`, native + WASM), model matched to KSA's |
| Optional headless physics | Host's own KSA install + `crosslink-headless` patch mod, launched and supervised by the server; Mesa lavapipe when no GPU |
| Discord | `discord_social_sdk` **0.2.0** (SafeShows' own safe bindings to the Social SDK C API) in the mod; webhooks + central bot/relay for servers |
| Auth | **Crosslink ID** (own mini identity service) + per-server local accounts/invites; host's own Discord app optional |
| Identity service | `crosslink-id`: Rust, `axum`, SQLite (`sqlx`), JWT ES256 via `jsonwebtoken`, Discord OAuth via `oauth2`, passkeys via `webauthn-rs`; servers verify with JWKS |
 
---
 
## 3. Repository layout
 
```
crosslink/
├─ Cargo.toml                  # workspace
├─ PLAN.md
├─ crates/
│  ├─ crosslink-protocol/      # message types, codec, constants. No game, no I/O.
│  ├─ crosslink-orbit/         # orbit propagation, frames, SOI logic. No game, no I/O. WASM-capable.
│  ├─ crosslink-client/        # game-side QUIC client: connect links, cert pinning, framing (bot, mod, tests)
│  ├─ crosslink-server/        # server binary: QUIC + WebTransport + HTTP + embedded web UI
│  ├─ crosslink-bot/           # test client that fakes orbiting craft (uses crosslink-orbit)
│  ├─ crosslink-mod/           # Oxidizer mod (cdylib): game hooks <-> protocol
│  ├─ crosslink-headless/      # (optional, late) patch mod that turns a KSA install into a simulator
│  ├─ crosslink-id/            # (optional) Crosslink ID mini identity service run by the project
│  ├─ crosslink-relay/         # (optional) Discord bot interactions relay run by the project
│  └─ crosslink-directory/     # (later, optional) public server list service
├─ web/                        # Nuxt 4 mission control (crosslink-mc), built static
├─ deploy/                     # Dockerfile, compose example, systemd unit, example config
└─ docs/
   ├─ PROTOCOL.md              # wire format, kept in sync with crosslink-protocol
   ├─ SELF-HOSTING.md          # "host a server in 5 minutes"
   └─ OXIDIZER-NOTES.md        # findings from the Oxidizer API spike
```
 
Rules:
- `crosslink-client` must not depend on `crosslink-server` (the mod links it).
- Only `crosslink-mod` and `crosslink-headless` may depend on Oxidizer or anything KSA-specific.
- `crosslink-protocol` and `crosslink-orbit` must build for `wasm32-unknown-unknown` with no
  extra features.
- `crosslink-server` must build and run on Linux and Windows with no game present.
- `crosslink-server` must never require any project-run service to work.
 
---
 
## 4. Identity and constants
 
| Item | Value |
|---|---|
| Mod id / crate prefix | `crosslink` |
| QUIC ALPN (game) | `xlnk/1` |
| Datagram / frame magic | `XLNK` (do not reuse KSAMP's `KSMP`) |
| Default game QUIC port | `50200/udp` |
| Default WebTransport port | `50201/udp` |
| Default HTTPS port (web UI, WS fallback, API) | `50202/tcp` |
| Connect link format | `crosslink://host:port?wt=50201&web=50202#sha256=<cert-hash>` (hash only in self-signed mode) |
 
All ports configurable. Do not use 50100 by default (KSAMP's), so both can share a host.
 
### Project-run infrastructure (optional, owner: SafeShows)
 
DNS on Cloudflare. Cloudflare's free Universal SSL only covers one subdomain level, so proxied
names must be flat (`x.safeshows.dev`, not `a.b.safeshows.dev`).
 
| Hostname | Cloudflare | Purpose |
|---|---|---|
| `crosslink.safeshows.dev` | Proxied | Homepage, docs, server list (directory) |
| `crosslink-mc.safeshows.dev` | Proxied | Hosted copy of mission control that can connect to any server |
| `crosslink-id.safeshows.dev` | Proxied | Crosslink ID: login, account page, token + JWKS endpoints |
| `crosslink-relay.safeshows.dev` | Proxied | Discord bot interactions endpoint + server relay |
| `crosslink-play.safeshows.dev` | **DNS-only** | Reference/public game server (UDP ports cannot go through the proxy) |
 
---
 
## 5. Protocol design
 
### 5.1 Versioning
- `PROTOCOL_VERSION: u16` in `crosslink-protocol`. Bump on any breaking change.
- `Hello` carries protocol version, KSA build string, and the ordered mod list.
- Server rejects mismatches with `Reject { reason }`, shown to the user.
 
### 5.2 Roles
```rust
enum Role {
    Pilot,          // game client; owns and flies craft
    Observer,       // read-only; never sends states; does not count for clock or warp votes
    Controller,     // web: observer + may send commands
    FlightDirector, // controller + warp control, aborts, roles, invites, bans, world admin
    Simulator,      // headless KSA launched by this server (§12); loopback only, one-time secret;
                    // never counts for clock or warp votes
}
```
Roles are **granted by the server** from the account / invite, never trusted from the client.
`Simulator` can only be granted to the child process the server itself started.
 
### 5.3 Channels
 
| Data | Game ↔ server | Browser ↔ server |
|---|---|---|
| Craft state (pos, vel, attitude, flags) | QUIC datagram | WebTransport datagram (WS: frame) |
| Telemetry extras (Δv, propellant, TWR) | datagram, full state at least every 1 s | datagram |
| Clock / warp broadcast | datagram, ~5 Hz | datagram |
| Craft definitions, world save, system snapshot | reliable stream | reliable stream |
| Commands (maneuver upload, abort, go/no-go) | reliable stream + ack | reliable stream + ack |
| Chat, events log | reliable stream | reliable stream |
 
Datagram rules:
- One craft per datagram; **≤ 1,200 bytes** encoded.
- Per-craft monotonically increasing `seq: u32`; receivers drop stale ones.
- Every state carries the universe time it is valid for; receivers interpolate to shared time.
 
### 5.4 Core messages (first pass — refine in M1)
```
Hello { protocol, ksa_build, mods: Vec<ModRef>, role_request, name, auth: Option<Ticket> }
Welcome { session_id, granted_role, server_time, world_id }
Reject { reason }
 
CraftState { craft_id, owner, seq, ut, body_id, pos_fixed, vel_fixed,
             pos_inertial, vel_inertial, attitude, spin, on_rails, landed, flags }
CraftTelemetry { craft_id, seq, delta_v, propellant, twr }
CraftDefinition { craft_id, ut, gz_bytes }      // stream
CraftRemoved { craft_id }
 
Clock { ut, rate, paused }                      // server ("main") time
WarpRequest { rate } / WarpVote { ... }         // rules in §6.3; FD override always allowed
 
ClientTime { ut, sim_rate }                     // datagram, ~2 Hz: where this client actually is
SubspaceInfo { offset_s, state: Synced | Behind | CatchingUp | Held }   // server -> client
SyncRequest                                     // client asks to jump to main time
SyncHold { with_session, until_ut }             // proximity sync (§6.4)
 
AuthorityChange { craft_id, authority: Owner(session) | ServerOrbit | Simulator, ut, state }
 
SystemSnapshot { system_id, bodies: Vec<BodyInfo> }   // stream; accepted ONLY from a game client
                                                      // whose account has the FlightDirector role
BodyInfo { id, name, parent, radius, gm, rotation_period, axial_tilt, orbit: OrbitElements }
 
Command { cmd_id, target_craft, kind: CommandKind, issued_by }   // stream
CommandAck { cmd_id, status: Delivered | Accepted | Rejected | Expired }
CommandKind = ManeuverNode { ut, dv_prograde, dv_normal, dv_radial }
            | GoNoGoPoll { question } | Abort | Message { text }
 
Chat { from, text }
 
// Docking and control handoff (§7.3) — reliable stream
DockRequest { req_id, from_craft, to_craft }
DockOffer { req_id, from_owner, from_craft, to_craft, expires_ut }        // server -> both owners
DockAnswer { req_id, accept: bool, pilot_after: Me | Them, undock_return: OriginalOwners | Pilot }
DockAgreed { req_id, pilot_after: session, undock_return } / DockCancelled { req_id, reason }
HandoffRequest { req_id, craft_id, kind: Take | Give, to_session, duration: Option<seconds> }
HandoffOffer { req_id, from, craft_id, kind, duration, expires_at }      // server -> other party
HandoffAnswer { req_id, accept: bool, duration: Option<seconds> }
HandoffDone { req_id, craft_id, new_owner, until: Option<ut> } / HandoffCancelled { req_id, reason }
```
Units: SI (metres, m/s, seconds, kg). Universe time as `f64` seconds unless the Oxidizer spike
shows KSA uses something else — record the decision in `docs/PROTOCOL.md`.
 
### 5.5 Security
- All transports are TLS-encrypted (QUIC, WebTransport, HTTPS/WSS).
- Game clients pin the server certificate on first connect (TOFU) in every cert mode; a changed
  cert prompts the player. In self-signed mode the expected hash also comes from the connect link.
- The server only accepts `CraftState` for a craft from its current owner.
- Every `Command` and admin action is role-checked server-side and written to the audit log.
- WebTransport/WS: check `Origin` against an allowlist (the server's own web origin + configured
  extras, e.g. `https://crosslink-mc.safeshows.dev`), and require a ticket.
- Per-IP rate limits on handshakes, login, and invite redemption.
 
---
 
## 6. Time model and subspaces
 
Goal: **no client can slow down anyone else.**
 
### 6.1 Main time
- The server owns **main time** (`Clock.ut`). It advances at the server's rate and **never waits
  for any client**.
- Main time runs while at least one Pilot is connected (Observers, web users and the Simulator do
  not count).
 
### 6.2 Subspaces (per-client time)
- Every game client simulates only **its own craft** and reports its actual universe time with
  `ClientTime` (and every `CraftState` carries its own `ut`).
- The server tracks each client's **offset** = `main_ut − client_ut`. A client whose machine runs
  physics below real time (e.g. 0.6× during a heavy launch) simply falls behind; nobody else is
  affected.
- States: `Synced` (offset < 0.5 s), `Behind`, `CatchingUp`, `Held` (§6.4).
- Other clients and mission control render a behind-client's craft **at its own timeline**
  (interpolated by its `ut`), not extrapolated into main time. Mission control shows the offset
  next to the craft and the player.
- Catch-up:
  - automatic when the craft goes on rails (warp forward to main time — on-rails warp is cheap);
  - manual with a "Sync" button (`SyncRequest`) whenever the client is on rails;
  - never forced while the player is in active flight, unless the FD sets a max offset
    (config `max_subspace_offset_s`, default unlimited); then the client is prompted.
- Interactions between craft in **different** subspaces (collisions, docking, range checks) are
  not allowed; they require proximity sync.
 
### 6.3 Warp
- Warp changes main time only. Rules (configurable): `vote` (majority of Pilots, **default**),
  `fd_only`, or `free` (any Pilot). FD override always allowed.
- A client that cannot keep up with a high main-time warp is not a blocker: it is on rails at
  high warp anyway; if it still falls behind it is just a subspace offset.
- A client may warp **its own** subspace forward up to main time at any time, never beyond it.
 
### 6.4 Proximity sync
- When two craft owned by different clients come within `sync_range_m` (default 20 km — tune in
  testing) the server issues `SyncHold` to the client that is **ahead** so both meet at the same
  `ut`. Only those two clients are affected; main time and everyone else keep going.
- While held together, both clients run in lockstep at the slower one's pace; after separation
  beyond the range + hysteresis, the ahead client is released and catches up.
- Docking and craft-to-craft contact are only allowed between clients that are synced together
  **and** have agreed in the docking window (§7.3).
- If the headless simulator is active (§12), contested close-range situations may be handed to it.
 
### 6.5 Load stays flat
- No client simulates other players' craft. Remote craft are interpolated from states; craft with
  no owner are propagated by the server (§7). Per-client cost does not grow with player count.
 
---
 
## 7. Physics authority
 
| Situation | Authority | Notes |
|---|---|---|
| Craft being actively flown | **Owner's game** | Responsive control; server validates (§7.4) |
| Craft on rails (coasting), owner online | Owner's game, server propagates in parallel | Server copy used for validation and for MC |
| Craft on rails, no owner / owner offline | **Server** (`crosslink-orbit`) | Persistent universe |
| Debris, dropped stages, abandoned craft | **Server** (on rails) | |
| Landed / in-atmosphere craft, no owner | Frozen at last state (default) or **Simulator** if headless mode is on | |
| Docking / contested close range | Synced owners who agreed in the docking window (§7.3), or Simulator if on | |
 
### 7.1 `crosslink-orbit`
- Pure Rust, `f64`, no I/O; used by server, bot, and the browser (WASM) for map predictions.
- Implements the **same model KSA uses** (patched conics vs n-body, SOI rules, body rotation,
  frames) — determined in the Oxidizer spike (§11). Constants come from `SystemSnapshot`.
- Tested against recorded state sequences from a real game (M4 recording tool): position error
  after N orbits must stay under a documented threshold.
 
### 7.2 Authority handoff
- Owner → server: when the owner goes on rails and disconnects/unloads the craft, its last state
  becomes the server's initial condition (`AuthorityChange`).
- Server → owner: when a pilot takes control, the server sends the propagated state at the
  pilot's `ut`; the game loads the craft there.
- Small mismatches are corrected by blending over ~1 s, never by teleporting in view.
 
### 7.3 Docking and control handoff — players decide in a window
 
Nothing changes hands between players without **both** of them agreeing in an in-game window
(ImGui, mod) — or the FlightDirector overriding from mission control.
 
**Docking window**
- Opens for **both** owners when one targets a docking port on a craft owned by someone else
  (`DockRequest`), and they are within `sync_range_m` (proximity sync, §6.4, is then started).
- Shows: the other player and craft, distance and closing speed, and two choices each player
  must make:
  1. **Allow docking?** Accept / Decline.
  2. **Who flies the docked craft?** "Me" / "Them". Both must pick the same pilot.
  3. **After undocking:** "Each part back to its original owner" (default) / "Pilot keeps all".
- Agreement = both accept and both choices match → `DockAgreed`; the windows show a green
  "Docking agreed — <pilot> flies". If choices differ, both see the mismatch highlighted and can
  change their pick until timeout.
- Timeout 60 s, Decline, or moving out of range → `DockCancelled`; contact is then blocked
  (craft pass through / bump without latching — exact behaviour depends on Oxidizer, §11).
- After docking: the agreed pilot's game is authority for the combined craft; the other player
  stays aboard as passenger (camera, can request control via handoff below). The server records
  which parts came from which owner for undocking.
- Undock: parts return per the agreed rule; each part's authority goes back to its owner (or to
  the server's orbit propagation if that owner is offline).
 
**Control handoff window** (no docking needed)
- **Take**: a player requests control of someone's craft → the owner gets a window:
  Approve / Approve for N minutes / Deny.
- **Give**: an owner offers their craft → the recipient gets a window: Accept / Decline.
- On agreement the server sends `AuthorityChange` (§7.2) at a shared `ut` (both clients synced
  first). Timed handoffs return automatically; either side can end a handoff at any time.
- Timeout 60 s → declined.
 
**Ownerless craft** (owner offline or craft abandoned)
- Config `claim_ownerless = "ask_fd" | "free" | "never"` (default `ask_fd`: the request goes to
  online FlightDirectors as a window in mission control).
 
**Mission control**
- Pending dock/handoff requests are listed in the FD console; the FD can **force**, **cancel**
  or **set defaults** per server (e.g. auto-accept docking between members of the same team —
  later).
- Every request, answer, override and result goes to the audit log and the events feed.
 
**Defaults** (configurable): timeouts 60 s; no answer = decline; nothing is ever auto-accepted
unless the FD configured it.
 
### 7.4 Validation (always on)
- On-rails reports are compared to the server's own propagation; drift beyond tolerance is logged
  and corrected.
- Active-flight reports are sanity-checked: no position jumps beyond what velocity allows, no
  Δv gain beyond what the reported propellant and engines could deliver, `ut` never goes
  backwards.
- Violations: log + flag in the FD console first; auto-kick only if configured.
 
---
 
## 8. Server design (`crosslink-server`)
 
### 8.1 Process
One `tokio` process, three front ends sharing one `World`:
1. `quinn` endpoint for game clients,
2. `wtransport` endpoint for browsers,
3. `axum` HTTPS: embedded web UI, auth, ticket issuing, WebSocket fallback, admin/REST API.
 
`World` holds sessions, craft (latest state + definition), clock, system snapshot, chat.
Fan-out via `tokio::sync::broadcast`; browser feed rate-limited to 5–10 Hz per craft.
 
Clock and subspaces: see §6. Physics authority and orbit propagation: see §7.
Physics mode (`orbit` / `headless`, auto-detected): see §12.
 
### 8.2 First run
- No config present → write `crosslink.toml` with defaults and a data directory.
- Detect cert mode (§8.3), print: ports to open, the server's connect link, the web URL, and a
  **one-time admin link**. Opening it creates the first FlightDirector account.
- `crosslink-server --help` and `docs/SELF-HOSTING.md` must be enough to get running.
 
### 8.3 Certificate modes (chosen from config, auto-detected when possible)
 
| Mode | When | Behaviour |
|---|---|---|
| `acme` | Config has a `domain` that resolves to this host | Built-in Let's Encrypt (TLS-ALPN-01 or HTTP-01; DNS-01 via Cloudflare token optional). One cert used for QUIC, WebTransport and HTTPS. Auto-renew and hot reload. |
| `files` | Host brings own cert (own proxy, Cloudflare origin cert, certbot) | Paths in config, hot reload on file change. |
| `self-signed` | No domain (home server, LAN, quick test) — **default fallback** | ECDSA P-256 cert, validity ≤ 14 days, auto-rotated. Browsers connect via WebTransport `serverCertificateHashes`; hash is in the connect link and refreshed through the hosted MC / directory. WSS fallback is **not** available (browsers reject self-signed for WS) — UI must say so clearly. |
 
Investigate in M10: IP-based hostnames (e.g. `sslip.io`) as a way to get an `acme` cert with only a
public IP. Treat as optional; document results.
 
### 8.4 Accounts and auth (per server)
- SQLite in the data directory: accounts, sessions, invites, bans, audit log.
- **Invite links** created by FlightDirector, each with role, expiry and max uses.
- Login methods:
  - **Crosslink ID** (§8.5) — **default**; one identity for all servers; Discord login happens
    there. Config `crosslink_id.enabled` (default true).
  - invite-created local account (username + password, argon2) — **always available, offline**;
  - Discord via the host's **own** Discord app (`discord.mode = "own"`) — for hosts who do not
    want Crosslink ID; `discord.mode = "off"` disables it.
- Every login maps to a **local account record** on the server (keyed by Crosslink ID `sub`,
  local username, or Discord ID). Roles, bans and history live in that record. A local account
  can later be linked to a Crosslink ID.
- New accounts: created on first Crosslink ID login if `self_signup` allows it (with a default
  role), otherwise the player must use an invite link.
- Game clients: Crosslink ID in-game login (§8.5, via the Discord Social SDK or a device code)
  by default; per-account game token (pasted once) for local accounts; anonymous Pilot if
  `allow_anonymous_pilots`.
- Browser transport auth: web session → short-lived ticket from `axum` → first WebTransport
  stream message (or WS message) → server binds the granted role.
 
### 8.5 Crosslink ID (own mini identity service)
 
A small project-run service at `https://crosslink-id.safeshows.dev` (crate `crosslink-id`). It
gives every player one identity across all servers and is designed around the **Discord Social
SDK**. It holds **identity only** (stable `sub`, display name, avatar, linked Discord ID,
passkeys); roles stay per server.
 
Scope is deliberately small. Build only the flows below; use vetted crates for every primitive
(`jsonwebtoken`, `oauth2`, `webauthn-rs`, `rand`/`getrandom`); **no passwords are stored**.
 
#### Data (SQLite)
- `identities` (`sub` = random 128-bit ID, display name, avatar URL, created/updated)
- `discord_links` (`sub` ↔ Discord user ID, unique)
- `passkeys` (`sub` ↔ WebAuthn credentials) — for players without Discord
- `servers` (`client_id`, name, origin, redirect URI, owner `sub`?, created, last used)
- `refresh_tokens` (hashed, `sub`, client, expiry, revoked) — no Discord tokens stored
 
#### Sign-in methods
1. **Discord (web)**: standard Discord OAuth2 (code + PKCE, scope `identify`; `guilds.members.read`
   only when a server asks for role mapping, §8.6). Client secret stays on the service.
2. **Discord (in game, Social SDK)**: the mod runs the SDK's authorization with a PKCE code
   challenge; the mod sends the resulting **authorization code + code verifier** to
   `POST /sdk/discord/exchange`; the service exchanges it with Discord using the client secret,
   then returns to the mod:
   - the **Discord access + refresh token** (for the mod to hand to the SDK — never stored by the
     service), and
   - a **Crosslink refresh token**.
   Refreshing Discord tokens later goes through `POST /sdk/discord/refresh` (stateless proxy,
   because the secret is needed). The mod never contains the client secret.
3. **Passkey** (players without Discord): WebAuthn registration/login on the account page; in the
   game via a device code (below).
4. **Provisional Discord accounts**: for passkey-only players, Crosslink ID acts as the
   **external identity provider** for the Social SDK's provisional accounts — the mod obtains a
   Crosslink ID token and passes it to the SDK's provisional-token call so the player still gets
   SDK features (friends, lobbies, voice). When the player later links Discord, the provisional
   account is merged. **Verify the exact requirements** in Discord's provisional-account /
   identity-provider docs before building (issuer config, token format, signing algorithm).
 
#### Tokens
- Signed JWTs (ES256), `kid` + rotation; JWKS at `/.well-known/jwks.json`; a minimal discovery
  document at `/.well-known/openid-configuration` (issuer, endpoints, JWKS) so standard
  OIDC libraries and Discord's identity-provider config can read it.
- **Server tokens**: `aud` = that server's `client_id`, lifetime ≤ 5 min, used once to create a
  server session.
- **Crosslink refresh tokens**: long-lived, rotating on use, revocable from the account page.
 
#### Servers as clients
- On first run with `crosslink_id.enabled`, the host signs in with their own Crosslink ID
  (owner sign-in is **required**, so every server has an accountable owner `sub`), then the server
  registers at `POST /servers` (name, origin, redirect URI) and stores its `client_id` + secret.
  Policy: HTTPS redirect on
  exactly one origin, no wildcards, rate limits per IP, unused clients removed after N days.
- Browser login to a server: authorization code + PKCE against Crosslink ID → consent page
  showing server name and exact host (first time only) → code → server exchanges it for an
  `aud`-bound ID token.
- Game login to a server: the mod calls `POST /token/server` with its Crosslink refresh token and
  the target `client_id` → receives a short-lived `aud`-bound token → sends it in `Hello`.
- Servers verify with the cached JWKS: signature, `iss`, `aud`, `exp`, nonce (browser flow).
 
#### Device code (fallback for in-game login without Discord)
- `POST /device` → user code + URL; player opens it, signs in (passkey or Discord), approves;
  the mod polls and receives a Crosslink refresh token.
 
#### Account page
- Display name/avatar, linked Discord, passkeys, active sessions (revoke), list of servers the
  identity has logged in to (from consent records), **delete account** and **export data**.
 
#### Independence and failure behaviour
- Crosslink ID is optional per server. Local accounts, invites, game tokens and `own` Discord
  mode always work without it.
- Crosslink ID down → new Crosslink ID logins and token refreshes fail; existing server sessions
  keep working; servers never need it to start or run.
 
#### Privacy and operations (project is EU-based → GDPR applies)
- Privacy policy: what is stored (`sub`, display name, avatar, Discord ID, passkey public keys,
  consent records), why, retention. No email collected.
- Minimal logs; no per-server activity beyond the login/consent itself.
- Encrypted SQLite backups (e.g. Litestream or scheduled snapshots), restore tested.
- Security review checklist in `crates/crosslink-id/SECURITY.md` (PKCE everywhere, state/nonce,
  token lifetimes, key rotation, rate limits, CSRF on account page) and tests for each item.
 
### 8.6 Discord role mapping (optional, per server)
- FD sets `discord.guild_id` and a mapping, e.g. `"Flight Controller" role id → Controller`,
  `"Flight Director" role id → FlightDirector`, default for other guild members → Observer,
  non-members → **denied** (default) or Observer (configurable).
- Works with Crosslink ID (the server's login request names its guild; Crosslink ID requests
  `guilds.members.read` for that login and puts `guild_roles` in the server token) and in `own`
  mode (server queries Discord itself).
- Roles are re-evaluated on each Discord login; FD can force a refresh by asking users to log in
  again. Manual role overrides in the FD console win over the mapping.
 
### 8.7 Admin (FlightDirector console)
Kick, ban (account + IP), role changes, invite management, world backup/restore/reset,
audit log view, server settings that are safe to change at runtime.
 
### 8.8 Directory (optional)
If `announce = true` and `directory_url` is set (default: project directory), the server
periodically posts name, version, player count, connect link. Off by default. Server must work
identically with it off.
 
### 8.9 Persistence and config
World save + system snapshot as files, SQLite for the rest. Config via TOML + env overrides.
Structured logs with `tracing`.
 
---
 
## 9. Mission control (`web/`)
 
- Nuxt 4, built static, embedded into the server via `rust-embed`. Every server serves it at
  `https://<host>:50202/`.
- The same build is also deployed to `crosslink-mc.safeshows.dev`, where it accepts any connect
  link (useful for self-signed servers, since the page already has a trusted HTTPS origin).
- Routes are consoles: `/` (overview), `/map`, `/flight/:craft`, `/fido`, `/events`, `/admin`.
- Transport module: WebTransport first; fall back to WebSocket with the same WASM codec; show the
  active transport and, in self-signed mode, explain why there is no fallback.
- Map: 2D ground track + orbit plot from `SystemSnapshot` + state vectors. No game textures.
- Commands: send `Command`, show `Delivered → Accepted/Rejected` from acks.
 
---
 
## 10. Packaging
 
- Release artefacts: Linux x64 + arm64 (musl, static), Windows x64 `.exe`, OCI image
  (multi-arch, runs on Podman and Docker), checksums.
- `deploy/`: `Containerfile`, `compose.yaml` example (podman-compose / docker compose), systemd
  unit, example `crosslink.toml`.
- Web build happens before the Rust build in CI so the binary always embeds the current UI.
- Mod release: zip with `mod.toml` and install instructions for `Content/` + `manifest.toml`.
 
---
 
## 11. Game mod (`crosslink-mod`) — Oxidizer spike FIRST
 
Before writing mod logic, investigate Oxidizer and record findings in `docs/OXIDIZER-NOTES.md`.
Confirm whether Oxidizer exposes, from Rust:
 
1. Per-frame hook on the game thread.
2. Reading the active vessel's state (body-fixed and inertial position/velocity, attitude,
   on-rails/landed).
3. Spawning a vessel from a serialized definition and removing it.
4. Setting a non-active vessel's state every frame (on rails and off rails).
5. Reading/setting universe time and warp rate.
6. Serializing a vessel / world to bytes and back.
7. Reading celestial body data (for `SystemSnapshot`) and the installed KSA build + mod list.
8. Drawing UI (ImGui) for server browser, connect-link entry, and accept/reject command prompts.
9. **How KSA propagates orbits**: patched conics or n-body, SOI rules, body rotation model,
   reference frames, and exact constants — needed to make `crosslink-orbit` match (§7.1).
10. Running the local simulation at less than real time without stalling (needed for subspaces),
    warping the local clock forward to a target `ut`, and holding it (proximity sync, §6.4).
11. A small **recording tool**: dump the active craft's states + `ut` to a file, used as test
    data for `crosslink-orbit`.
12. For the optional headless mode (§12): `KSA.exe --help` output (KSA ships
    `System.CommandLine.dll`), whether the game starts without the Ahwoo launcher, and where the
    simulation step lives relative to the render loop. Report only; do not patch yet.
 
13. Docking: detecting a docking-port target/approach, blocking or allowing the latch, merging
    two vessels into one and splitting them again, and part ownership tracking.
 
For anything missing: propose a minimal C# shim with a C ABI that Rust calls, and list exactly
which functions it needs. **Do not build the shim until the user approves.**
 
Mod threading:
- Networking on its own thread / small tokio runtime; channels to the game thread; the game
  thread never blocks on I/O.
- Each frame: drain incoming → interpolate each remote craft along **its own** timeline (by the
  `ut` in its states) → apply; sample local craft → enqueue outgoing (20 Hz active craft,
  2 Hz others) + `ClientTime` at ~2 Hz.
- Only the player's own craft are simulated locally. Remote and server-owned craft are never
  simulated, only interpolated.
- UI: subspace indicator (synced / behind by N s), "Sync" button when on rails, prompt when held
  for proximity sync.
- Stores pinned server certs and game tokens in the user's KSA documents folder, never in the
  install directory.
 
Oxidizer facts (from the user's machine):
- Oxidizer API comes from crates.io (exact crate name to confirm in M4).
- Loader 0.15.0, managed by **ksamods-desktop**:
  `C:\Users\user\AppData\Local\ksamods-desktop\loaders\Oxidizer\0.15.0-16d3fd50805f\oxidizer.exe`;
  game instance (mods/, saves/, Logs/) at
  `C:\Users\user\AppData\Local\ksamods-desktop\library\instances\oxidizer`.
- Dev loop: build a mod zip; the user installs it through the ksamods-desktop UI (no deploy
  script writes into the instance).

KSA install facts (from the user's machine, for reference):
- Default install: `C:\Program Files\Ahwoo\Games\Kitten Space Agency` (read-only access OK for
  the spike; never write)
- Content in `Content/`; the base game is itself a mod (`Content/Core/mod.toml`); load order in
  `manifest.toml`; build versions in `Content/Versions/*.json`. Bundled runtime is .NET 10.
- Never write to the install directory.
 
---
 
## 12. Optional headless physics (`crosslink-headless`)
 
Experimental and **last in priority**. The default server never needs the game; this mode only
adds full KSA physics for things orbit propagation cannot cover (landed / in-atmosphere craft
with no owner, contested docking, physics-level validation).
 
### 12.1 Auto-detection (`physics = "auto" | "orbit" | "headless"`, default `auto`)
In `auto`, the server looks for a KSA install, in order:
1. `ksa_path` in `crosslink.toml` or `CROSSLINK_KSA_PATH`,
2. the server binary's folder and its parent,
3. the default install `C:\Program Files\Ahwoo\Games\Kitten Space Agency`.
 
A folder counts as KSA if it contains `KSA.exe`, `KSA.dll` and `Content/Versions/`; the newest
file in `Content/Versions/` gives the build.
 
### 12.2 Pre-flight checks (any failure → `orbit` mode with a clear log line)
- The installed build is in the headless patch's supported-builds list.
- The world's mod list is installed in that copy.
- `crosslink-headless` is installed. The server **never installs it on its own**; it prints
  `crosslink-server --install-headless`, which installs only when the host runs it.
 
### 12.3 Launch and supervision
- Start `KSA.exe` as a child process: hidden/offscreen window, lowest graphics settings, real GPU
  if present, otherwise **Mesa lavapipe** (CPU Vulkan) selected via the Vulkan loader's driver
  environment variable.
- Pass a one-time secret via environment variable; the child connects over loopback as
  `Simulator`.
- The patch mod skips presenting frames, stubs audio/input/UI, and drives the simulation from a
  fixed tick.
- Heartbeats; on crash restart with exponential backoff; after repeated failures fall back to
  `orbit` mode and post an event to mission control.
- The current physics mode is shown in the server log and the FD console.
 
### 12.4 What the Simulator owns
- Landed / in-atmosphere craft with no owner.
- Contested close-range situations and docking when configured (`headless_docking = true`).
- Optional physics-level validation of pilot reports.
Pilots always remain authoritative for their own active flight (responsive controls).
 
### 12.5 Limits
- Windows first. Linux via Wine is a later experiment; most Linux/Docker hosts will run `orbit`.
- Much higher CPU/RAM use than the server; warn at startup.
- Each host needs their own legitimately owned KSA copy; the project never ships game files or
  patched binaries — only the patch mod.
- Patches break with KSA updates; the supported-builds list is the safety net.
 
---
 
## 13. Discord integration
 
One Discord application (owned by SafeShows, Social SDK enabled) is used for everything: the
Discord identity provider inside Crosslink ID (§8.5), the central bot, and the Social SDK in the
mod. Its Application ID is public; the client secret and bot token live only in the
`crosslink-id` / `crosslink-relay` environments,
never in the repo or the mod.
 
### 13.1 Server webhooks (built into every server, no dependency)
- FD pastes a Discord webhook URL in the FD console (`discord.webhook_url`).
- Posts events: server online/offline, players join/leave, launches, orbit reached, docking,
  landings, aborts.
- One **live status message** (players, craft, main time, warp, subspace offsets) edited in place
  every 30–60 s.
- Rate-limit aware; failures never affect the game.
 
### 13.2 Central bot (`crosslink-relay`, optional, project-run)
- Same Discord app, with a bot user. Uses Discord's **HTTP interactions endpoint** (no gateway
  connection) at `https://crosslink-relay.safeshows.dev/interactions`.
- Linking: `/crosslink link` in Discord shows a one-time code → FD enters it in the FD console →
  the server opens an **outbound** WebSocket to the relay (works behind NAT and in self-signed
  mode).
- Commands: `/crosslink status`, `/crosslink craft <name>`, `/crosslink invite role:<role>`
  (DMs an invite link), go/no-go polls as Discord buttons mirrored into mission control,
  abort alerts.
- Permission checks use the linked server's Discord role mapping (§8.6), evaluated by the server.
- Relay is pass-through only (no storage of server events). `own` bot-token mode available for
  hosts who do not want the relay. Relay down → Discord commands stop; game, MC and webhooks
  unaffected.
- No live member/role sync (needs gateway + privileged intent); roles re-checked at login.
 
### 13.3 Social SDK in the mod (`discord_social_sdk` 0.2.0)
- The Discord `Client` lives on the **game thread**: created in the mod's start-up hook,
  `run_callbacks()` called from the per-frame hook. Handle types are not `Send`/`Sync`; do not
  move them to the network thread. Communicate with the network thread via channels.
- Load the SDK DLL **explicitly from the mod's own folder** (full-path load / delay-load), never
  rely on it being next to `KSA.exe`, never write to the install directory.
- Features, in order:
  1. **Rich presence + Join**: "On <server> · orbiting <body> · N pilots"; party size; Join
     secret = the server's connect link; launch command registered so Join starts KSA and
     connects. Art assets uploaded in the Developer Portal.
  2. **In-game login through the SDK**: one sign-in gives both the SDK connection and the
     Crosslink identity — SDK authorization (PKCE) → code exchanged by Crosslink ID
     (§8.5, method 2) → Discord tokens to the SDK + Crosslink refresh token to the mod.
     Players without Discord use a passkey via device code and get a provisional Discord
     account through Crosslink ID (§8.5, method 4).
  3. **Lobbies + voice loops (experimental)**: one lobby per server or mission; voice loops
     (e.g. Flight, Pilots) with membership decided by Crosslink roles; optional linked channel
     to the community's Discord. Provisional accounts for players without Discord.
- Web mission control cannot use the SDK; web users join voice through the normal Discord app in
  the linked channel.
 
### 13.4 Pre-checks before building on the SDK
- Read the Social SDK terms: redistribution of the SDK DLL inside a mod for a third-party game,
  and use under the project's own app. **Stop and report to the user before shipping the DLL.**
- Check whether text/voice communication features need approval from Discord for this app.
- Check whether the in-game auth flow requires the "Public Client" setting; enable only if the
  flow needs it.
 
---
 
## 14. Milestones
 
Each milestone ends with: tests passing, `cargo clippy -- -D warnings` clean, `cargo fmt`, and a
short note in the commit about what was verified.
 
### M0 — Scaffold
- Workspace, crates, CI (build, test, clippy, fmt, wasm build of protocol, web build).
- **Done when:** CI green on the skeleton; `crosslink-protocol` builds for wasm32.
 
### M1 — Protocol crate
- Messages from §5.4, codec, datagram size checks, version constant, `docs/PROTOCOL.md`.
- **Done when:** round-trip and size tests pass on native and wasm (`wasm-pack test --node`).
 
### M2 — Server core (self-signed mode only)
- QUIC endpoint, Hello/Welcome/Reject, roles, ownership check, state relay, clock broadcast,
  first-run config generation, self-signed cert + connect link printing.
- **Done when:** loopback integration test with two in-process clients: A's states reach B,
  B cannot send states for A's craft, an observer does not start the clock.
 
### M3 — Test bot + orbit crate (first pass)
- `crosslink-orbit` with Keplerian propagation (refined after M4 to match KSA).
- `crosslink-bot` connects via connect link as a Pilot and flies N fake craft. It can run its
  local clock at a configurable `sim_rate` (e.g. 0.5×) to emulate a slow PC.
- **Done when:** two bots see each other's craft at correct positions at matching `ut`. This is
  the test harness for everything after.
 
### M4 — Oxidizer spike + minimal mod
- Do §11 investigation (items 1–13), write `docs/OXIDIZER-NOTES.md`, **stop and report to the
  user**.
- After approval: mod connects via connect link, sends local craft state, shows remote craft
  (on rails only); recording tool for orbit test data.
- **Done when:** two real game clients see each other's craft in orbit, moving, clock in sync.
 
### M5 — Embedded web feed (no auth yet)
- `wtransport` endpoint + WebSocket fallback + WASM codec; static Nuxt build embedded with
  `rust-embed`; page lists craft with live numbers. Behind `--dev-no-auth`.
- **Done when:** in self-signed mode, the embedded page shows live bot craft over WebTransport
  (cert-hash pinning) in Chrome and Firefox; with a real cert, WS fallback works when
  WebTransport is disabled.
 
### M6 — System snapshot + map
- Mod uploads `SystemSnapshot`; server stores and serves it; ground track + orbit view
  (browser uses `crosslink-orbit` via WASM for predictions).
- **Done when:** map shows bot and real craft over the correct bodies.
 
### M7 — Server orbit authority + validation
- Match `crosslink-orbit` to KSA's model using the M4 recordings; authority handoff (§7.2);
  persistence of ownerless craft; validation (§7.4).
- **Done when:** recorded real orbits are reproduced within the documented error threshold; a
  pilot disconnects in orbit, the craft keeps moving on the server and on the map, and when the
  pilot rejoins later it loads at the propagated position with no visible jump; a bot sending
  impossible jumps is flagged in the FD console.
 
### M8 — Subspaces and proximity sync
- Main time never waits for clients; per-client offset tracking; `ClientTime`, `SubspaceInfo`,
  `SyncRequest`, `SyncHold`; rendering of remote craft on their own timeline; catch-up on rails
  and via Sync button; warp rules (§6.3); proximity sync (§6.4); offsets shown in mission control.
- **Done when (bot tests):** a bot at `sim_rate` 0.5 falls behind while a normal bot and main time
  keep full speed; the slow bot catches up when on rails / on `SyncRequest`; two bots entering
  `sync_range_m` are held together while a third bot is unaffected; craft in different subspaces
  cannot dock. **Then** verified with two real game clients, one throttled.
 
### M9 — Accounts, invites, roles, admin
- SQLite, admin link on first run, invite links, local login, game tokens, Discord `own` mode,
  FlightDirector admin console, audit log, rate limits. Remove reliance on `--dev-no-auth`.
- `crosslink-id` core (§8.5): Discord web sign-in, server registration, browser login + consent,
  server tokens, refresh tokens, device code, JWKS/discovery, account page basics; server-side
  client: registration, login, JWKS verification, account linking. Run locally in dev.
- Discord role mapping (§8.6) in `own` mode.
- **Done when:** fresh server → admin link → invite a viewer and a controller → viewer cannot send
  commands, controller can, every action is in the audit log; a fresh server self-registers with
  a local `crosslink-id` and a player logs in with Crosslink ID in the browser and in the mod
  (device code); tokens with wrong `aud`, wrong `iss`, reused nonce, expired `exp` or a reused
  refresh token are rejected; a wildcard or non-HTTPS redirect registration is refused;
  stopping `crosslink-id` breaks only new logins; a mapped Discord role grants the right role
  in `own` mode; every item in `SECURITY.md` has a test.
 
### M10 — Certificate modes + packaging
- `acme` and `files` modes with hot reload; release artefacts (§10); `docs/SELF-HOSTING.md`;
  investigate IP-hostname ACME (`sslip.io`) and document.
- **Done when:** on a clean Linux VPS and a clean Windows PC, a new user goes from download to
  a working server + mission control by following `SELF-HOSTING.md` alone, in all three modes.
 
### M11 — First command round-trip + webhooks
- `ManeuverNode` from web → server → pilot mod prompt → accept creates the node in-game → ack.
- Server webhooks (§13.1): events + live status message.
- **Done when:** end-to-end works with a real game client; reject and expiry paths tested with
  bot; a configured webhook posts events and keeps one status message updated.
 
### M12 — Docking and control handoff
- §7.3: protocol messages, docking window and handoff windows in the mod, server state machine
  (offer → answers → agreed / cancelled, timeouts), authority changes at a shared `ut`, part
  ownership on undock, `claim_ownerless`, FD console list with force/cancel, audit log.
- **Done when (bots first):** dock request with matching answers → agreed; mismatched pilot
  choice → not agreed until fixed; timeout / decline / leaving range → cancelled and no latch;
  timed handoff returns on expiry; FD force works and is logged. **Then** with two real game
  clients: two players agree, dock, fly as one craft, undock, and each gets their part back.
 
### M13 — Project-run extras (optional)
- **Crosslink ID** (§8.5) in production on Coolify at `crosslink-id.safeshows.dev`: passkeys,
  `guild_roles`, account page (sessions, delete, export), key rotation runbook, backups, privacy
  policy.
- `crosslink-relay` central bot (§13.2): interactions endpoint, link codes, outbound server
  WebSocket, slash commands, go/no-go buttons.
- `crosslink-directory` service + opt-in announce; server browser in mod and web UI.
- Deploy hosted mission control to `crosslink-mc.safeshows.dev` (Cloudflare proxied, Full strict).
- Reference server on `crosslink-play.safeshows.dev` (DNS-only, `acme` mode via Cloudflare DNS-01
  token), deployed with Docker Compose via Coolify. UDP ports exposed directly, not via Traefik.
- **Done when:** the reference server is listed, joinable from the mod's server browser, and its
  mission control works both embedded and from the hosted site; a fresh self-hosted server with
  no config lets players log in with Crosslink ID (via Discord) and self-registers under the
  policy; account deletion on the account page removes the identity and its links; stopping Crosslink ID breaks only new logins; a linked server answers `/crosslink status` and a go/no-go poll started
  in mission control can be voted on from Discord.
 
### M14 — Headless physics (optional, experimental)
- **Step 1, viability test (stop and report):** start the host's KSA with lavapipe and a hidden
  window, load a save, check that a landed craft stays on the ground and an orbiting one moves
  correctly; measure CPU/RAM and achievable sim rate.
- **Step 2, only after user approval:** `crosslink-headless` patch mod, auto-detection and
  pre-flight checks (§12.1–12.2), launch/supervision (§12.3), `Simulator` role, hand-off of
  ownerless landed craft (§12.4), fallback to `orbit` mode.
- **Done when:** a Windows host with KSA installed starts in `headless` mode automatically, an
  ownerless landed craft stays physically simulated, killing the child process falls back to
  `orbit` mode after retries, and a host without KSA starts in `orbit` mode with no errors.
 
### M15 — Social SDK in the mod
- §13.4 pre-checks first, **stop and report**.
- Then: Discord client on the game thread, explicit DLL loading, rich presence + Join (§13.3.1),
  in-game login through the SDK + Crosslink ID exchange (§13.3.2), provisional accounts for
  passkey players after verifying Discord's identity-provider requirements.
- **Done when:** a friend clicks Join on a player's Discord profile, KSA starts and connects to
  the right server; one in-game Discord sign-in both connects the SDK and logs into a server
  with the mapped role, without a pasted token; a passkey-only player gets SDK features through
  a provisional account.
 
### M16 — Lobbies and voice loops (optional, experimental)
- §13.3.3 after approval checks pass.
- **Done when:** two roles hear only their own loops; a player without Discord joins with a
  provisional account.
 
---
 
## 15. Working rules for Claude Code
 
- Ask before: adding the C# shim, changing the transport choice, changing role semantics, adding
  any dependency on a project-run service, anything touching the user's KSA install, and
  starting step 2 of M14 (headless patching), shipping the Discord SDK DLL (§13.4), and adding
  any sign-in method or token type to Crosslink ID beyond §8.5.
- Keep `docs/PROTOCOL.md` in sync with `crosslink-protocol` in the same commit.
- Small, reviewable commits per step. Do not push or open PRs unless asked.
- No game files, assets or decompiled KSA code in the repository.
- KSAMultiplayer (github.com/LaurensDeV/KSAMultiplayer, MIT) may be read for ideas
  (`docs/DESIGN.md`, `src/Protocol/`, `src/Directory/`). If any code is ported, keep its MIT
  notice and record it in `THIRD_PARTY.md`.
 
---
 
## 16. Open questions (resolve as they come up)
 
1. ~~Oxidizer API coverage~~ → covered by reflection + Harmony; **no C# shim** (docs/OXIDIZER-NOTES.md).
2. ~~Universe time in KSA~~ → `UniverseTime` = **Int128 nanoseconds**; wire keeps `f64` seconds, converted at the edges.
3. ~~Default warp rule / `max_subspace_offset_s`~~ → **`vote`**, offset **unlimited**.
4. How the world's system variant (SolSystem, SolSystemDense, …) is identified in a save.
5. ~~Who uploads `SystemSnapshot`~~ → **only a game client logged in with the FlightDirector
   role**. Pilots without that role never upload it; until an FD has uploaded one, the map has
   no bodies.
6. Whether IP-based hostnames are reliable enough to recommend for `acme` mode.
7. ~~Licence~~ → **AGPL-3.0-only** for everything (server, mod, protocol, orbit, web, id, relay).
   Note: any code ported from KSAMP (MIT) keeps its MIT notice in `THIRD_PARTY.md`.
8. Good default for `sync_range_m` and the hysteresis before releasing a proximity hold.
9. ~~KSA's orbit model~~ → **patched conics with SOI**; frames CCI/CCF/CCE/ECL/ORB. Drives M7.
10. Whether headless KSA runs at a usable speed on lavapipe (M14 step 1).
11. ~~Crosslink ID server registration~~ → **owner sign-in required** (accountable owner `sub`).
12. ~~Non-guild-members default~~ → **denied**.
13. Social SDK terms: may the DLL be redistributed in a mod for a third-party game?
14. Do KSA's developers plan their own Discord integration (possible rich-presence conflict)?
    **Found in M4: KSA already ships its own multiplayer (RakNet, host-authoritative).** See
    docs/OXIDIZER-NOTES.md; decide how Crosslink positions itself against it.
15. ~~Global sanctions~~ → **identity-only**, no shared ban lists.
16. Discord provisional accounts with an external identity provider: exact issuer/token
    requirements and whether they need approval for this app.
17. ~~Account page~~ → **small Nuxt app** (same stack as mission control), served by
    `crosslink-id`. Needs CSRF protection on its API calls (§8.5 SECURITY.md).
18. ~~Oxidizer crate~~ → `oxidizer_api` 0.9 (API_VERSION 8), Oxidizer 0.15.0.
 