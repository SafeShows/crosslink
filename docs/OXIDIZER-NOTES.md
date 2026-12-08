# Oxidizer / KSA API spike (M4, PLAN §11)

Date: 2026-12-07. KSA build **2026.11.25.5949**, Oxidizer **0.15.0**, `oxidizer_api` **0.9.0**
(API_VERSION 8).

## How this was found

Everything here comes from **public** API listings and documentation. No KSA code was decompiled
or copied.

- The `oxidizer_api` 0.9.0 source (crates.io) and the Oxidizer README.
- The Rhai definition files Oxidizer writes from the installed game's public metadata, in
  `Documents/My Games/Kitten Space Agency/oxidizer/definitions/` (`ksa.d.rhai` for static
  members, `__static__.d.rhai` for instance members). These name about 3,500 methods and 13,000
  properties.
- The developer changelogs in `Content/Versions/*.json`, read only.

Static listings show that a member **exists** and what its signature is, but not how it
**behaves**. Items marked **(run-time check)** still need a probe in the running game; see the
last section.

## Shape of Oxidizer

- **Reflection bridge.** A C# bridge using Harmony hooks `Program.OnFrame` and the UI.
  Through it, Rust mods can get, set and call **any** member by name, and reflection reaches
  non-public members too. They can also Harmony-patch **any** method, as prefix or postfix,
  and read or replace its return value.
- **Typed bindings.** `oxidizer --bindgen ksa.rs` produces typed wrappers for the public API.
  They are tied to one KSA build: against another build every call does nothing after one log
  line.
  - Decision: crosslink-mod uses the **by-name** API, which keeps working across game updates,
    plus a thin typed layer of our own for the ~30 members we use.
  - We don't commit generated bindings, because they are derived from KSA's metadata.
- **Mod entry points.** `Mod` has `init`, `loaded` (after content loads), `frame(player_time, dt)`
  (after `Program.OnFrame`), `gui`, `menu`, `unload`, `saving` and `save_loaded`. Rust mods
  hot-reload.
- **Game thread only.** `Obj` handles are .NET GC handles and are only used on the game thread.
  `physics::register_force` callbacks run on physics worker threads and must not call into the
  game.
- **Per-save data.** `save::set` / `save::get` store data inside each save.
- **Settings and threads.** `config_path(id)` gives the folder for settings and pinned certs,
  outside the install. A mod may start its own threads; it must stop them in `unload`.
- **Ownership.** Oxidizer and `oxidizer_api` are SafeShows projects, the same owner as Crosslink.
  Anything missing can be added to Oxidizer itself.
- **No C# shim needed.** Nothing below requires the shim from PLAN §11 (Q1).

## The 13 items

