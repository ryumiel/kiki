//! Baseline-relative fixed-index heading under a declared orthographic view.
//! Renderer witnesses establish rotation order for the fingerprinted model.
use serde::Deserialize;
use std::sync::OnceLock;
const DATA: &str = include_str!("compass_geometry.json");

type Vector = [f64; 3];
type Quaternion = [f64; 4];
#[derive(Deserialize)]
struct Key<const N: usize> {
    argument_value: f64,
    #[serde(bound(deserialize = "[f64; N]: Deserialize<'de>"))]
    value: [f64; N],
}
#[derive(Deserialize)]
struct Geometry {
    vertices_xyz_uv: Vec<[f64; 5]>,
    triangles: Vec<[usize; 3]>,
    scale: Vector,
    position: Vector,
    static_quaternion: Quaternion,
    heading_keys: Vec<Key<4>>,
    tilt_keys: Vec<Key<4>>,
    roll_keys: Vec<Key<4>>,
    index_endpoints: [Vector; 2],
    paint_ticks: Vec<[f64; 2]>,
    seam: [f64; 2],
}
fn geometry() -> &'static Geometry {
    static GEOMETRY: OnceLock<Geometry> = OnceLock::new();
    GEOMETRY.get_or_init(|| serde_json::from_str(DATA).expect("embedded compass geometry"))
}

fn interval<const N: usize>(keys: &[Key<N>], value: f64) -> Option<(&Key<N>, &Key<N>, f64)> {
    keys.windows(2)
        .find(|pair| pair[0].argument_value <= value && value <= pair[1].argument_value)
        .map(|pair| {
            (
                &pair[0],
                &pair[1],
                (value - pair[0].argument_value)
                    / (pair[1].argument_value - pair[0].argument_value),
            )
        })
}

fn quaternion(keys: &[Key<4>], value: f64) -> Option<Quaternion> {
    let (a, b, t) = interval(keys, value)?;
    let mut end = b.value;
    let mut dot: f64 = a.value.iter().zip(end).map(|(x, y)| x * y).sum();
    if dot < 0.0 {
        end = end.map(|v| -v);
        dot = -dot;
    }
    let mut q = if dot > 0.9995 {
        std::array::from_fn(|i| (1.0 - t) * a.value[i] + t * end[i])
    } else {
        let theta = dot.clamp(-1.0, 1.0).acos();
        std::array::from_fn(|i| {
            (((1.0 - t) * theta).sin() * a.value[i] + (t * theta).sin() * end[i]) / theta.sin()
        })
    };
    let norm = q.iter().map(|v| v * v).sum::<f64>().sqrt();
    if !norm.is_finite() || norm <= f64::EPSILON {
        return None;
    }
    q.iter_mut().for_each(|v| *v /= norm);
    Some(q)
}

fn rotate([x, y, z, w]: Quaternion, v: Vector) -> Vector {
    [
        (1.0 - 2.0 * y * y - 2.0 * z * z) * v[0]
            + (2.0 * x * y - 2.0 * w * z) * v[1]
            + (2.0 * x * z + 2.0 * w * y) * v[2],
        (2.0 * x * y + 2.0 * w * z) * v[0]
            + (1.0 - 2.0 * x * x - 2.0 * z * z) * v[1]
            + (2.0 * y * z - 2.0 * w * x) * v[2],
        (2.0 * x * z - 2.0 * w * y) * v[0]
            + (2.0 * y * z + 2.0 * w * x) * v[1]
            + (1.0 - 2.0 * x * x - 2.0 * y * y) * v[2],
    ]
}

