//! Camera matrices for the frame generations (row-vector, row-major).
use super::*;

type M = [[f64; 4]; 4];
pub(super) fn mul(a: &M, b: &M) -> M {
    let mut r = [[0.0; 4]; 4];
    for i in 0..4 {
        for j in 0..4 {
            r[i][j] = (0..4).map(|k| a[i][k] * b[k][j]).sum();
        }
    }
    r
}
pub(super) fn inverse(m: &M) -> Option<M> {
    let mut a = *m;
    let mut inv: M = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]];
    for c in 0..4 {
        let p = (c..4).max_by(|&x, &y| a[x][c].abs().total_cmp(&a[y][c].abs()))?;
        if a[p][c].abs() < 1e-12 {
            return None;
        }
        a.swap(c, p);
        inv.swap(c, p);
        let d = a[c][c];
        for j in 0..4 {
            a[c][j] /= d;
            inv[c][j] /= d;
        }
        for r in 0..4 {
            if r != c {
                let f = a[r][c];
                if f != 0.0 {
                    for j in 0..4 {
                        a[r][j] -= f * a[c][j];
                        inv[r][j] -= f * inv[c][j];
                    }
                }
            }
        }
    }
    Some(inv)
}
pub(super) fn flat(m: &M) -> [f32; 16] {
    let mut o = [0f32; 16];
    for i in 0..4 {
        for j in 0..4 {
            o[i * 4 + j] = m[i][j] as f32;
        }
    }
    o
}
/// (right, up, forward) world axes of quaternion q = (x, y, z, w)
pub(super) fn axes(q: [f32; 4]) -> [[f64; 3]; 3] {
    let n = (q.iter().map(|v| (*v as f64).powi(2)).sum::<f64>()).sqrt().max(1e-9);
    let (x, y, z, w) = (q[0] as f64 / n, q[1] as f64 / n, q[2] as f64 / n, q[3] as f64 / n);
    [
        [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y + w * z), 2.0 * (x * z - w * y)],
        [2.0 * (x * y - w * z), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z + w * x)],
        [2.0 * (x * z + w * y), 2.0 * (y * z - w * x), 1.0 - 2.0 * (x * x + y * y)],
    ]
}
/// camera-relative world -> view: V[i][j] = axis_j[i]
pub(super) fn view_rot(ax: &[[f64; 3]; 3]) -> M {
    let mut v = [[0.0; 4]; 4];
    for i in 0..3 {
        for j in 0..3 {
            v[i][j] = ax[j][i];
        }
    }
    v[3][3] = 1.0;
    v
}
/// reverse-Z infinite projection, row-vector: clip = (x f/a, y f, near, z)
pub(super) fn proj(c: &Cam) -> M {
    let f = 1.0 / (c.fov as f64 * 0.5).tan();
    [[f / c.aspect as f64, 0.0, 0.0, 0.0], [0.0, f, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0], [0.0, 0.0, c.near as f64, 0.0]]
}
pub(super) fn transpose(m: &M) -> M {
    let mut r = [[0.0; 4]; 4];
    for i in 0..4 {
        for j in 0..4 {
            r[i][j] = m[j][i];
        }
    }
    r
}

/// Row-major view (row vectors, positions relative to `anchor`) and reversed-Z projection: the form
/// XeSS FG takes; `build_constants` has the one for Streamline.
pub(super) fn view_and_proj(cam: &Cam, anchor: &[i64; 3]) -> ([f32; 16], [f32; 16]) {
    const K: f64 = 1.0 / 4294967296.0;
    let p: Vec<f64> = (0..3).map(|i| cam.pos[i].wrapping_sub(anchor[i]) as f64 * K).collect();
    let mut t = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]];
    t[3][0] = -p[0];
    t[3][1] = -p[1];
    t[3][2] = -p[2];
    (flat(&mul(&t, &view_rot(&axes(cam.q)))), flat(&proj(cam)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xess_and_dlss_matrices_agree() {
        // the same point, seen by two cameras: XeSS FG gets each camera's own matrices, DLSS FG the
        // matrix from one to the other; both must put the point at the same place
        let half = 0.15f32;
        let cur = Cam { pos: [7000 << 32, 300 << 32, -(5 << 32)], q: [0.0, half.sin(), 0.0, half.cos()], fov: 1.0, aspect: 16.0 / 9.0, near: 0.05, far: 10000.0 };
        let mut prev = cur;
        prev.pos[0] -= 1 << 31;
        prev.pos[2] += 1 << 30;
        prev.q = [0.05, 0.1, 0.0, 0.99];
        let anchor = [cur.pos[0] - (2 << 32), cur.pos[1], cur.pos[2] + (1 << 32)];
        let through = |p: &[f64; 4], m: &[f32; 16]| -> [f64; 4] { std::array::from_fn(|j| (0..4).map(|k| p[k] * m[k * 4 + j] as f64).sum()) };
        // relative to the anchor, in metres: in front of both
        let point = [5.0, 0.5, 11.0, 1.0];
        let clip = |c: &Cam| {
            let (view, proj) = view_and_proj(c, &anchor);
            through(&through(&point, &view), &proj)
        };
        let (now, before) = (clip(&cur), clip(&prev));
        let dlss = through(&now, &build_constants(&cur, &prev, [0.0; 2], [1.0; 2], false).unwrap().clip_to_prev_clip);
        assert!(now[3] > 1.0 && before[3] > 1.0);
        for i in 0..3 {
            assert!((before[i] / before[3] - dlss[i] / dlss[3]).abs() < 1e-4, "{before:?} {dlss:?}");
        }
        assert!((now[0] / now[3] - before[0] / before[3]).abs() > 1e-2);
    }
}