| # | Need | Status | How (public API) |
|---|---|---|---|
| 1 | Per-frame hook on game thread | **Yes** | `Mod::frame(player_time, dt)`, after `Program.OnFrame`. |
| 2 | Read active vessel state | **Yes** | `Program.ControlledVehicle`. `Vehicle.GetPositionCci/Cce/Ecl()`, `GetVelocityCci/Cce/Ecl()`, `GetBody2Cci()` (attitude, `doubleQuat`), `Orbit`, `Situation`, `HasPhysicsBubble`, `TotalMass`, `PropellantMass`, `Id`, `GetStateVectorsAt(t)`. **(run-time check):** which `Situation` values mean landed or on rails. |
| 3 | Spawn vessel from definition, remove it | **Yes** | `Vehicle.CreateVehicleFromSaveGameData(system, VehicleData)`, or `Vehicle.CreateVehicle(system, body2Cce, bodyRates, parent, id, rootPart, orbit)`. Removal: `Universe.DestroyVehicle(vehicle, crew, cause)`. |
| 4 | Set a non-active vessel's state every frame | **Likely** | On rails: `Orbit.CreateFromStateCci(parent, UniverseTime, posCci, velCci, color)` then `Vehicle.Teleport(orbit, body2Cce, bodyRates)`. In a physics bubble: `TakeOffRails`, `AddToBubble`/`RemoveFromBubble`. **(run-time check):** cost and side effects of calling `Teleport` every frame; whether a remote vehicle can be kept out of the local physics bubble. |
| 5 | Read/set universe time and warp | **Read: yes. Set rate: yes. Set time: no public setter.** | `Universe.GetElapsedTime()` (`UniverseTime`), `GetElapsedSeconds()`, `SimulationSpeed`, `SetSimulationSpeed(float, alert)`, `IsPaused()`, `GetAchivedSpeedFraction()`, **`AutoWarpTo(endTime, margin, uncapped)`**, `AutoWarpStop`. Setting time directly needs a non-public member (by-name reflection) or a save load. |
| 6 | Serialize vessel/world to bytes and back | **Yes** | `Vehicle.SerializeSave()` / `DeserializeSave()`, `VehicleData`, `VehicleSaveData.WriteTo`, `UniverseData.LoadFrom/WriteTo`, `Universe.DeserializeSave(UniverseData)`, `GameSaves.MakeSave/LoadSaveGame(name)`. **(run-time check):** the byte format (`WriteTo` target) and its size. |
| 7 | Celestial data, build, mod list | **Yes** | `Universe.CurrentSystem` → `CelestialSystem.All/Id/HomeBody`. `Celestial.Mass`, `MeanRadius`, `Parent`, `Children`, `Orbit`, `Period`, `GetAxialTilt()`, `GetBodyRates()`, `GetRotationAxisCce()`, `ComputeSphereOfInfluenceRadius()`. `Astronomical.Id`. Build: `api.ksa_version` (KSA.dll module version id) and the newest `Content/Versions/*.json` `build`. Mods: KSA's `manifest.toml` plus `oxidizer_api::mod_statuses()`. |
| 8 | ImGui UI | **Yes** | `oxidizer_api::imgui` (windows, tables, popups, text input), `ksa_ui` (the game's own window style), `menu` entries. Covers the server browser, link entry, command prompts and the dock/handoff windows. |
| 9 | KSA orbit model | **Patched conics, with SOI.** | `PatchedConic`, `Vehicle.ContainsPatch`, `ParentPatchIdHash`, `PhysicsStates.CheckSoiTransitions`, `Celestial.SphereOfInfluenceRadius(sma, mass, parentMass)` with `IOrbiter.SOI_ALPHA` (probably the Laplace exponent 2/5; **(run-time check)**). Elliptic, parabolic (`Parabolic` type) and hyperbolic orbits. Orbits are built from `mu` (`Orbit.Create(..., centralMass)`). Bodies rotate (`GetBodyRates`, axial tilt, `GetCci2Ccf(t)`). **Frames:** see the next table. Torque-free rigid-body rotation solvers exist for attitude. |
| 10 | Sim below real time, warp to a target, hold | **Mostly** | KSA already runs slower than real time when it can't keep up (`GetAchivedSpeedFraction`). Warp to a target `ut`: **`Universe.AutoWarpTo`**. Hold: `SetSimulationSpeed` low or paused. **(run-time check):** pausing locally without pausing UI and input, and whether `AutoWarpTo` stops exactly at the target. |
| 11 | Recording tool | **Yes** | Item 2 getters in `frame` → a file in `config_path` folder. Straightforward. |
| 12 | Headless: `KSA.exe --help`, launcher-free start, sim vs render loop | **Partly, not run** | Oxidizer standalone already starts KSA **without the Ahwoo launcher** (via `hostfxr` and the game's `Main`). KSA itself has `Networking.Network.StartDedicatedServer(ServeOptions)` (see below). **`KSA.exe --help`** (run 2026-12-07, with your OK): the flag is ignored and no help is printed. The game starts straight away **without the Ahwoo launcher**, logs to stdout, and reaches a loaded system (`instantiated 'Sol' system`) about 8 s after start on this PC. Settings come from `Documents/My Games/Kitten Space Agency/settings.toml`. |
| 13 | Docking | **Hooks available** | `DockingPort.IsTarget(vehicle, targetVehicle, port)`, `WithinPosition/Angle/KineticEnergyTolerance`, `DockingEvent.Apply` (Harmony prefix returning `false` should block a latch), `Part.Decouple(oldVehicle) → Vehicle` for splitting, `DockingPort.SerializePreDockRecords`. Part ownership: per-part ids via `Vehicle.SerializeLocalIdData`. **(run-time check):** that blocking `DockingEvent.Apply` leaves the craft in a sane state (bump, no latch). |

### Reference frames (from member names)

| Name | Meaning (inferred) |
|---|---|
| CCI | Celestial-centred inertial: origin at the parent body, inertial axes. Physics uses it away from bodies (`ForceInput.frame` 0). |
| CCF | Celestial-centred fixed: rotates with the body. Physics uses it near bodies (`frame` 1). |
| CCE | Celestial-centred, ecliptic-aligned axes (`GetCce2Cci`, `GetCce2Ccf(t)`). |
| ECL | Ecliptic, system-wide (`GetPositionEcl`, `GetBodyFixed2Ecl`). |
| ORB | Orbit plane (`Orb2ParentCci`, `GetPositionOrb`). |

Consequence for the protocol: `pos_inertial` should be **CCI of the current parent body**, and
`pos_fixed` **CCF**. Body rotation is not about a +z axis with zero tilt, as `crosslink-orbit`
assumes now; it uses each body's `GetCci2Ccf(t)`.

## Answers to PLAN §16

- **Q1 (shim needed?): No.** Oxidizer's reflection plus Harmony covers everything found. Gaps
  go into Oxidizer itself.
- **Q2 (time representation):** KSA's `UniverseTime` is a **128-bit integer of nanoseconds**
  (`FromNanoseconds(Int128)`, `Seconds()`). Our `f64` seconds keeps ≈ 0.1 µs resolution at 30
  years of game time, so it is fine on the wire. Converting at the edges is
  `Seconds()` / `FromNanoseconds(round(ut·1e9))`.
- **Q4 (system variant in a save):** the system has an `Id` (`CelestialSystem.Id`), and KSA's
  own multiplayer switches system on join, so the id lives in `UniverseData`.
  **(run-time check):** the exact field.
- **Q9 (orbit model):** patched conics with spheres of influence. `crosslink-orbit` (Kepler per
  parent body) is the right model. M7 adds SOI transitions and KSA's exact constants and frames.
- **Q14 (do KSA's developers plan their own Discord / multiplayer?):** multiplayer, **yes, and
  it already exists** (next section).

## ⚠ KSA has its own multiplayer

The current build ships a working multiplayer framework.

**Transport and sessions**
- `Brutal.RakNet.dll`; namespace `KSA.Networking`.
- `Network.StartHost(ServeOptions, PlayerInfo)`, `Network.StartDedicatedServer(ServeOptions)`,
  `Network.JoinGame(ConnectOptions(host, port), PlayerInfo)`.
- `NetworkSettingsDefaults.HOST_IP`, `LISTEN_PORT`, `MAX_NUMBER_OF_REMOTE_PLAYERS` and
  `REPLICATION_PERIOD_MILLIS`.

**Authority and messages**
- Authority model: `Authority.HasAuthority`, `GameAuthorityId`, `OurClientId`.
- Messages:
  - `JoinGameRequestMessage(PlayerInfo, ClientId)`.
  - `JoinGameResponseMessage(ok, reason, UniverseData)`: the whole universe is sent on join.
  - `ReplicationMessage`, chat (`ChatRequestMessage`, `DisplayChatMessage`), `PlayersUpdateMessage`.
  - `Dispatch.ToAuthority`, `ToNonAuthority`, `ToAllPlayers` and `ToSpecific`.
- `TerminalCommands.RegisterCommands`, so there are probably in-game console commands.

**Changelog**
- Build 2026.11.25.5949 (2026-11-19): *"Added switching systems when joining a multiplayer game
  whose host is playing a different system."*
- Build 2026.8.19.5261 (2026-08): *"Replaced SimTime with UniverseTime, backed by 128-bit
  nanoseconds … facilitating future multiplayer physics updates."*

**What it looks like:** a host-authoritative model (one game is the authority) on RakNet, with
the universe sent in full on join and periodic replication. It is under active development.

**Why it matters for Crosslink**
- Official multiplayer will probably cover the basics (see each other, chat, join a host)
  natively, and it will keep improving with each game update.
- Crosslink's distinct value is what KSA's model doesn't do:
  - a **game-free dedicated server** that anyone can host;
  - **subspaces** (no player holds back another) and a persistent universe that keeps orbiting
    while players are offline;
  - **web mission control**, roles and accounts, and Discord integration.
- **Conflicts:** two networking stacks in one game could interfere (both replicating vehicles).
  Crosslink should check `Network.IsOnline` and refuse to run alongside KSA's own session.
- **A possible alternative:** build on KSA's networking instead, for example a mission-control
  companion that speaks KSA's protocol, or a server that impersonates a KSA host. That depends on
  undocumented internals that change with every update, so I **do not recommend it** without
  talking to the developers.

## Probe results (2026-12-07, build 2026.11.25.5949)

The probe (`tools/xl-probe`) ran for one session, starting in orbit around Earth with a
563 t "Rocket".

| Check | Result |
|---|---|
| **Vehicle state** | `GetPositionCci`/`GetVelocityCci` return `double3` (r ≈ 6.57e6 m, v ≈ 7.78 km/s, a sensible LEO). `GetBody2Cci` returns a unit quaternion. `TotalMass` and `PropellantMass` work. `Orbit` is a `KSA.Orbit+Elliptical` whose parent is a `KSA.AtmosphericBody`. |
| **Situation** | Values seen: `Freefall` (coasting) and `Maneuvering` (thrust). Landed was not tested. The controlled vehicle stays `HasPhysicsBubble = True` even while coasting and under warp, so **KSA has no separate on-rails mode for the active craft**. Crosslink will set `on_rails = (Situation == Freefall)`. |
| **Time** | `GetElapsedSeconds()` is exact (ns resolution). `UniverseTime.ToString()` only gives the type name. `Universe` has **no time field of its own**: time lives in the non-public `SimStep _nextSimStep / _lastSimStep`, so there's no simple setter. |
| **Speed / pause** | `SetSimulationSpeed(0.0, true)` pauses (`IsPaused = True`), `0.5` runs at half speed, and `1.0` resumes. This covers the proximity-sync **hold** (§6.4). |
| **Achieved speed** | `GetAchivedSpeedFraction()` is 1.0 at normal speed. When warping up it ramps from about 0.4 back to 1.0 within about 1 s of real time. The FPS stayed at 60 throughout. |
| **AutoWarpTo** | **Not tested:** `UniverseTime.FromNanoseconds(Int128)` can't be called with an integer from Rhai (`ArgumentException`), so the target was null and the warp ended at once. Needed for catch-up in M8. Fix in Oxidizer (box `Int128`), or find another way to build a `UniverseTime`. |
| **Spawning** | `Vehicle.CreateVehicleFromSaveGameData(system, vehicle.SerializeSave())`, after renaming `VehicleData.Id`, **created a second vehicle**. It is not in a physics bubble (`HasPhysicsBubble = False`). Creating it a second time with the same id fails: `error registering duplicate 'Astronomical' id`. **Craft ids must be unique in KSA**, so remote craft get ids like `xl-<craft_id>`. |
| **Teleport each frame** | Calls succeeded (no errors, 60 FPS), but **the ghost was visible and did not follow** the controlled craft (seen by the user in a second session). So `Teleport(orbit, (), ())` with an orbit from `CreateFromStateCci` either did nothing, or the probe's offset position was wrong (it edits a boxed `double3` copy). The ghost is outside the physics bubble, so **KSA moves it along its own orbit**. That is what we want for remote craft coasting in orbit: set the orbit only when the owner's state changes, not every frame. **Open for the M4 mod:** find the call that reliably replaces a non-controlled vehicle's orbit (`Teleport` with correct arguments, `Vehicle.CloneOrbit`, or setting `Orbit`), checked from Rust with clear errors. |
| **Contact** | The Δv seen right after the ghost was spawned was the player's own thrust, not contact with the ghost. |
| **Celestial bodies** | `CelestialSystem.Id = "Sol"`, `Count = 57`. `All` can't be indexed through `len()`/`[i]` (it reports -1), so bodies must be enumerated another way in the mod (M6). |
| **SOI_ALPHA** | 0.75. Its meaning is still unclear; M7 can infer the formula by calling `SphereOfInfluenceRadius` with known values. |
| **Docking hook** | The Harmony prefix on `DockingEvent.Apply` installs cleanly. **Not exercised:** no dock was attempted. |
| **KSA networking** | `HOST_IP 127.0.0.1`, `LISTEN_PORT 50000` (no clash with Crosslink's 50200–50202), `MAX_NUMBER_OF_REMOTE_PLAYERS 10`, `REPLICATION_PERIOD_MILLIS 50`, `CONNECT_TIMEOUT_MS 5000`, `IsOnline False`. Console commands (`TerminalCommands`): `Host(name, port, ?)`, `Serve(name, port, ?)`, `Join(host, port)`, `Stop()`, `Chat(text)`, `DebugInfo`. At start the game tried a **master server**, `ksa-master1.rocketwerkz.com:8082` (connection refused), so official multiplayer also has server-list infrastructure on the way. |

Still open after the probe: AutoWarpTo (needs `Int128`), how to replace a remote orbit, landed
situations, and docking. None of these block the minimal M4 mod (on-rails remote craft); they
matter in M8 and M12.

## Original plan for the probe

A small Rhai probe mod (no build step) would answer the run-time checks in one session. It would
log to `<documents>/oxidizer/crosslink-probe.log`:

1. `Situation` and on-rails/landed values while flying, coasting and landed.
2. The cost of `Vehicle.Teleport` every frame on a second, non-controlled vehicle, plus whether it
   joins the local physics bubble.
3. The behaviour of `AutoWarpTo`, `SetSimulationSpeed` and pausing, and the reported
   `GetAchivedSpeedFraction` under load.
4. The `VehicleData` byte size, and `UniverseData` system id.
5. The values of `NetworkSettingsDefaults` and the names of the `Networking` console commands.
6. Non-public member **names** (not code) on `KSA.Universe`, to find a time setter for
   proximity sync.
7. Whether a prefix on `DockingEvent.Apply` that returns `false` blocks a latch cleanly.

It needs you to start the game with the probe installed and follow a short script: launch,
coast, warp, and try a dock.

## First runs of the M4 mod

| Check | Result |
|---|---|
| **Replacing a remote orbit** | `Vehicle.Teleport(Orbit.CreateFromStateCci(parent, GetElapsedTime(), pos, vel, color), null, null)` **works** on a vehicle outside the physics bubble: one frame later it was 112 m from the target (about one frame of motion at 7.8 km/s). The probe's failure was its own position offset. |
| **Vehicle definition** | `ContentSerializerCache.Get(XmlHelper.AttributeOverrides, typeof(VehicleData), tag, null)` serializes `VehicleData` (~220 KB XML, ~13 KB gzip; the root element is named after `tag`). Read back, it needs two fixes before `CreateVehicleFromSaveGameData` accepts it: **`ParentBody`** is only an id (`<ParentBody Id="Earth"/>`), so copy the live one from our own `SerializeSave()`; and every unit view of `UniverseTime`/mass is written (`Nanos="…" Years="NaN" … Seconds="NaN"`), while reading builds the value from the unit attributes only (`Cannot construct a UniverseTime from NaN`). Rewrite them the way KSA's saves do: times as `Years="0" … Seconds="<Nanos/1e9>"`, masses as `Kg` only, and drop the Int128.MinValue "never" time. |
| **Errors** | Bridge errors (`[oxidizer] call …`) go to `Logs/ksamods-launch.log` in the instance folder. |
| **Spawning from XML (parked)** | Even with fixed units and all state copied from a live `VehicleData`, `CreateVehicleFromSaveGameData` throws `Cannot construct a UniverseTime from NaN` in `Vehicle.UpdateLifeSupportForecast` ← `UpdatePerFrameData` ← `DeserializeSave`. Probably the part tree: parts only name their templates (`InstanceOf`), and KSA resolves those in later load steps (`ResolveDataRefs`, `ResolveKeyRefs`, `OnDataLoad`) that a bare `XmlSerializer.Deserialize` skips. **Remote craft are shown as a stand-in copy of the local craft for now.** Route to try later: the vehicle-design path, `UncompressedVehicleSave.FromRootPart` → files → `FromDirectory` → `VehicleSaveData.LoadFrom`, then `Vehicle.CreateVehicle(system, body2Cce, bodyRates, parent, id, rootPart, orbit)`. |
| **Exceptions with stack traces** | The bridge logs only `e.Message`. `game::try_static` in the mod wraps a static call in an expression-tree try/catch (`Expression.TryCatch` + `Lambda(Type, …)` + `Invoke`) to get `e.ToString()`. Signature strings need `Object[]`, not `object[]` (the bridge maps only bare C# keywords). |

