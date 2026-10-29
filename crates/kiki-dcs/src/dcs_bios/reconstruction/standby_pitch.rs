//! Relative standby symbol-trim displacement under an explicit orthographic view.
//! The established base pitch is preserved; this is not a full perspective inverse.

use serde::Deserialize;
use std::sync::OnceLock;

const DATA: &str = include_str!("standby_pitch_geometry.json");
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
    sphere_scale: Vector,
    sphere_position: Vector,
    sphere_static_quaternion_xyzw: Quaternion,
    pitch_rotation_keys: Vec<Key<4>>,
    roll_rotation_keys: Vec<Key<4>>,
    symbol_frame_position_keys: Vec<Key<3>>,
    paint_rows_y_px_degrees: Vec<[f64; 2]>,
    texture_dimensions: [f64; 2],
    registered_pitch_strip_x_px: [f64; 2],
}

fn geometry() -> Result<&'static Geometry, &'static str> {
    static GEOMETRY: OnceLock<Result<Geometry, &'static str>> = OnceLock::new();
    GEOMETRY
        .get_or_init(|| {
            let geometry: Geometry =
                serde_json::from_str(DATA).map_err(|_| "Invalid embedded standby geometry")?;
            geometry.validate()?;
            Ok(geometry)
        })
        .as_ref()
        .map_err(|reason| *reason)
}

fn valid_keys<const N: usize>(keys: &[Key<N>]) -> bool {
    keys.len() >= 2
        && keys.first().unwrap().argument_value == -1.0
        && keys.last().unwrap().argument_value == 1.0
        && keys
            .iter()
            .all(|key| key.argument_value.is_finite() && key.value.iter().all(|v| v.is_finite()))
        && keys
            .windows(2)
            .all(|pair| pair[0].argument_value < pair[1].argument_value)
}

impl Geometry {
    fn validate(&self) -> Result<(), &'static str> {
        if self.vertices_xyz_uv.is_empty()
            || self.triangles.is_empty()
            || self
                .vertices_xyz_uv
                .iter()
                .flatten()
                .any(|v| !v.is_finite())
            || self
                .triangles
                .iter()
                .flatten()
                .any(|&i| i >= self.vertices_xyz_uv.len())
            || !valid_keys(&self.pitch_rotation_keys)
            || !valid_keys(&self.roll_rotation_keys)
            || !valid_keys(&self.symbol_frame_position_keys)
            || self
                .sphere_scale
                .iter()
                .any(|v| !v.is_finite() || *v <= 0.0)
            || self
                .sphere_position
                .iter()
                .chain(self.sphere_static_quaternion_xyzw.iter())
                .any(|v| !v.is_finite())
            || self
                .texture_dimensions
                .iter()
                .any(|v| !v.is_finite() || *v <= 0.0)
            || self
                .registered_pitch_strip_x_px
                .iter()
                .any(|v| !v.is_finite())
            || self.registered_pitch_strip_x_px[0] >= self.registered_pitch_strip_x_px[1]
            || self.paint_rows_y_px_degrees.len() < 2
            || self
                .paint_rows_y_px_degrees
                .iter()
                .flatten()
                .any(|v| !v.is_finite())
            || self
                .paint_rows_y_px_degrees
                .windows(2)
                .any(|p| p[0][0] >= p[1][0])
        {
            return Err("Invalid embedded standby geometry domain");
        }
        Ok(())
    }

    fn paint_reading(&self, posed: &[Vector], point: Vector) -> Option<f64> {
        // Camera is at negative infinity on the frame x axis. The symbol is
        // a line datum, not the camera origin; choose the frontmost surface.
        let mut nearest: Option<(f64, [f64; 2])> = None;
        for &[ia, ib, ic] in &self.triangles {
            let (a, b, c) = (posed[ia], posed[ib], posed[ic]);
            let determinant = (b[1] - c[1]) * (a[2] - c[2]) + (c[2] - b[2]) * (a[1] - c[1]);
            if determinant.abs() < 1e-12 {
                continue;
            }
            let wa = ((b[1] - c[1]) * (point[2] - c[2]) + (c[2] - b[2]) * (point[1] - c[1]))
                / determinant;
            let wb = ((c[1] - a[1]) * (point[2] - c[2]) + (a[2] - c[2]) * (point[1] - c[1]))
                / determinant;
            let weights = [wa, wb, 1.0 - wa - wb];
            if weights.iter().any(|&w| w < -1e-7) {
                continue;
            }
            let depth = weights[0] * a[0] + weights[1] * b[0] + weights[2] * c[0];
            if nearest.as_ref().is_some_and(|(old, _)| depth >= *old) {
                continue;
            }
            let mut uv = [0.0; 2];
            for (index, weight) in [ia, ib, ic].into_iter().zip(weights) {
                for (dimension, value) in uv.iter_mut().enumerate() {
                    *value += weight * self.vertices_xyz_uv[index][dimension + 3];
                }
            }
            nearest = Some((depth, uv));
        }
        let (_, uv) = nearest?;
        let x = uv[0] * self.texture_dimensions[0];
        let y = uv[1] * self.texture_dimensions[1];
        if x < self.registered_pitch_strip_x_px[0] || x > self.registered_pitch_strip_x_px[1] {
            return None;
        }
        super::interpolate(&self.paint_rows_y_px_degrees, y)
    }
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

