//! Everything that touches KSA, through Oxidizer's by-name reflection (docs/OXIDIZER-NOTES.md).
//! Game thread only. The bridge logs failed calls and returns null, so callers check for null.

use anyhow::{Context, Result, bail};
use oxidizer_api::Obj;
use std::path::PathBuf;

const PROGRAM: &str = "KSA.Program, KSA";
const UNIVERSE: &str = "KSA.Universe, KSA";

/// KSA's own multiplayer is running (Crosslink refuses to run next to it).
pub fn ksa_online() -> bool {
    Obj::static_get("KSA.Networking.Network, KSA", "IsOnline").f64() == Some(1.0)
}

pub fn controlled() -> Option<Obj> {
    Some(Obj::static_get(PROGRAM, "ControlledVehicle")).filter(|v| !v.is_null())
}

pub fn ut() -> f64 {
    Obj::static_call(UNIVERSE, "GetElapsedSeconds", &[])
        .f64()
        .unwrap_or(0.0)
}

/// Local sim rate, 0 while paused.
pub fn sim_rate() -> f32 {
    if Obj::static_call(UNIVERSE, "IsPaused", &[]).f64() == Some(1.0) {
        return 0.0;
    }
    Obj::static_get(UNIVERSE, "SimulationSpeed")
        .f64()
        .unwrap_or(1.0) as f32
}

/// KSA's build id (module version id of KSA.dll).
pub fn ksa_build() -> String {
    oxidizer_api::read_string(|b, c| (oxidizer_api::api().ksa_version)(b, c))
}

fn vec3(o: &Obj) -> [f64; 3] {
    ["X", "Y", "Z"].map(|c| o.get(c).f64().unwrap_or(0.0))
}

/// What the mod sends about the controlled vehicle.
pub struct Sample {
    pub ksa_id: String,
    pub situation: String,
    /// `Astronomical.LookupIndex` of the parent body; same on every client with the same build
    /// and mods. ponytail: stands in for server-assigned `BodyId`s until the SystemSnapshot (M6).
    pub body: u32,
    pub pos: [f64; 3],
    pub vel: [f64; 3],
    pub attitude: [f32; 4],
}

impl Sample {
    /// Engines off: KSA keeps the controlled craft in a physics bubble even then, so
    /// "on rails" for Crosslink means coasting (`Situation == Freefall`).
    pub fn coasting(&self) -> bool {
        self.situation == "Freefall"
    }

    pub fn landed(&self) -> bool {
        self.situation.contains("Land") || self.situation.contains("Splash")
    }
}

pub fn sample(v: &Obj) -> Sample {
    let q = v.call("GetBody2Cci", &[]);
    Sample {
        ksa_id: v.get("Id").to_string(),
        situation: v.get("Situation").to_string(),
        body: v
            .get("Orbit")
            .get("Parent")
            .get("LookupIndex")
            .i64()
            .unwrap_or(-1) as u32,
        pos: vec3(&v.call("GetPositionCci", &[])),
        vel: vec3(&v.call("GetVelocityCci", &[])),
        attitude: ["X", "Y", "Z", "W"].map(|c| q.get(c).f64().unwrap_or(0.0) as f32),
    }
}

fn temp_file(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("crosslink-{}-{name}.xml", std::process::id()))
}

/// KSA's own XmlSerializer for `VehicleData` (the type its saves use).
fn serializer(data: &Obj) -> Result<Obj> {
    let ser = Obj::static_call(
        "ContentSerializerCache",
        "Get",
        &[
            &Obj::static_get("XmlHelper", "AttributeOverrides"),
            &data.call("GetType", &[]),
            &"crosslink".into(),
            &Obj::NULL,
        ],
    );
    if ser.is_null() {
        bail!("no XmlSerializer for VehicleData (see the Oxidizer log)");
    }
    Ok(ser)
}

/// The vehicle as `VehicleData` XML, the same as in a save.
pub fn vehicle_xml(v: &Obj) -> Result<Vec<u8>> {
    let data = v.call("SerializeSave", &[]);
    if data.is_null() {
        bail!("SerializeSave returned null");
    }
    let ser = serializer(&data)?;
    let path = temp_file("out");
    let fs = Obj::static_call("System.IO.File", "Create(string)", &[&path_obj(&path)]);
    if fs.is_null() {
        bail!("cannot create {}", path.display());
    }
    ser.call("Serialize", &[&fs, &data]);
    fs.call("Dispose", &[]);
    let xml = std::fs::read(&path).with_context(|| format!("reading {}", path.display()));
    let _ = std::fs::remove_file(&path);
    let xml = xml?;
    if xml.is_empty() {
        bail!("XmlSerializer wrote nothing (see the Oxidizer log)");
    }
    Ok(crate::fix_unit_attrs(&xml))
}

