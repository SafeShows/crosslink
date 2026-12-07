//! Orbit propagation, frames and SOI logic. No game, no I/O. WASM-capable.
//!
//! First pass (M3): two-body Keplerian motion around one body, elliptic and hyperbolic
//! (exactly parabolic orbits are not handled). Refined in M7 to match KSA's model
//! (PLAN §7.1) once the Oxidizer spike tells us what that is.

use crosslink_protocol::{OrbitElements, Vec3};
use std::f64::consts::TAU;

/// Two-body orbit around a body with gravitational parameter `mu` (m³/s²).
/// Positions and velocities are in the body-centred inertial frame.
#[derive(Debug, Clone, PartialEq)]
pub struct Orbit {
    pub mu: f64,
    pub el: OrbitElements,
}

const EPS: f64 = 1e-11;

impl Orbit {
    pub fn new(mu: f64, el: OrbitElements) -> Self {
        Self { mu, el }
    }

    /// Mean motion, rad/s.
    pub fn mean_motion(&self) -> f64 {
        (self.mu / self.el.semi_major_axis.abs().powi(3)).sqrt()
    }

    /// Orbital period in seconds; infinite for hyperbolic orbits.
    pub fn period(&self) -> f64 {
        if self.el.eccentricity < 1.0 {
            TAU / self.mean_motion()
        } else {
            f64::INFINITY
        }
    }

    /// Position and velocity at universe time `t`.
    pub fn state_at(&self, t: f64) -> (Vec3, Vec3) {
        let el = &self.el;
        let (a, e) = (el.semi_major_axis, el.eccentricity);
        let m = el.mean_anomaly_at_epoch + self.mean_motion() * (t - el.epoch);

        let (nu, r) = if e < 1.0 {
            let ea = solve_kepler_elliptic(m.rem_euclid(TAU), e);
            let nu = 2.0
                * ((1.0 + e).sqrt() * (ea / 2.0).sin()).atan2((1.0 - e).sqrt() * (ea / 2.0).cos());
            (nu, a * (1.0 - e * ea.cos()))
        } else {
            let h = solve_kepler_hyperbolic(m, e);
            let nu = 2.0
                * ((e + 1.0).sqrt() * (h / 2.0).sinh()).atan2((e - 1.0).sqrt() * (h / 2.0).cosh());
            (nu, a * (1.0 - e * h.cosh()))
        };
        let p = a * (1.0 - e * e);
        let vk = (self.mu / p).sqrt();
        let pos = [r * nu.cos(), r * nu.sin(), 0.0];
        let vel = [-vk * nu.sin(), vk * (e + nu.cos()), 0.0];
        let rot = |v: Vec3| rot_z(rot_x(rot_z(v, el.arg_periapsis), el.inclination), el.lan);
        (rot(pos), rot(vel))
    }

    /// Orbit through `pos`/`vel` at time `t`; `t` becomes the epoch.
    pub fn from_state(mu: f64, pos: Vec3, vel: Vec3, t: f64) -> Self {
        let r = norm(pos);
        let v2 = dot(vel, vel);
        let h = cross(pos, vel);
        let hn = norm(h);
        let h_hat = scale(h, 1.0 / hn);
        let e_vec = scale(
            sub(scale(pos, v2 - mu / r), scale(vel, dot(pos, vel))),
            1.0 / mu,
        );
        let e = norm(e_vec);
        let a = 1.0 / (2.0 / r - v2 / mu);
        let inclination = (h[2] / hn).clamp(-1.0, 1.0).acos();

        // Line of nodes; for equatorial orbits use the x axis.
        let node = cross([0.0, 0.0, 1.0], h);
        let (lan, node_hat) = if norm(node) > EPS * hn {
            (
                node[1].atan2(node[0]).rem_euclid(TAU),
                scale(node, 1.0 / norm(node)),
            )
        } else {
            (0.0, [1.0, 0.0, 0.0])
        };
        // Signed angle from `from` to `to` in the orbit plane, in the direction of motion.
        let angle = |from: Vec3, to: Vec3| dot(cross(from, to), h_hat).atan2(dot(from, to));
        let arg_lat = angle(node_hat, pos);
        let (arg_periapsis, nu) = if e > EPS {
            let w = angle(node_hat, e_vec);
            (w.rem_euclid(TAU), angle(e_vec, pos))
        } else {
            (0.0, arg_lat) // circular: measure from the node
        };

        let mean_anomaly = if e < 1.0 {
            let ea = 2.0
                * ((1.0 - e).sqrt() * (nu / 2.0).sin()).atan2((1.0 + e).sqrt() * (nu / 2.0).cos());
            (ea - e * ea.sin()).rem_euclid(TAU)
        } else {
            let h = 2.0 * (((e - 1.0) / (e + 1.0)).sqrt() * (nu / 2.0).tan()).atanh();
            e * h.sinh() - h
        };
        Self::new(
            mu,
            OrbitElements {
                semi_major_axis: a,
                eccentricity: e,
                inclination,
                lan,
                arg_periapsis,
                mean_anomaly_at_epoch: mean_anomaly,
                epoch: t,
            },
        )
    }
}

/// Converts an inertial state to the frame rotating with a body that spins about +z with
/// period `rotation_period` (s), at angle 0 at `t = 0`.
// ponytail: no axial tilt or rotation offset yet; KSA's frame conventions come from M4.
pub fn inertial_to_fixed(pos: Vec3, vel: Vec3, rotation_period: f64, t: f64) -> (Vec3, Vec3) {
    let w = TAU / rotation_period;
    let rel_vel = sub(vel, cross([0.0, 0.0, w], pos));
    (rot_z(pos, -w * t), rot_z(rel_vel, -w * t))
}