fn position(keys: &[Key<3>], value: f64) -> Option<Vector> {
    let (a, b, t) = interval(keys, value)?;
    Some(std::array::from_fn(|i| {
        (1.0 - t) * a.value[i] + t * b.value[i]
    }))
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

fn signed(raw: u64) -> Result<f64, &'static str> {
    if raw > 65535 {
        return Err("Standby geometry input outside its 16-bit domain");
    }
    Ok(2.0 * raw as f64 / 65535.0 - 1.0)
}

pub(super) fn compensated_pitch(
    pitch_raw: u64,
    roll_raw: u64,
    trim_raw: u64,
) -> Result<f64, &'static str> {
    let (pitch, roll, trim) = (signed(pitch_raw)?, signed(roll_raw)?, signed(trim_raw)?);
    if matches!(trim_raw, 32767 | 32768) {
        return Ok(70.0 * pitch);
    }
    correction(pitch, roll, trim).map(|delta| 70.0 * pitch + delta)
}

fn correction(pitch: f64, roll: f64, trim: f64) -> Result<f64, &'static str> {
    let geometry = geometry()?;
    let pitch_rotation =
        quaternion(&geometry.pitch_rotation_keys, pitch).ok_or("Unsupported pitch geometry")?;
    let roll_rotation =
        quaternion(&geometry.roll_rotation_keys, roll).ok_or("Unsupported roll geometry")?;
    let posed: Vec<Vector> = geometry
        .vertices_xyz_uv
        .iter()
        .map(|vertex| {
            let scaled = std::array::from_fn(|i| vertex[i] * geometry.sphere_scale[i]);
            let rotated = rotate(
                geometry.sphere_static_quaternion_xyzw,
                rotate(pitch_rotation, scaled),
            );
            rotate(
                roll_rotation,
                std::array::from_fn(|i| rotated[i] + geometry.sphere_position[i]),
            )
        })
        .collect();
    let reference = position(&geometry.symbol_frame_position_keys, 0.0)
        .ok_or("Missing neutral symbol geometry")?;
    let adjusted =
        position(&geometry.symbol_frame_position_keys, trim).ok_or("Unsupported trim geometry")?;
    let neutral = geometry
        .paint_reading(&posed, reference)
        .ok_or("Neutral symbol ray outside registered pitch paint")?;
    let trimmed = geometry
        .paint_reading(&posed, adjusted)
        .ok_or("Trimmed symbol ray outside registered pitch paint")?;
    Ok(trimmed - neutral)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_geometry_matches_profile_source_evidence() {
        let data: serde_json::Value = serde_json::from_str(DATA).unwrap();
        let profile: serde_json::Value = serde_json::from_str(super::super::PROFILE).unwrap();
        let evidence: serde_json::Value = serde_json::from_str(super::super::EVIDENCE).unwrap();
        assert_eq!(
            data["source_model_sha256"],
            profile["sources"]["indication_asset_0"]["sha256"]
        );
        for (index, source) in ["indication_asset_1", "indication_asset_2"]
            .into_iter()
            .enumerate()
        {
            assert_eq!(
                data["source_texture_registration"][index]["sha256"],
                profile["sources"][source]["sha256"]
            );
        }
        assert_eq!(
            evidence["channels"]["PLT_STDBYAI_PITCH"]["geometry_evidence"]["normalized_fnv1a64"]
                .as_u64(),
            Some(super::super::normalized_fingerprint(DATA))
        );
    }

    #[test]
    fn front_surface_outside_paint_cannot_be_replaced_by_a_back_surface() {
        let mut geometry: Geometry = serde_json::from_str(DATA).unwrap();
        geometry.vertices_xyz_uv = vec![[0.0; 5]; 6];
        for vertex in &mut geometry.vertices_xyz_uv[3..] {
            vertex[3] = 0.38;
            vertex[4] = 2350.5 / 4096.0;
        }
        let posed = [
            [-1.0, -1.0, -1.0],
            [-1.0, 1.0, -1.0],
            [-1.0, 0.0, 1.0],
            [1.0, -1.0, -1.0],
            [1.0, 1.0, -1.0],
            [1.0, 0.0, 1.0],
        ];
        geometry.triangles = vec![[0, 1, 2], [3, 4, 5]];
        assert!(geometry.paint_reading(&posed, [0.0, 0.0, 0.0]).is_none());
        geometry.triangles = vec![[3, 4, 5]];
        assert_eq!(geometry.paint_reading(&posed, [0.0, 0.0, 0.0]), Some(0.0));
        assert!(geometry.paint_reading(&posed, [0.0, 5.0, 5.0]).is_none());
    }

    #[test]
    fn direct_geometry_matches_independent_python_paint_witnesses() {
        for (pitch, roll, trim, expected) in [
            (0.0, 0.0, -1.0, -5.173742361736721),
            (0.0, 0.0, 1.0, 3.9128991307308856),
            (0.0, 0.5, 1.0, -0.032917699467301276),
            (0.0, 1.0, 1.0, -3.9129659703724697),
            (0.5, 0.25, 1.0, 2.487491826776427),
            (-0.5, -0.25, -1.0, -3.444357459170945),
        ] {
            assert!((correction(pitch, roll, trim).unwrap() - expected).abs() < 0.0001);
        }
    }

    #[test]
    fn neutral_trim_preserves_base_and_roll_seam_is_continuous() {
        for pitch in [0, 16384, 32768, 49151, 65535] {
            for roll in [0, 16384, 32768, 49151, 65535] {
                for trim in [32767, 32768] {
                    assert_eq!(
                        compensated_pitch(pitch, roll, trim),
                        Ok(70.0 * signed(pitch).unwrap())
                    );
                }
            }
            for trim in [0, 16384, 49151, 65535] {
                assert!(
                    (compensated_pitch(pitch, 0, trim).unwrap()
                        - compensated_pitch(pitch, 65535, trim).unwrap())
                    .abs()
                        < 0.001
                );
            }
        }
        assert!(compensated_pitch(65536, 0, 0).is_err());
        assert!(compensated_pitch(0, 65536, 0).is_err());
        assert!(compensated_pitch(0, 0, 65536).is_err());
        assert!(correction(1.01, 0.0, 0.0).is_err());
        assert!(correction(0.0, 0.0, 1.01).is_err());
    }
}