fn path_obj(p: &std::path::Path) -> Obj {
    p.to_string_lossy().as_ref().into()
}

fn vehicle_data_from_xml(xml: &[u8], template: &Obj) -> Result<Obj> {
    let ser = serializer(template)?;
    let path = temp_file("in");
    std::fs::write(&path, crate::fix_unit_attrs(xml))?;
    let fs = Obj::static_call("System.IO.File", "OpenRead", &[&path_obj(&path)]);
    let data = if fs.is_null() {
        Obj::NULL
    } else {
        let d = ser.call("Deserialize", &[&fs]);
        fs.call("Dispose", &[]);
        d
    };
    let _ = std::fs::remove_file(&path);
    if data.is_null() {
        bail!("cannot read the vehicle XML (see the Oxidizer log)");
    }
    Ok(data)
}

/// Spawns a vehicle with id `id` from `xml`. When the XML can't be used (or is empty), spawns
/// a copy of the local controlled vehicle as a stand-in so the remote craft is still visible.
/// Returns the vehicle and whether it is a stand-in.
pub fn spawn(id: &str, xml: &[u8]) -> Result<(Obj, bool)> {
    let own = controlled().context("no controlled vehicle (not in flight)")?;
    if !xml.is_empty() {
        match vehicle_data_from_xml(xml, &own.call("SerializeSave", &[]))
            .and_then(|d| create(id, &d, &own))
        {
            Ok(v) => return Ok((v, false)),
            Err(e) => oxidizer_api::log(&format!("[crosslink] {id}: {e:#}; spawning a stand-in")),
        }
    }
    Ok((create(id, &own.call("SerializeSave", &[]), &own)?, true))
}

fn create(id: &str, data: &Obj, own: &Obj) -> Result<Obj> {
    data.set("Id", &id.into());
    // Read back from XML, the state is incomplete: the parent body is only a name (KSA resolves
    // it while loading a save, which we skip) and some time comes out NaN. Take all the
    // non-structural state from our own live craft; the parts stay as sent, and the real orbit
    // is set right after spawning.
    let live = own.call("SerializeSave", &[]);
    for member in [
        "ParentBody",
        "AnalyticState",
        "KinematicState",
        "KinematicMeasurements",
        "FlightComputerData",
        "OrbitCameraViewData",
        "LaunchGameTime",
        "ArrivedAt",
    ] {
        let v = live.get(member);
        if !v.is_null() {
            data.set(member, &v);
        }
    }
    let sys = Obj::static_get(UNIVERSE, "CurrentSystem");
    let v = try_static(
        "KSA.Vehicle, KSA",
        "CreateVehicleFromSaveGameData",
        &[&sys, data],
    )
    .map_err(|trace| {
        oxidizer_api::log(&format!(
            "[crosslink] CreateVehicleFromSaveGameData threw: {trace}"
        ));
        anyhow::anyhow!("{}", trace.lines().next().unwrap_or("").trim())
    })?;
    if v.is_null() {
        bail!("CreateVehicleFromSaveGameData returned null");
    }
    Ok(v)
}

fn type_of(name: &str) -> Obj {
    Obj::static_call("System.Type", "GetType(string)", &[&name.into()])
}

/// A .NET array of `elem` holding `items`.
fn array(elem: &Obj, items: &[&Obj]) -> Obj {
    let a = Obj::static_call(
        "System.Array",
        "CreateInstance(Type, int)",
        &[elem, &Obj::from(items.len() as i64)],
    );
    for (i, item) in items.iter().enumerate() {
        a.call("SetValue(object, int)", &[item, &Obj::from(i as i64)]);
    }
    a
}

