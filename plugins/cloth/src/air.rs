// Integrate pressure on each deformed quad. A backward drag factor bounds
// velocity changes even when the user switches on a strong gust in one tick.
use crate::{Config, Metrics, math::*, pattern::*, psy};
pub fn integrate(c: &Config, x: &[V; N], v: &[V; N], loads: &mut [V; N], m: &mut Metrics, dt: f32) {
    let mut points = [[0f32; 3]; CELLS];
    let mut weather = [psy::Weather::default(); CELLS];
    for (k, p) in points.iter_mut().enumerate() {
        let i = (k / SIZE) * STRIDE + k % SIZE + usize::from(k % SIZE >= HALF);
        *p = ((x[i] + x[i + 1] + x[i + STRIDE] + x[i + STRIDE + 1]) * 0.25).xyz();
    }
    if c.climate != ZERO || c.advection > 0. {
        psy::weather(&points, &mut weather);
    }
    for (k, w) in weather.iter().enumerate() {
        let i = (k / SIZE) * STRIDE + k % SIZE + usize::from(k % SIZE >= HALF);
        let j = i + 1;
        let l = i + STRIDE;
        let h = l + 1;
        let raw = c.wind + c.climate * w.wind + V::from(w.volume_velocity) * c.advection;
        m.requested += raw;
        m.clipped |= u32::from(raw.sq() > 48. * 48.);
        let wind = raw.limit(48.);
        let rel = wind - (v[i] + v[j] + v[l] + v[h]) * 0.25;
        let cross = (x[h] - x[i]).cross(x[j] - x[l]);
        let mag = cross.len();
        let area = 0.5 * mag;
        let n = cross * (1. / mag.max(1e-9));
        let normal_speed = rel.dot(n);
        let tangent = rel - n * normal_speed;
        let a = 0.6125 * c.pressure * normal_speed.abs();
        let b = 0.6125 * c.skin * tangent.len();
        let p = normal_speed * a / (1. + dt * a / c.density);
        let shear = b / (1. + dt * b / c.density);
        let force = (n * p + tangent * shear) * area;
        m.wind += wind;
        m.air += force;
        m.pascals += area * p.abs();
        m.area += area;
        let share = force * 0.25;
        loads[i] += share;
        loads[j] += share;
        loads[l] += share;
        loads[h] += share;
    }
    m.pascals /= m.area.max(1e-7);
    m.requested = m.requested * (1. / CELLS as f32);
    m.wind = if c.climate == ZERO && c.advection == 0. {
        c.wind.limit(48.)
    } else {
        m.wind * (1. / CELLS as f32)
    };
}