// Barycentrics for a point in an arbitrary two-coordinate triangle.
fn weights(c: [[f64; 2]; 3], p: [f64; 2]) -> Option<Vector> {
    let [a, b, c] = c;
    let d = (b[1] - c[1]) * (a[0] - c[0]) + (c[0] - b[0]) * (a[1] - c[1]);
    if d.abs() < 1e-12 {
        return None;
    }
    let wa = ((b[1] - c[1]) * (p[0] - c[0]) + (c[0] - b[0]) * (p[1] - c[1])) / d;
    let wb = ((c[1] - a[1]) * (p[0] - c[0]) + (a[0] - c[0]) * (p[1] - c[1])) / d;
    let w = [wa, wb, 1.0 - wa - wb];
    w.iter().all(|v| *v >= -1e-7).then_some(w)
}
fn blend(w: Vector, v: [f64; 3]) -> f64 {
    w.into_iter().zip(v).map(|(a, b)| a * b).sum()
}
impl Geometry {
    fn front_depth(&self, posed: &[Vector], point: Vector) -> f64 {
        self.triangles
            .iter()
            .filter_map(|face| {
                let corners = face.map(|i| posed[i]);
                weights(corners.map(|v| [v[0], v[1]]), [point[0], point[1]])
                    .map(|w| blend(w, corners.map(|v| v[2])))
            })
            .fold(f64::INFINITY, f64::min)
    }