fn solve_kepler_elliptic(m: f64, e: f64) -> f64 {
    let mut ea = if e < 0.8 { m } else { std::f64::consts::PI };
    for _ in 0..50 {
        let d = (ea - e * ea.sin() - m) / (1.0 - e * ea.cos());
        ea -= d;
        if d.abs() < 1e-14 {
            break;
        }
    }
    ea
}

fn solve_kepler_hyperbolic(m: f64, e: f64) -> f64 {
    let mut h = (m / e).asinh();
    for _ in 0..50 {
        let d = (e * h.sinh() - h - m) / (e * h.cosh() - 1.0);
        h -= d;
        if d.abs() < 1e-14 {
            break;
        }
    }
    h
}

fn rot_z(v: Vec3, a: f64) -> Vec3 {
    let (s, c) = a.sin_cos();
    [c * v[0] - s * v[1], s * v[0] + c * v[1], v[2]]
}

fn rot_x(v: Vec3, a: f64) -> Vec3 {
    let (s, c) = a.sin_cos();
    [v[0], c * v[1] - s * v[2], s * v[1] + c * v[2]]
}

pub fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

pub fn norm(a: Vec3) -> f64 {
    dot(a, a).sqrt()
}

pub fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub fn scale(a: Vec3, k: f64) -> Vec3 {
    [a[0] * k, a[1] * k, a[2] * k]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    const MU_EARTH: f64 = 3.986004418e14;

    fn el(a: f64, e: f64, i: f64, lan: f64, w: f64, m0: f64) -> OrbitElements {
        OrbitElements {
            semi_major_axis: a,
            eccentricity: e,
            inclination: i,
            lan,
            arg_periapsis: w,
            mean_anomaly_at_epoch: m0,
            epoch: 0.0,
        }
    }

    fn close(a: Vec3, b: Vec3, tol: f64) -> bool {
        norm(sub(a, b)) <= tol * norm(b).max(1.0)
    }

    fn cases() -> Vec<OrbitElements> {
        vec![
            el(6.778e6, 0.0, 0.0, 0.0, 0.0, 0.3),     // circular equatorial
            el(6.778e6, 0.0, PI, 0.0, 0.0, 1.0),      // circular equatorial retrograde
            el(2.4e7, 0.7, 0.9, 1.2, 2.5, 4.0),       // eccentric inclined
            el(7.0e6, 0.01, PI / 2.0, 5.0, 0.4, 2.0), // polar
            el(4.2e7, 0.3, 0.0, 0.0, 1.0, 0.5),       // eccentric equatorial
            el(-1.0e7, 1.5, 0.5, 0.3, 0.8, 0.7),      // hyperbolic
            el(1.0e7, 0.97, 2.0, 3.0, 4.0, 6.0),      // highly eccentric retrograde
        ]
    }

    #[test]
    fn leo_period_matches_textbook() {
        // ISS-like orbit: ~92.6 min.
        let o = Orbit::new(MU_EARTH, el(6.778e6, 0.0, 0.0, 0.0, 0.0, 0.0));
        assert!(
            (o.period() / 60.0 - 92.56).abs() < 0.05,
            "{}",
            o.period() / 60.0
        );
        let (p, v) = o.state_at(0.0);
        assert!((norm(p) - 6.778e6).abs() < 1e-3);
        assert!((norm(v) - 7668.6).abs() < 0.5, "{}", norm(v));
    }

    #[test]
    fn closed_orbits_repeat_after_one_period() {
        for c in cases().into_iter().filter(|c| c.eccentricity < 1.0) {
            let o = Orbit::new(MU_EARTH, c);
            let (p0, v0) = o.state_at(123.0);
            let (p1, v1) = o.state_at(123.0 + o.period());
            assert!(close(p0, p1, 1e-9) && close(v0, v1, 1e-9), "{:?}", o.el);
        }
    }

    #[test]
    fn energy_and_angular_momentum_are_conserved() {
        for c in cases() {
            let o = Orbit::new(MU_EARTH, c);
            let inv = |t| {
                let (p, v) = o.state_at(t);
                (dot(v, v) / 2.0 - MU_EARTH / norm(p), cross(p, v))
            };
            let (e0, h0) = inv(0.0);
            for t in [10.0, 1000.0, 5.0e4] {
                let (e1, h1) = inv(t);
                assert!(((e1 - e0) / e0).abs() < 1e-9, "{:?} energy", o.el);
                assert!(close(h1, h0, 1e-9), "{:?} momentum", o.el);
            }
        }
    }

    #[test]
    fn state_to_elements_round_trip() {
        for c in cases() {
            let o = Orbit::new(MU_EARTH, c);
            for t in [0.0, 777.0, 3.0e4] {
                let (p, v) = o.state_at(t);
                let back = Orbit::from_state(MU_EARTH, p, v, t);
                for dt in [0.0, 500.0] {
                    let (p1, v1) = back.state_at(t + dt);
                    let (p2, v2) = o.state_at(t + dt);
                    assert!(
                        close(p1, p2, 1e-8) && close(v1, v2, 1e-8),
                        "{:?} at t={t} dt={dt}",
                        o.el
                    );
                }
            }
        }
    }

    #[test]
    fn fixed_frame_follows_the_surface() {
        // A point co-rotating with the body is at rest in the fixed frame.
        let day = 86164.0;
        let w = TAU / day;
        let t = 1234.0;
        let pos = rot_z([6.371e6, 0.0, 0.0], w * t);
        let vel = cross([0.0, 0.0, w], pos);
        let (pf, vf) = inertial_to_fixed(pos, vel, day, t);
        assert!(close(pf, [6.371e6, 0.0, 0.0], 1e-12));
        assert!(norm(vf) < 1e-9);
    }
}
