use serde::Deserialize;

pub(super) type Vector = [f64; 3];
pub(super) type Quaternion = [f64; 4];

#[derive(Deserialize)]
pub(super) struct Key<const N: usize> {
    pub(super) argument_value: f64,
    #[serde(bound(deserialize = "[f64; N]: Deserialize<'de>"))]
    pub(super) value: [f64; N],
}

pub(super) fn interval<const N: usize>(
    keys: &[Key<N>],
    value: f64,
) -> Option<(&Key<N>, &Key<N>, f64)> {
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

pub(super) fn quaternion(keys: &[Key<4>], value: f64) -> Option<Quaternion> {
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

pub(super) fn rotate([x, y, z, w]: Quaternion, v: Vector) -> Vector {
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

#[cfg(test)]
mod tests {
    use super::*;

    const IDENTITY: Quaternion = [0.0, 0.0, 0.0, 1.0];

    fn key(argument_value: f64, value: Quaternion) -> Key<4> {
        Key {
            argument_value,
            value,
        }
    }

    #[test]
    fn interval_uses_the_first_inclusive_pair_without_extrapolation() {
        let keys = [0.0, 1.0, 2.0].map(|x| key(x, IDENTITY));
        for (x, start, t) in [(0.0, 0.0, 0.0), (1.0, 0.0, 1.0), (2.0, 1.0, 1.0)] {
            let (a, b, fraction) = interval(&keys, x).unwrap();
            assert_eq!(
                (a.argument_value, b.argument_value, fraction),
                (start, start + 1.0, t)
            );
        }
        for x in [-0.1, 2.1, f64::NAN] {
            assert!(interval(&keys, x).is_none());
        }
        assert!(interval(&keys[..1], 0.0).is_none());
    }

    #[test]
    fn negative_dot_takes_the_short_arc() {
        let keys = [key(0.0, IDENTITY), key(1.0, [0.0, 0.0, -0.8, -0.6])];
        let q = quaternion(&keys, 0.5).unwrap();
        let [x, y, z] = rotate(q, [1.0, 0.0, 0.0]);
        assert!((x - 0.6).abs() < 1e-12 && (y - 0.8).abs() < 1e-12);
        assert_eq!(z, 0.0);
    }

    #[test]
    fn only_dots_above_the_threshold_use_normalized_linear_interpolation() {
        // Both methods agree at the midpoint. Sample a quarter of the interval.
        for dot in [0.9995_f64, 0.9996] {
            let z = (1.0 - dot * dot).sqrt();
            let keys = [key(0.0, IDENTITY), key(1.0, [0.0, 0.0, z, dot])];
            let q = quaternion(&keys, 0.25).unwrap();
            let angle = if dot == 0.9995 {
                dot.acos() / 4.0
            } else {
                z.atan2(3.0 + dot)
            };
            assert!((q[2] - angle.sin()).abs() < 1e-12);
            assert!((q[3] - angle.cos()).abs() < 1e-12);
        }
    }

    #[test]
    fn degenerate_intervals_and_norms_yield_no_rotation() {
        let repeated = [key(0.0, IDENTITY), key(0.0, IDENTITY)];
        assert!(interval(&repeated, 0.0).unwrap().2.is_nan());
        assert!(quaternion(&repeated, 0.0).is_none());
        for w in [0.0, f64::EPSILON, f64::INFINITY] {
            let keys = [key(0.0, [0.0, 0.0, 0.0, w]), key(1.0, IDENTITY)];
            assert!(quaternion(&keys, 0.0).is_none());
        }
    }
}
