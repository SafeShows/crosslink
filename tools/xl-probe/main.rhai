// Crosslink M4 probe. Answers the run-time checks in docs/OXIDIZER-NOTES.md.
// Everything is logged to the Oxidizer log and to %TEMP%\crosslink-probe.log.
// Use a throwaway save: the ghost and dock tests change the game state.

fn log(msg) {
    print(`[xl-probe] ${msg}`);
    try {
        let path = static_call("System.IO.Path", "GetTempPath").to_string() + "crosslink-probe.log";
        let now = static_get("System.DateTime", "Now").to_string();
        static_call("System.IO.File", "AppendAllText(string, string)", [path, `${now} ${msg}` + "\n"]);
    } catch (e) {
        print(`[xl-probe] cannot write log file: ${e}`);
    }
}

fn try_str(obj, member) {
    let r = "";
    try { r = obj.get(member).to_string(); } catch (e) { r = `<${e}>`; }
    r
}

fn try_call(obj, method) {
    let r = "";
    try { r = obj.invoke(method).to_string(); } catch (e) { r = `<${e}>`; }
    r
}

fn try_static(type_name, member) {
    let r = "";
    try { r = static_get(type_name, member).to_string(); } catch (e) { r = `<${e}>`; }
    r
}

fn is_set(x) {
    type_of(x) != "()"
}

fn vehicle() {
    static_get("KSA.Program, KSA", "ControlledVehicle")
}

fn elapsed() {
    static_call("KSA.Universe, KSA", "GetElapsedSeconds").float()
}

// 1 + 7: state of the controlled vehicle, time, system, bodies.
fn dump_state() {
    log("=== state");
    let u = "KSA.Universe, KSA";
    log(`elapsed s=${elapsed()} time=${static_call(u, "GetElapsedTime").to_string()}`);
    log(`sim speed=${static_get(u, "SimulationSpeed").to_string()} paused=${static_call(u, "IsPaused").to_string()} achieved=${static_call(u, "GetAchivedSpeedFraction").to_string()}`);
    let v = vehicle();
    if v.is_null() {
        log("no controlled vehicle");
    } else {
        log(`vehicle id=${try_str(v, "Id")} situation=${try_str(v, "Situation")} bubble=${try_str(v, "HasPhysicsBubble")} bubbleCount=${try_str(v, "BubbleVehicleCount")}`);
        log(`  posCci=${try_call(v, "GetPositionCci")} velCci=${try_call(v, "GetVelocityCci")}`);
        log(`  posCcf? body2Cci=${try_call(v, "GetBody2Cci")} mass=${try_str(v, "TotalMass")} prop=${try_str(v, "PropellantMass")}`);
        let o = v.get("Orbit");
        log(`  orbit=${o.to_string()} parent=${try_str(o, "Parent")} type=${try_str(o, "OrbitType")}`);
        try {
            let data = v.invoke("SerializeSave");
            log(`  SerializeSave -> ${data.to_string()} (type ${try_call(data, "GetType")})`);
        } catch (e) { log(`  SerializeSave failed: ${e}`); }
    }
    let sys = static_get(u, "CurrentSystem");
    log(`system id=${try_str(sys, "Id")} count=${try_str(sys, "Count")} home=${try_str(sys, "HomeBody")}`);
    let all = sys.get("All");
    let n = all.len();
    for i in 0..n {
        if i >= 12 { log(`  ... ${n - 12} more bodies`); break; }
        let b = all[i];
        log(`  body ${try_str(b, "Id")} mass=${try_str(b, "Mass")} r=${try_str(b, "MeanRadius")} tilt=${try_call(b, "GetAxialTilt")} rates=${try_call(b, "GetBodyRates")} parent=${try_str(b, "Parent")}`);
    }
    log(`SOI_ALPHA=${try_static("KSA.IOrbiter, KSA", "SOI_ALPHA")}`);
}

// 5: KSA's own networking.
fn dump_network() {
    log("=== networking");
    let d = "KSA.Networking.NetworkSettingsDefaults, KSA";
    for f in ["HOST_IP", "LISTEN_PORT", "MAX_NUMBER_OF_REMOTE_PLAYERS", "REPLICATION_PERIOD_MILLIS", "MESSAGE_PROCESSING_PERIOD_MILLIS", "CONNECT_TIMEOUT_MS"] {
        log(`${f}=${try_static(d, f)}`);
    }
    log(`IsOnline=${try_static("KSA.Networking.Network, KSA", "IsOnline")}`);
    dump_members("KSA.Networking.TerminalCommands, KSA");
}

// 6: member names (not code) of a type, including non-public ones.
fn dump_members(type_name) {
    log(`=== members of ${type_name}`);
    try {
        let t = static_call("System.Type", "GetType(string)", [type_name]);
        if t.is_null() { log("type not found"); return; }
        // BindingFlags: Instance 4 | Static 8 | Public 16 | NonPublic 32 | DeclaredOnly 2
        for kind in ["GetFields", "GetProperties", "GetMethods"] {
            let ms = t.invoke(`${kind}(BindingFlags)`, [62]);
            let names = [];
            for i in 0..ms.len() { names.push(ms[i].to_string()); }
            log(`${kind}: ${names}`);
        }
    } catch (e) { log(`reflection failed: ${e}`); }
}