/// Calls static `ty.method(args)` inside a .NET try/catch, built as an expression tree, so a
/// failure gives the full exception with its stack trace (Oxidizer's bridge logs only the
/// message). Ok = the return value, Err = `Exception.ToString()`.
fn try_static(ty: &str, method: &str, args: &[&Obj]) -> Result<Obj, String> {
    const EXPR: &str = "System.Linq.Expressions.Expression, System.Linq.Expressions";
    let expr_t = type_of(EXPR);
    let object_t = type_of("System.Object");
    let exception_t = type_of("System.Exception");
    let mi = type_of(ty).call("GetMethod(string)", &[&method.into()]);
    if mi.is_null() {
        return Err(format!("no method {ty}.{method}"));
    }
    let params = mi.call("GetParameters", &[]);
    let consts: Vec<Obj> = args
        .iter()
        .enumerate()
        .map(|(i, a)| {
            let pt = params.index(i).get("ParameterType");
            Obj::static_call(EXPR, "Constant(object, Type)", &[a, &pt])
        })
        .collect();
    let call = Obj::static_call(
        EXPR,
        "Call(MethodInfo, Expression[])",
        &[&mi, &array(&expr_t, &consts.iter().collect::<Vec<_>>())],
    );
    let body = Obj::static_call(EXPR, "Convert(Expression, Type)", &[&call, &object_t]);
    let e = Obj::static_call(
        EXPR,
        "Parameter(Type, string)",
        &[&exception_t, &"e".into()],
    );
    let to_string = exception_t.call("GetMethod(string)", &[&"ToString".into()]);
    let text = Obj::static_call(
        EXPR,
        "Call(Expression, MethodInfo, Expression[])",
        &[&e, &to_string, &array(&expr_t, &[])],
    );
    let wrapped = Obj::static_call(
        EXPR,
        "Constant(object, Type)",
        &[&"crosslink-error".into(), &type_of("System.String")],
    );
    // catch (Exception e) { return new object[] { "crosslink-error", e.ToString() }; }
    let pair = Obj::static_call(
        EXPR,
        "NewArrayInit(Type, Expression[])",
        &[&object_t, &array(&expr_t, &[&wrapped, &text])],
    );
    let handler = Obj::static_call(
        EXPR,
        "Catch(ParameterExpression, Expression)",
        &[
            &e,
            &Obj::static_call(EXPR, "Convert(Expression, Type)", &[&pair, &object_t]),
        ],
    );
    let catch_t = type_of("System.Linq.Expressions.CatchBlock, System.Linq.Expressions");
    let guarded = Obj::static_call(
        EXPR,
        "TryCatch(Expression, CatchBlock[])",
        &[&body, &array(&catch_t, &[&handler])],
    );
    let param_t = type_of("System.Linq.Expressions.ParameterExpression, System.Linq.Expressions");
    // The overload with the delegate type as a `Type`: the others match the generic
    // `Lambda<TDelegate>` first, which reflection can't call.
    let lambda = Obj::static_call(
        EXPR,
        "Lambda(Type, Expression, ParameterExpression[])",
        &[
            &type_of("System.Func`1[System.Object]"),
            &guarded,
            &array(&param_t, &[]),
        ],
    );
    let compiled = lambda.call("Compile", &[]);
    if compiled.is_null() {
        return Err("could not build the try/catch wrapper (see the Oxidizer log)".into());
    }
    let r = compiled.call("DynamicInvoke(object[])", &[&Obj::NULL]);
    // An object[] whose first item is our marker is the caught exception.
    if r.len() == Some(2) && r.index(0).to_string() == "crosslink-error" {
        return Err(r.index(1).to_string());
    }
    Ok(r)
}

pub fn destroy(v: &Obj) {
    Obj::static_call(
        UNIVERSE,
        "DestroyVehicle",
        &[v, &Obj::from(0i64), &Obj::from(0i64)],
    );
}

/// How a remote vehicle's orbit is replaced. Which one works is checked at run time (`OrbitCheck`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OrbitSet {
    Teleport,
    SetProperty,
}

fn body(index: u32) -> Option<Obj> {
    if let Some(v) = controlled() {
        let parent = v.get("Orbit").get("Parent");
        if parent.get("LookupIndex").i64() == Some(index as i64) {
            return Some(parent);
        }
    }
    let sys = Obj::static_get(UNIVERSE, "CurrentSystem");
    Some(sys.call("Get(int)", &[&Obj::from(index as i64)])).filter(|b| !b.is_null())
}

/// Puts `v` on the orbit through `pos`/`vel` (CCI of `body`) now.
pub fn set_orbit(
    v: &Obj,
    how: OrbitSet,
    body_index: u32,
    pos: [f64; 3],
    vel: [f64; 3],
) -> Result<()> {
    let parent = body(body_index).with_context(|| format!("unknown body {body_index}"))?;
    // double3 has no constructor we can call: take a boxed one and overwrite its fields.
    let (p, w) = (v.call("GetPositionCci", &[]), v.call("GetVelocityCci", &[]));
    for (o, x) in [(&p, pos), (&w, vel)] {
        for (c, x) in ["X", "Y", "Z"].iter().zip(x) {
            o.set(c, &x.into());
        }
    }
    let t = Obj::static_call(UNIVERSE, "GetElapsedTime", &[]);
    let orbit = Obj::static_call(
        "KSA.Orbit, KSA",
        "CreateFromStateCci",
        &[&parent, &t, &p, &w, &v.get("OrbitColor")],
    );
    if orbit.is_null() {
        bail!("Orbit.CreateFromStateCci failed");
    }
    match how {
        OrbitSet::Teleport => {
            v.call("Teleport", &[&orbit, &Obj::NULL, &Obj::NULL]);
        }
        OrbitSet::SetProperty => {
            if !v.set("Orbit", &orbit) {
                bail!("cannot set Vehicle.Orbit");
            }
        }
    }
    Ok(())
}

pub fn position(v: &Obj) -> [f64; 3] {
    vec3(&v.call("GetPositionCci", &[]))
}