    fn paint(&self, heading: f64, tilt: f64, roll: f64) -> Result<f64, &'static str> {
        let yaw = quaternion(&self.heading_keys, heading)
            .ok_or("Unsupported compass heading geometry")?;
        let tip = quaternion(&self.tilt_keys, tilt).ok_or("Unsupported compass tilt geometry")?;
        let bank = quaternion(&self.roll_keys, roll).ok_or("Unsupported compass roll geometry")?;
        let posed: Vec<Vector> = self
            .vertices_xyz_uv
            .iter()
            .map(|v| {
                let scaled = std::array::from_fn(|i| v[i] * self.scale[i]);
                let rotated = rotate(self.static_quaternion, rotate(yaw, rotate(tip, scaled)));
                rotate(bank, std::array::from_fn(|i| rotated[i] + self.position[i]))
            })
            .collect();
        let [bottom, top] = self.index_endpoints;
        let slope = (top[0] - bottom[0]) / (top[1] - bottom[1]);
        let intercept = bottom[0] - slope * bottom[1];
        let mut hits: Vec<(Vector, f64)> = Vec::new();
        for &face in &self.triangles {
            let c = face.map(|i| posed[i]);
            let uv = face.map(|i| [self.vertices_xyz_uv[i][3], self.vertices_xyz_uv[i][4]]);
            let Some(w) = weights(
                std::array::from_fn(|i| [c[i][0] - slope * c[i][1], uv[i][1]]),
                [intercept, 145.0 / 256.0],
            ) else {
                continue;
            };
            let point: Vector = std::array::from_fn(|i| blend(w, c.map(|v| v[i])));
            if point[1] < bottom[1] - 1e-7 || point[1] > top[1] + 1e-7 {
                continue;
            }
            let line_depth =
                bottom[2] + (point[1] - bottom[1]) / (top[1] - bottom[1]) * (top[2] - bottom[2]);
            if point[2] < line_depth - 1e-6 {
                continue;
            }
            let nearest = self.front_depth(&posed, point);
            if (point[2] - nearest).abs() > 1e-6 {
                continue;
            }
            let x = 1024.0 * blend(w, uv.map(|v| v[0]));
            if x < self.seam[0] - 1e-6 || x > self.seam[1] + 1e-6 {
                continue;
            }
            let first = self.paint_ticks[0][0];
            let last = self.paint_ticks.last().unwrap()[0];
            let degrees = if x < first {
                0.0
            } else if x > last {
                5.0 * (self.seam[1] - x) / (self.seam[1] - last)
            } else {
                super::interpolate(&self.paint_ticks, x)
                    .ok_or("Compass paint outside registered ticks")?
            };
            if !hits.iter().any(|(old, _)| {
                old.iter()
                    .zip(point)
                    .map(|(a, b)| (a - b).powi(2))
                    .sum::<f64>()
                    < 1e-12
            }) {
                hits.push((point, degrees));
            }
        }
        match hits.as_slice() {
            [(_, degrees)] => Ok(degrees.rem_euclid(360.0)),
            [] => Err("Compass reference row has no visible intersection with the fixed index"),
            _ => {
                Err("Compass reference row has multiple visible intersections with the fixed index")
            }
        }
    }
}
pub(super) fn heading(phase: f64, tilt: f64, roll: f64) -> Result<f64, &'static str> {
    let geometry = geometry();
    let posed = geometry.paint(phase, tilt, roll)?;
    // Hold roll fixed so the correction tends to zero at neutral tilt.
    // Comparing against zero roll would jump at the neutral fallback boundary.
    let neutral = geometry.paint(phase, 0.0, roll)?;
    let correction = (posed - neutral + 180.0).rem_euclid(360.0) - 180.0;
    Ok((360.0 * phase + correction).rem_euclid(360.0))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn embedded_geometry_matches_profile_and_source_pins() {
        let data: serde_json::Value = serde_json::from_str(DATA).unwrap();
        let profile: serde_json::Value = serde_json::from_str(super::super::PROFILE).unwrap();
        let evidence: serde_json::Value = serde_json::from_str(super::super::EVIDENCE).unwrap();
        assert_eq!(
            data["source"]["model_sha256"],
            profile["sources"]["indication_asset_0"]["sha256"]
        );
        assert_eq!(
            data["source"]["texture_sha256"],
            profile["sources"]["indication_compass_asset"]["sha256"]
        );
        assert_eq!(
            evidence["channels"]["PLT_COMPBALL_HORIZONTAL"]["geometry_evidence"]
                ["normalized_fnv1a64"]
                .as_u64(),
            Some(super::super::normalized_fingerprint(DATA))
        );
    }
    #[test]
    fn rendered_order_and_independent_python_geometry_witnesses() {
        let g = geometry();
        for (h, t, r, expected) in [
            (0.375, 0.0, 0.0, 137.6337704368206),
            (0.375, 0.25, 0.0, 141.73216791892585),
            (0.125, 1.0, 0.0, 42.91927332489664),
            (0.125, 0.5, 0.0, 49.71931621523311),
        ] {
            assert!((g.paint(h, t, r).unwrap() - expected).abs() < 1e-6);
        }
        assert!((heading(0.375, 0.25, 0.0).unwrap() - 139.09839748210525).abs() < 1e-6);
    }
    #[test]
    fn tilt_correction_is_continuous_at_neutral_with_nonzero_roll() {
        for roll in [-0.5, 0.25, 0.5] {
            let base = 135.0;
            assert!((heading(0.375, 0.0, roll).unwrap() - base).abs() < 1e-8);
            for tilt in [-3.0 / 65535.0, 3.0 / 65535.0] {
                assert!((heading(0.375, tilt, roll).unwrap() - base).abs() < 0.01);
            }
        }
    }
    #[test]
    fn hidden_reference_row_is_not_a_backside_reading() {
        assert!(geometry().paint(0.0, -1.0, -1.0).is_err());
        assert!(heading(0.0, -1.0, -1.0).is_err());
    }
    #[test]
    fn neutral_baseline_and_embedded_geometry_are_well_formed() {
        let g = geometry();
        assert!(g.vertices_xyz_uv.iter().flatten().all(|v| v.is_finite()));
        assert!(g
            .triangles
            .iter()
            .flatten()
            .all(|i| *i < g.vertices_xyz_uv.len()));
        for h in [0.0, 0.125, 0.25, 0.375, 0.5, 0.625, 0.75, 0.875, 1.0] {
            assert!((heading(h, 0.0, 0.0).unwrap() - (360.0 * h).rem_euclid(360.0)).abs() < 1e-8);
        }
    }
}