// 4 + 2: a ghost copy of the controlled vehicle, teleported next to it every frame.
fn spawn_ghost() {
    let v = vehicle();
    if v.is_null() { log("ghost: no controlled vehicle"); return (); }
    let g = ();
    try {
        let data = v.invoke("SerializeSave");
        try { data.set("Id", "xl-probe-ghost"); } catch (e) { log(`ghost: cannot rename: ${e}`); }
        let sys = static_get("KSA.Universe, KSA", "CurrentSystem");
        g = static_call("KSA.Vehicle, KSA", "CreateVehicleFromSaveGameData", [sys, data]);
        log(`ghost: created ${try_str(g, "Id")} bubble=${try_str(g, "HasPhysicsBubble")}`);
    } catch (e) { log(`ghost: create failed: ${e}`); }
    g
}

fn teleport_ghost(g) {
    let v = vehicle();
    let o = v.get("Orbit");
    let parent = o.get("Parent");
    let t = static_call("KSA.Universe, KSA", "GetElapsedTime");
    let p = v.invoke("GetPositionCci");
    let vel = v.invoke("GetVelocityCci");
    // 50 m ahead along x: same orbit, slightly offset.
    let p2 = p;
    p2.set("X", p.get("X").float() + 50.0);
    let orbit = static_call("KSA.Orbit, KSA", "CreateFromStateCci", [parent, t, p2, vel, v.get("OrbitColor")]);
    g.invoke("Teleport", [orbit, (), ()]);
}

fn init() {
    log(`--- probe started (KSA running, Oxidizer Rhai)`);
    this.visible = true;
    this.ghost = ();
    this.ghost_on = false;
    this.block_dock = false;
    this.last_situation = "";
    this.frames = 0;
    this.dt_sum = 0.0;
    this.warp_target = ();
    this.next_sample = 0.0;
    if patch("KSA.DockingEvent, KSA", "Apply", "prefix", "on_dock") {
        log("dock hook installed");
    } else {
        log("dock hook FAILED");
    }
}

// 7: return false while blocking to skip the latch.
fn on_dock(ev, args) {
    let block = config_get("block_dock", false);
    log(`DockingEvent.Apply called, block=${block}`);
    !block
}

fn frame(t, dt) {
    this.frames += 1;
    this.dt_sum += dt;
    let v = vehicle();
    // 1: log every situation change, and a sample every 5 s.
    if !v.is_null() {
        let s = try_str(v, "Situation");
        let now = elapsed();
        if s != this.last_situation || now >= this.next_sample {
            log(`sample ut=${now} situation=${s} bubble=${try_str(v, "HasPhysicsBubble")} speed=${try_str(v, "OrbitalSpeed")} achieved=${static_call("KSA.Universe, KSA", "GetAchivedSpeedFraction").to_string()} fps=${if this.dt_sum > 0.0 { this.frames / this.dt_sum } else { 0.0 }}`);
            this.last_situation = s;
            this.next_sample = now + 5.0;
            this.frames = 0;
            this.dt_sum = 0.0;
        }
    }
    if this.ghost_on && is_set(this.ghost) {
        try { teleport_ghost(this.ghost); } catch (e) { log(`teleport failed: ${e}`); this.ghost_on = false; }
    }
    // 3: watch an AutoWarpTo until it stops.
    if is_set(this.warp_target) {
        let active = static_get("KSA.Universe, KSA", "IsAutoWarpActive").to_string();
        if active == "False" {
            log(`autowarp stopped at ut=${elapsed()} target=${this.warp_target} overshoot=${elapsed() - this.warp_target}`);
            this.warp_target = ();
        }
    }
}

fn menu() {
    if menu_item("Crosslink probe", this.visible) { this.visible = !this.visible; }
}

fn gui(dt) {
    if !this.visible { return; }
    if begin("Crosslink probe") {
        text("Log: %TEMP%\\crosslink-probe.log");
        if button("1. Dump state + bodies") { dump_state(); }
        if button("2. Dump KSA networking") { dump_network(); }
        if button("3. Member names: Universe") { dump_members("KSA.Universe, KSA"); }
        separator();
        if button("4. AutoWarpTo now + 600 s") {
            try {
                let target = elapsed() + 600.0;
                let ns = (target * 1000000000.0).to_int();
                let ut = static_call("KSA.UniverseTime, KSA", "FromNanoseconds", [ns]);
                static_call("KSA.Universe, KSA", "AutoWarpTo", [ut, 0.0, false]);
                this.warp_target = target;
                log(`autowarp from ${elapsed()} to ${target} (${ut.to_string()})`);
            } catch (e) { log(`autowarp failed: ${e}`); }
        }
        if button("5. Sim speed 0.5x") { static_call("KSA.Universe, KSA", "SetSimulationSpeed(double, bool)", [0.5, true]); log(`speed 0.5 -> paused=${static_call("KSA.Universe, KSA", "IsPaused").to_string()}`); }
        same_line();
        if button("0x") { static_call("KSA.Universe, KSA", "SetSimulationSpeed(double, bool)", [0.0, true]); log(`speed 0 -> paused=${static_call("KSA.Universe, KSA", "IsPaused").to_string()} speed=${static_get("KSA.Universe, KSA", "SimulationSpeed").to_string()}`); }
        same_line();
        if button("1x") { static_call("KSA.Universe, KSA", "SetSimulationSpeed(double, bool)", [1.0, true]); log("speed 1"); }
        separator();
        if button("6. Spawn ghost copy") { this.ghost = spawn_ghost(); }
        this.ghost_on = checkbox("Teleport ghost every frame", this.ghost_on);
        if is_set(this.ghost) { text(`ghost bubble=${try_str(this.ghost, "HasPhysicsBubble")} bubbleCount=${try_str(vehicle(), "BubbleVehicleCount")}`); }
        separator();
        let b = checkbox("7. Block docking latches", config_get("block_dock", false));
        config_set("block_dock", b);
    }
    end();
}
