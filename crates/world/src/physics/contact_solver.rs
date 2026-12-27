//! Box3D Soft Step (`TGS_Soft`) contact constraint solver and per-point
//! manifold warm-starting.
//!
//! Operates directly on cache-friendly [`SolverBody`] slices so islands can
//! execute multiple substeps per tick without touching the outer `Snapshot`.
use super::solver_types::*;
use super::*;
use glam::DMat3 as Mat;

/// Squared local-anchor tolerance (0.03 m)^2 when matching a cached point with
/// an identical feature key.
const FEATURE_MATCH_DIST_SQ: f64 = 9.0e-4;
/// Minimum normal alignment (`dot`) when matching by feature key.
const FEATURE_MATCH_NORMAL_DOT: f64 = 0.9;
/// Squared local-anchor tolerance (0.02 m)^2 for geometric fallback matching.
const FALLBACK_MATCH_DIST_SQ: f64 = 4.0e-4;
/// Minimum normal alignment (`dot`) for geometric fallback matching.
const FALLBACK_MATCH_NORMAL_DOT: f64 = 0.95;
/// Maximum outward separating speed (m/s) at which a contact still counts as a
/// support surface (matches legacy `constraints.rs` rule).
const SUPPORT_MAX_VN: f64 = 0.10;
/// Effective contact-patch radius ratio (fraction of contact lever arm) for
/// single-point torsional (drilling) friction about the contact normal.
const TWIST_FRICTION_RATIO: f64 = 0.08;
/// Effective rolling-resistance lever ratio (fraction of contact lever arm) for
/// single-point 3D curved contacts (e.g. spheres resting/settling on terrain or
/// rough meshes).
const ROLL_FRICTION_RATIO: f64 = 0.04;

/// One contact point inside a [`ContactConstraint`] (up to 4 per manifold).
#[derive(Clone, Copy, Debug)]
pub(super) struct ContactPoint {
    /// Unit contact normal pointing from body B toward body A.
    pub n: V,
    /// First canonical orthonormal tangent axis (in-plane when planar).
    pub t: V,
    /// Second canonical orthonormal tangent axis (`n.cross(t)`).
    pub u: V,
    /// Contact witness in body A's origin frame (`q_a^{-1} * (pa - origin_a)`).
    pub local_a: V,
    /// Contact witness in body B's origin frame (`@terrain`: world coordinates).
    pub local_b: V,
    /// Lever arm from body A's center of mass in body A's local frame.
    pub local_ra: V,
    /// Lever arm from body B's center of mass in body B's local frame.
    pub local_rb: V,
    /// Base world-space lever arm from body A's CoM at tick start (`p0`).
    pub ra0: V,
    /// Base world-space lever arm from body B's CoM at tick start (`p0`).
    pub rb0: V,
    /// Deterministic warm-start feature key (`Feature::key(slot)`).
    pub feature: u64,
    /// Structured compound-part and mesh-triangle metadata for rich contact events.
    pub feature_info: geometry::Feature,
    /// Signed separation at `p0` (positive = separated, negative = penetrating).
    pub base_sep: f64,
    /// Accumulated non-negative substep normal impulse.
    pub normal_impulse: f64,
    /// Accumulated 2D Coulomb friction impulses in the `(t, u)` basis.
    pub tangent_impulse: [f64; 2],
    /// Accumulated single-point torsional (drilling) friction impulse about `n`.
    pub twist_impulse: f64,
    /// Accumulated single-point rolling-resistance impulse about `(t, u)`.
    pub roll_impulse: [f64; 2],
    /// Sum of substep normal impulses across the tick for `ContactEvent.impulse`.
    pub accumulated_event_impulse: f64,
    /// Sum of substep tangential friction impulse magnitudes across the tick.
    pub accumulated_tangent_impulse: f64,
    /// Pre-solve closing speed `vn0` at tick start for post-relaxation restitution.
    pub initial_vn: f64,
    /// Pre-solve tangential relative speed at tick start for rich contact events.
    pub initial_vt: f64,
    /// Guards restitution so it fires at most once per impact.
    pub bounced: bool,
    /// True if `base_sep <= MARGIN` or the point reached `sep <= MARGIN` or
    /// generated positive normal impulse during substeps (distinguishes real
    /// touches from speculative-only misses).
    pub touched: bool,
    /// Normal angular Jacobian for body A (`ra.cross(n)`).
    pub ra_n: V,
    /// Normal angular Jacobian for body B (`rb.cross(n)`).
    pub rb_n: V,
    /// Pre-multiplied inverse-inertia normal axis for body A (`I_a^{-1} * ra_n`).
    pub ia_n: V,
    /// Pre-multiplied inverse-inertia normal axis for body B (`I_b^{-1} * rb_n`).
    pub ib_n: V,
    /// Effective normal mass (`1 / K_nn`, or `0.0` if degenerate).
    pub normal_mass: f64,
    /// First tangent angular Jacobian for body A (`ra.cross(t)`).
    pub ra_t: V,
    /// First tangent angular Jacobian for body B (`rb.cross(t)`).
    pub rb_t: V,
    /// Pre-multiplied inverse-inertia first tangent axis for body A.
    pub ia_t: V,
    /// Pre-multiplied inverse-inertia first tangent axis for body B.
    pub ib_t: V,
    /// Second tangent angular Jacobian for body A (`ra.cross(u)`).
    pub ra_u: V,
    /// Second tangent angular Jacobian for body B (`rb.cross(u)`).
    pub rb_u: V,
    /// Pre-multiplied inverse-inertia second tangent axis for body A.
    pub ia_u: V,
    /// Pre-multiplied inverse-inertia second tangent axis for body B.
    pub ib_u: V,
    /// Symmetric 2x2 inverse tangent effective-mass matrix `[aa, ab, bb]`.
    pub tangent_inv: [f64; 3],
}

impl Default for ContactPoint {
    fn default() -> Self {
        Self {
            n: V::Y,
            t: V::X,
            u: V::Z,
            local_a: V::ZERO,
            local_b: V::ZERO,
            local_ra: V::ZERO,
            local_rb: V::ZERO,
            ra0: V::ZERO,
            rb0: V::ZERO,
            feature: 0,
            feature_info: geometry::Feature::NONE,
            base_sep: 0.0,
            normal_impulse: 0.0,
            tangent_impulse: [0.0; 2],
            twist_impulse: 0.0,
            roll_impulse: [0.0; 2],
            accumulated_event_impulse: 0.0,
            accumulated_tangent_impulse: 0.0,
            initial_vn: 0.0,
            initial_vt: 0.0,
            bounced: false,
            touched: false,
            ra_n: V::ZERO,
            rb_n: V::ZERO,
            ia_n: V::ZERO,
            ib_n: V::ZERO,
            normal_mass: 0.0,
            ra_t: V::ZERO,
            rb_t: V::ZERO,
            ia_t: V::ZERO,
            ib_t: V::ZERO,
            ra_u: V::ZERO,
            rb_u: V::ZERO,
            ia_u: V::ZERO,
            ib_u: V::ZERO,
            tangent_inv: [0.0; 3],
        }
    }
}

impl ContactPoint {
    /// Recompute normal and coupled 2x2 tangent Jacobians / effective masses
    /// from the current body orientations and world inverse inertia tensors.
    #[inline]
    fn compute_jacobians(
        &mut self,
        a: &SolverBody,
        b: &SolverBody,
        ra: V,
        rb: V,
        plane: Option<Plane>,
    ) {
        let ma = if a.dynamic { a.mass_inv } else { 0.0 };
        let mb = if b.dynamic { b.mass_inv } else { 0.0 };
        let ia = if a.dynamic { a.inv_inertia } else { Mat::ZERO };
        let ib = if b.dynamic { b.inv_inertia } else { Mat::ZERO };
        let m_sum = ma + mb;

        // Normal axis
        self.ra_n = ra.cross(self.n);
        self.rb_n = rb.cross(self.n);
        self.ia_n = ia * self.ra_n;
        self.ib_n = ib * self.rb_n;
        let k_n = m_sum * self.n.length_squared()
            + self.ra_n.dot(self.ia_n)
            + self.rb_n.dot(self.ib_n);
        self.normal_mass = if k_n > 1e-14 { 1.0 / k_n } else { 0.0 };

        // First tangent axis (t)
        self.ra_t = ra.cross(self.t);
        self.rb_t = rb.cross(self.t);
        self.ia_t = ia * self.ra_t;
        self.ib_t = ib * self.rb_t;
        let k_tt = m_sum * self.t.length_squared()
            + self.ra_t.dot(self.ia_t)
            + self.rb_t.dot(self.ib_t);

        if plane.is_some() {
            // Strictly 2D planar solve: out-of-plane tangent axis `u` carries
            // zero effective mass and zero impulse.
            self.ra_u = V::ZERO;
            self.rb_u = V::ZERO;
            self.ia_u = V::ZERO;
            self.ib_u = V::ZERO;
            self.tangent_inv = [if k_tt > 1e-14 { 1.0 / k_tt } else { 0.0 }, 0.0, 0.0];
        } else {
            // Coupled 3D 2x2 tangent effective mass
            self.ra_u = ra.cross(self.u);
            self.rb_u = rb.cross(self.u);
            self.ia_u = ia * self.ra_u;
            self.ib_u = ib * self.rb_u;
            let k_uu = m_sum * self.u.length_squared()
                + self.ra_u.dot(self.ia_u)
                + self.rb_u.dot(self.ib_u);
            let k_tu = self.ra_t.dot(self.ia_u) + self.rb_t.dot(self.ib_u);
            let det = k_tt * k_uu - k_tu * k_tu;
            self.tangent_inv = if det > 1e-24 {
                [k_uu / det, -k_tu / det, k_tt / det]
            } else {
                [
                    if k_tt > 1e-14 { 1.0 / k_tt } else { 0.0 },
                    0.0,
                    if k_uu > 1e-14 { 1.0 / k_uu } else { 0.0 },
                ]
            };
        }
    }

    #[inline]
    fn normal_speed(&self, a: &SolverBody, b: &SolverBody) -> f64 {
        self.n.dot(a.v - b.v) + self.ra_n.dot(a.w) - self.rb_n.dot(b.w)
    }
}

/// Box3D Soft Step contact manifold constraint for one colliding pair of bodies.
#[derive(Clone, Debug)]
pub(super) struct ContactConstraint {
    pub pair: LocalPair,
    pub global_pair: (usize, usize),
    #[allow(dead_code)]
    pub seen_index: u32,
    pub friction: f64,
    pub restitution: f64,
    pub softness: Softness,
    pub contact_speed: f64,
    pub slop: f64,
    pub points: [ContactPoint; 4],
    pub count: usize,
}

/// A supporting edge can alternate between its two ends as the separating
/// axis tips by a fraction of a degree. Keep load-bearing witnesses that
/// still overlap on the same feature and have slid by less than one skin.
/// A real, previously loaded contact must remain in the new manifold.
fn retain_edge_support(
    patch: &mut geometry::Patch,
    a: &SolverBody,
    b: &SolverBody,
    old: &CachedManifold,
) {
    let c = patch.contacts()[0];
    let feature = patch.features()[0];
    if c.gap >= -MARGIN || c.n.dot(vec(old.normal).normalize_or_zero()) <= 0.999 {
        return;
    }
    let (ao, bo) = (a.origin(), b.origin());
    let same_surface =
        |p: &CachedPoint| p.normal_impulse > 0.0 && p.feature >> 8 == feature.key(0) >> 8;
    let near = |a: V, b: V| a.distance_squared(b) < FALLBACK_MATCH_DIST_SQ;
    if !old.points.iter().any(|p| {
        same_surface(p)
            && near(p.world_a(ao, a.q), c.flipped().on_b())
            && near(p.world_b(bo, b.q), c.on_b())
    }) {
        return;
    }
    for p in old.points.iter().filter(|p| same_surface(p)) {
        if patch.contacts().len() == 4 {
            break;
        }
        let pa = p.world_a(ao, a.q);
        let pb = p.world_b(bo, b.q);
        let delta = pa - pb;
        let gap = delta.dot(c.n);
        if gap >= 0.0
            || gap < c.gap - MARGIN
            || (delta - c.n * gap).length_squared() > MARGIN * MARGIN
            || patch
                .contacts()
                .iter()
                .any(|q| near(pa, q.flipped().on_b()) || near(pb, q.on_b()))
        {
            continue;
        }
        patch.add_feature(
            geometry::Contact {
                p: (pa + pb) * 0.5,
                n: c.n,
                gap,
            },
            feature,
        );
    }
}

impl ContactConstraint {
    /// Prepare a contact manifold constraint for a tick from a narrow-phase
    /// [`geometry::Patch`], matching per-point warm-start impulses against an
    /// optional previous-tick [`CachedManifold`].
    #[allow(clippy::too_many_arguments)]
    pub(super) fn prepare(
        pair: LocalPair,
        global_pair: (usize, usize),
        seen_index: u32,
        a: &SolverBody,
        b: &SolverBody,
        patch: &geometry::Patch,
        friction: f64,
        restitution: f64,
        hertz: f64,
        damping_ratio: f64,
        contact_speed: f64,
        slop: f64,
        h: f64,
        cached: Option<&CachedManifold>,
    ) -> Self {
        let mut supported;
        let patch = if patch.contacts().len() == 1
            && a.plane.is_none()
            && b.plane.is_none()
            && let Some(old) = cached.filter(|m| m.points.len() > 1)
        {
            supported = *patch;
            retain_edge_support(&mut supported, a, b, old);
            &supported
        } else {
            patch
        };
        Self::prepare_contacts(
            pair,
            global_pair,
            seen_index,
            a,
            b,
            patch.contacts(),
            patch.features(),
            friction,
            restitution,
            hertz,
            damping_ratio,
            contact_speed,
            slop,
            h,
            cached,
        )
    }

    /// Prepare a contact manifold constraint directly from contact/feature
    /// slices (up to 4 points). Used by [`Self::prepare`] and multi-normal tests.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn prepare_contacts(
        pair: LocalPair,
        global_pair: (usize, usize),
        seen_index: u32,
        a: &SolverBody,
        b: &SolverBody,
        contacts: &[geometry::Contact],
        features: &[geometry::Feature],
        friction: f64,
        restitution: f64,
        hertz: f64,
        damping_ratio: f64,
        contact_speed: f64,
        slop: f64,
        h: f64,
        cached: Option<&CachedManifold>,
    ) -> Self {
        let softness = Softness::for_contact(hertz, damping_ratio, h, !a.dynamic || !b.dynamic);
        let plane = a.plane.or(b.plane);
        let a_com = a.com_pos();
        let b_com = b.com_pos();
        let a_orig = a.origin();
        let b_orig = b.origin();
        let qa_inv = a.q.conjugate();
        let qb_inv = b.q.conjugate();
        let dp_delta = a.dp - b.dp;

        let mut points = [ContactPoint::default(); 4];
        let mut count = 0usize;

        for (slot, (&c, &feat)) in contacts
            .iter()
            .zip(features.iter())
            .take(4)
            .enumerate()
        {
            let len2 = c.n.length_squared();
            let n = if (len2 - 1.0).abs() <= 1e-12 {
                c.n
            } else if len2 > 1e-24 {
                c.n / len2.sqrt()
            } else {
                V::Y
            };

            let (t, u) = if let Some(plane) = plane {
                let t = plane.normal().cross(n).normalize_or_zero();
                let u = n.cross(t);
                (t, u)
            } else {
                let t = n.any_orthonormal_vector();
                let u = n.cross(t);
                (t, u)
            };

            // Witness points on each body's surface so local anchors remain
            // invariant to small penetration/gap changes across ticks.
            let pa = c.p + n * (0.5 * c.gap);
            let pb = c.p - n * (0.5 * c.gap);
            let ra0 = pa - a_com;
            let rb0 = pb - b_com;
            let local_ra = qa_inv * ra0;
            let local_rb = qb_inv * rb0;
            let local_a = qa_inv * (pa - a_orig);
            let local_b = qb_inv * (pb - b_orig);
            let base_sep = if dp_delta == V::ZERO {
                c.gap
            } else {
                c.gap - n.dot(dp_delta)
            };

            let mut cp = ContactPoint {
                n,
                t,
                u,
                local_a,
                local_b,
                local_ra,
                local_rb,
                ra0,
                rb0,
                feature: feat.key(slot as u8),
                feature_info: feat,
                base_sep,
                normal_impulse: 0.0,
                tangent_impulse: [0.0; 2],
                accumulated_event_impulse: 0.0,
                accumulated_tangent_impulse: 0.0,
                initial_vn: 0.0,
                initial_vt: 0.0,
                bounced: false,
                touched: c.gap <= MARGIN,
                ..ContactPoint::default()
            };
            cp.compute_jacobians(a, b, ra0, rb0, plane);
            cp.initial_vn = cp.normal_speed(a, b);
            let vt0 = cp.t.dot(a.v - b.v) + cp.ra_t.dot(a.w) - cp.rb_t.dot(b.w);
            let vt1 = cp.u.dot(a.v - b.v) + cp.ra_u.dot(a.w) - cp.rb_u.dot(b.w);
            cp.initial_vt = (vt0 * vt0 + vt1 * vt1).sqrt();
            points[count] = cp;
            count += 1;
        }

        // Per-point warm-start matching against previous tick's CachedManifold.
        // Pass 1 claims exact feature matches first so a geometric fallback on
        // an earlier slot cannot steal a feature match belonging to a later slot.
        if let Some(cached) = cached {
            let cached_normal = vec(cached.normal).try_normalize().unwrap_or(V::ZERO);
            if cached_normal != V::ZERO && !cached.points.is_empty() {
                let mut used_cached = 0u64;
                let mut matched_new = [false; 4];

                let seed = |cp: &mut ContactPoint, cached_pt: &CachedPoint| {
                    let jn = f64::from(cached_pt.normal_impulse);
                    if !jn.is_finite() || jn <= 0.0 {
                        return;
                    }
                    cp.normal_impulse = jn;
                    if friction > 0.0 {
                        let tw = vec(cached_pt.tangent_impulse);
                        if tw.is_finite() {
                            let mut jt0 = tw.dot(cp.t);
                            let mut jt1 = if plane.is_some() { 0.0 } else { tw.dot(cp.u) };
                            let limit = friction * jn;
                            let norm_sq = jt0 * jt0 + jt1 * jt1;
                            if norm_sq > limit * limit {
                                let scale = limit / norm_sq.sqrt();
                                jt0 *= scale;
                                jt1 *= scale;
                            }
                            cp.tangent_impulse = [jt0, jt1];
                        }
                    }
                };

                // Pass 1: exact feature key match within 0.03 m and normal dot > 0.9.
                for i in 0..count {
                    let cp = &mut points[i];
                    if cp.base_sep > MARGIN || cp.n.dot(cached_normal) <= FEATURE_MATCH_NORMAL_DOT {
                        continue;
                    }
                    let mut best: Option<(usize, f64)> = None;
                    for (j, cpt) in cached.points.iter().enumerate().take(64) {
                        if (used_cached & (1u64 << j)) != 0 || cpt.feature != cp.feature {
                            continue;
                        }
                        let da2 = cp.local_a.distance_squared(vec(cpt.local_a));
                        let db2 = cp.local_b.distance_squared(vec(cpt.local_b));
                        if da2 < FEATURE_MATCH_DIST_SQ && db2 < FEATURE_MATCH_DIST_SQ {
                            let score = da2 + db2;
                            if best.is_none_or(|(_, old)| score < old) {
                                best = Some((j, score));
                            }
                        }
                    }
                    if let Some((j, _)) = best {
                        used_cached |= 1u64 << j;
                        matched_new[i] = true;
                        seed(cp, &cached.points[j]);
                    }
                }

                // Pass 2: nearest unused cached point within 0.02 m and normal dot > 0.95.
                for i in 0..count {
                    if matched_new[i] {
                        continue;
                    }
                    let cp = &mut points[i];
                    if cp.base_sep > MARGIN || cp.n.dot(cached_normal) <= FALLBACK_MATCH_NORMAL_DOT
                    {
                        continue;
                    }
                    let mut best: Option<(usize, f64)> = None;
                    for (j, cpt) in cached.points.iter().enumerate().take(64) {
                        if (used_cached & (1u64 << j)) != 0 {
                            continue;
                        }
                        let da2 = cp.local_a.distance_squared(vec(cpt.local_a));
                        let db2 = cp.local_b.distance_squared(vec(cpt.local_b));
                        if da2 < FALLBACK_MATCH_DIST_SQ && db2 < FALLBACK_MATCH_DIST_SQ {
                            let score = da2 + db2;
                            if best.is_none_or(|(_, old)| score < old) {
                                best = Some((j, score));
                            }
                        }
                    }
                    if let Some((j, _)) = best {
                        used_cached |= 1u64 << j;
                        seed(cp, &cached.points[j]);
                    }
                }
            }
        }

        Self {
            pair,
            global_pair,
            seen_index,
            friction,
            restitution,
            softness,
            contact_speed,
            slop,
            points,
            count,
        }
    }

    /// Apply scaled warm-start normal and tangential impulses to `(a, b)`,
    /// updating each point's stored impulses to the scaled values.
    ///
    /// Preserves sleeping pairs that are not deeply penetrating (`base_sep >= -MARGIN`)
    /// so warm-starting never wakes a dormant stack needlessly.
    pub(super) fn warm_start(&mut self, bodies: &mut [SolverBody], warm_scale: f64) {
        let (a, b) = pair_mut(bodies, self.pair);
        if !a.dynamic && !b.dynamic {
            return;
        }
        let scale = warm_scale.max(0.0);
        let still = |body: &SolverBody| {
            if body.dynamic {
                body.sleeping && !body.woken
            } else {
                body.v == V::ZERO && body.w == V::ZERO
            }
        };
        let pair_dormant = still(a) && still(b);

        for i in 0..self.count {
            let cp = &mut self.points[i];
            cp.twist_impulse = 0.0;
            cp.roll_impulse = [0.0; 2];
            if scale == 0.0 || pair_dormant || cp.bounced {
                cp.normal_impulse = 0.0;
                cp.tangent_impulse = [0.0; 2];
                continue;
            }
            let jn = cp.normal_impulse * scale;
            let jt0 = cp.tangent_impulse[0] * scale;
            let jt1 = cp.tangent_impulse[1] * scale;
            cp.normal_impulse = jn;
            cp.tangent_impulse = [jt0, jt1];

            if jn != 0.0 {
                a.apply_axis_impulse(cp.n, cp.ia_n, jn, 1.0);
                b.apply_axis_impulse(cp.n, cp.ib_n, jn, -1.0);
            }
            if jt0 != 0.0 {
                a.apply_axis_impulse(cp.t, cp.ia_t, jt0, 1.0);
                b.apply_axis_impulse(cp.t, cp.ib_t, jt0, -1.0);
            }
            if jt1 != 0.0 {
                a.apply_axis_impulse(cp.u, cp.ia_u, jt1, 1.0);
                b.apply_axis_impulse(cp.u, cp.ib_u, jt1, -1.0);
            }
        }
    }

    /// Recompute normal and tangent Jacobians and effective masses from the
    /// bodies' current orientations and world inverse inertia tensors.
    pub(super) fn refresh_jacobians(&mut self, a: &SolverBody, b: &SolverBody) {
        let plane = a.plane.or(b.plane);
        for i in 0..self.count {
            let cp = &mut self.points[i];
            let ra = a.q * cp.local_ra;
            let rb = b.q * cp.local_rb;
            cp.compute_jacobians(a, b, ra, rb, plane);
        }
    }

    /// Perform one Projected Gauss–Seidel Box3D `TGS_Soft` contact iteration.
    ///
    /// Solves all normal rows across the manifold before solving the coupled 2D
    /// Coulomb friction rows so opposing corner normal impulses balance torque
    /// before friction evaluates tangential slip.
    ///
    /// - `use_bias == true`: soft spring-damper recovery for overlapping
    ///   contacts (`eff_sep <= 0.0`) and rigid closing barrier for speculative
    ///   contacts (`eff_sep > 0.0`).
    /// - `use_bias == false`: bias-free post-position velocity relaxation.
    pub(super) fn solve(&mut self, bodies: &mut [SolverBody], inv_h: f64, use_bias: bool) {
        let (a, b) = pair_mut(bodies, self.pair);
        if !a.dynamic && !b.dynamic {
            return;
        }
        let still = |body: &SolverBody| {
            if body.dynamic {
                body.sleeping && !body.woken
            } else {
                body.v == V::ZERO && body.w == V::ZERO
            }
        };
        if still(a) && still(b) {
            return;
        }
        // Pass 1: solve normal rows across all manifold points.
        // 1) When both bodies have zero inverse inertia (e.g., rotation-locked box on
        //    a static/kinematic turntable) and share a coplanar normal, distribute
        //    the coplanar normal update equally across all points.
        // 2) For 2-point manifolds with both points overlapping, solve the exact
        //    Box2D 2x2 block LCP simultaneously so symmetric flat impacts never
        //    inject artificial sequential-PGS torque.
        let flat_locked = self.count > 1
            && a.inv_inertia == Mat::ZERO
            && b.inv_inertia == Mat::ZERO
            && self.points[1..self.count]
                .iter()
                .all(|cp| cp.n.dot(self.points[0].n) > 0.9999);

        let mut solved_block2 = false;
        if !flat_locked && self.count == 2 {
            let [cp0, cp1] = &mut self.points[..2] else {
                unreachable!()
            };
            if cp0.normal_mass > 0.0 && cp1.normal_mass > 0.0 {
                let ra0 = a.q * cp0.local_ra;
                let rb0 = b.q * cp0.local_rb;
                let sep0 =
                    cp0.base_sep + cp0.n.dot((a.dp + ra0 - cp0.ra0) - (b.dp + rb0 - cp0.rb0));
                let eff0 = if sep0 < 0.0 {
                    (sep0 + self.slop).min(0.0)
                } else {
                    sep0
                };
                let ra1 = a.q * cp1.local_ra;
                let rb1 = b.q * cp1.local_rb;
                let sep1 =
                    cp1.base_sep + cp1.n.dot((a.dp + ra1 - cp1.ra0) - (b.dp + rb1 - cp1.rb0));
                let eff1 = if sep1 < 0.0 {
                    (sep1 + self.slop).min(0.0)
                } else {
                    sep1
                };
                if eff0 <= 0.0 && eff1 <= 0.0 {
                    let m_sum = (if a.dynamic { a.mass_inv } else { 0.0 })
                        + (if b.dynamic { b.mass_inv } else { 0.0 });
                    let k00 = 1.0 / cp0.normal_mass;
                    let k11 = 1.0 / cp1.normal_mass;
                    let k01 = m_sum * cp0.n.dot(cp1.n)
                        + cp0.ra_n.dot(cp1.ia_n)
                        + cp0.rb_n.dot(cp1.ib_n);
                    let det = k00 * k11 - k01 * k01;
                    if det > 1e-24 && det > 1e-12 * k00 * k11 {
                        let j0 = cp0.normal_impulse;
                        let j1 = cp1.normal_impulse;
                        let vn0_bare = cp0.normal_speed(a, b) - k00 * j0 - k01 * j1;
                        let vn1_bare = cp1.normal_speed(a, b) - k01 * j0 - k11 * j1;
                        let (rhs0, rhs1) = if use_bias {
                            let b0 = (-self.softness.bias_rate * eff0).min(self.contact_speed);
                            let b1 = (-self.softness.bias_rate * eff1).min(self.contact_speed);
                            (
                                self.softness.mass_scale * (b0 - vn0_bare),
                                self.softness.mass_scale * (b1 - vn1_bare),
                            )
                        } else {
                            (-vn0_bare, -vn1_bare)
                        };
                        let inv_det = 1.0 / det;
                        let (x0, x1) = {
                            let c0 = (k11 * rhs0 - k01 * rhs1) * inv_det;
                            let c1 = (-k01 * rhs0 + k00 * rhs1) * inv_det;
                            if c0 >= 0.0 && c1 >= 0.0 {
                                (c0, c1)
                            } else {
                                let a0 = rhs0 / k00;
                                if a0 >= 0.0 && k01 * a0 >= rhs1 - 1e-12 {
                                    (a0, 0.0)
                                } else {
                                    let a1 = rhs1 / k11;
                                    if a1 >= 0.0 && k01 * a1 >= rhs0 - 1e-12 {
                                        (0.0, a1)
                                    } else {
                                        (0.0, 0.0)
                                    }
                                }
                            }
                        };
                        let d0 = x0 - j0;
                        let d1 = x1 - j1;
                        cp0.normal_impulse = x0;
                        cp1.normal_impulse = x1;
                        if d0 != 0.0 {
                            a.apply_axis_impulse(cp0.n, cp0.ia_n, d0, 1.0);
                            b.apply_axis_impulse(cp0.n, cp0.ib_n, d0, -1.0);
                        }
                        if d1 != 0.0 {
                            a.apply_axis_impulse(cp1.n, cp1.ia_n, d1, 1.0);
                            b.apply_axis_impulse(cp1.n, cp1.ib_n, d1, -1.0);
                        }
                        cp0.touched = true;
                        cp1.touched = true;
                        solved_block2 = true;
                    }
                }
            }
        }

        if solved_block2 {
            // Normal block already solved simultaneously.
        } else if flat_locked {
            let mut deltas = [0.0f64; 4];
            let mut active = 0usize;
            for i in 0..self.count {
                let cp = &mut self.points[i];
                if cp.normal_mass <= 0.0 {
                    continue;
                }
                let ra = a.q * cp.local_ra;
                let rb = b.q * cp.local_rb;
                let sep = cp.base_sep + cp.n.dot((a.dp + ra - cp.ra0) - (b.dp + rb - cp.rb0));
                let eff_sep = if sep < 0.0 {
                    (sep + self.slop).min(0.0)
                } else {
                    sep
                };
                let vn = cp.normal_speed(a, b);
                let delta = if eff_sep > 0.0 {
                    if use_bias {
                        -cp.normal_mass * (vn + eff_sep * inv_h)
                    } else if cp.normal_impulse > 0.0 {
                        -cp.normal_mass * vn
                    } else {
                        continue;
                    }
                } else if use_bias {
                    let bias = (-self.softness.bias_rate * eff_sep).min(self.contact_speed);
                    self.softness.mass_scale * cp.normal_mass * (bias - vn)
                        - self.softness.impulse_scale * cp.normal_impulse
                } else {
                    cp.normal_mass * (-vn)
                };
                if cp.normal_impulse + delta > 0.0 || cp.normal_impulse > 0.0 {
                    deltas[i] = delta;
                    active += 1;
                }
                if sep <= MARGIN {
                    cp.touched = true;
                }
            }
            if active > 0 {
                let inv_active = 1.0 / active as f64;
                for i in 0..self.count {
                    let cp = &mut self.points[i];
                    let next = (cp.normal_impulse + deltas[i] * inv_active).max(0.0);
                    let applied = next - cp.normal_impulse;
                    cp.normal_impulse = next;
                    if applied != 0.0 {
                        a.apply_axis_impulse(cp.n, cp.ia_n, applied, 1.0);
                        b.apply_axis_impulse(cp.n, cp.ib_n, applied, -1.0);
                    }
                    if next > 0.0 {
                        cp.touched = true;
                    }
                }
            }
        } else {
            // Symmetric Gauss–Seidel sweep over normal rows across all manifold
            // points balances torque on multi-point face patches before friction.
            let mut solve_normal = |idx: usize, a: &mut SolverBody, b: &mut SolverBody| {
                let cp = &mut self.points[idx];
                if cp.normal_mass <= 0.0 {
                    return;
                }
                let ra = a.q * cp.local_ra;
                let rb = b.q * cp.local_rb;
                let sep = cp.base_sep + cp.n.dot((a.dp + ra - cp.ra0) - (b.dp + rb - cp.rb0));
                let eff_sep = if sep < 0.0 {
                    (sep + self.slop).min(0.0)
                } else {
                    sep
                };
                let vn = cp.normal_speed(a, b);

                let delta = if eff_sep > 0.0 {
                    // Speculative contact: rigid closing barrier (zero softness compliance).
                    if use_bias {
                        -cp.normal_mass * (vn + eff_sep * inv_h)
                    } else if cp.normal_impulse > 0.0 {
                        -cp.normal_mass * vn
                    } else {
                        return;
                    }
                } else if use_bias {
                    let bias = (-self.softness.bias_rate * eff_sep).min(self.contact_speed);
                    self.softness.mass_scale * cp.normal_mass * (bias - vn)
                        - self.softness.impulse_scale * cp.normal_impulse
                } else {
                    cp.normal_mass * (-vn)
                };

                let next = (cp.normal_impulse + delta).max(0.0);
                let applied = next - cp.normal_impulse;
                cp.normal_impulse = next;

                if applied != 0.0 {
                    a.apply_axis_impulse(cp.n, cp.ia_n, applied, 1.0);
                    b.apply_axis_impulse(cp.n, cp.ib_n, applied, -1.0);
                }

                if next > 0.0 || sep <= MARGIN {
                    cp.touched = true;
                }
            };

            for i in 0..self.count {
                solve_normal(i, a, b);
            }
            if self.count > 1 {
                for i in (0..(self.count - 1)).rev() {
                    solve_normal(i, a, b);
                }
            }
        }

        // Pass 2: coupled 2D Coulomb disk friction across all manifold points.
        if self.friction <= 0.0 {
            return;
        }
        if flat_locked {
            // Solve one manifold-center 2D Coulomb friction block using the
            // total normal impulse across all coplanar points. Because both
            // bodies have zero inverse inertia, evaluating slip at the weighted
            // contact center avoids opposite-corner cancellation on spinning
            // turntables and distributes the solved impulse proportionally.
            let t0 = self.points[0].t;
            let u0 = self.points[0].u;
            let has_u = self.points[0].tangent_inv[2] != 0.0
                || self.points[0].tangent_inv[1] != 0.0;
            let mut total_jn = 0.0;
            let mut ra_sum = V::ZERO;
            let mut rb_sum = V::ZERO;
            let mut jt_sum = 0.0;
            let mut ju_sum = 0.0;
            for i in 0..self.count {
                let cp = &self.points[i];
                let tw = cp.t * cp.tangent_impulse[0] + cp.u * cp.tangent_impulse[1];
                jt_sum += tw.dot(t0);
                if has_u {
                    ju_sum += tw.dot(u0);
                }
                if cp.normal_mass > 0.0 && cp.normal_impulse > 0.0 {
                    total_jn += cp.normal_impulse;
                    ra_sum += (a.q * cp.local_ra) * cp.normal_impulse;
                    rb_sum += (b.q * cp.local_rb) * cp.normal_impulse;
                }
            }
            if total_jn > 0.0 {
                let inv_jn = 1.0 / total_jn;
                let ra_c = ra_sum * inv_jn;
                let rb_c = rb_sum * inv_jn;
                let v_rel = (a.v + a.w.cross(ra_c)) - (b.v + b.w.cross(rb_c));
                let vt = t0.dot(v_rel);
                let vu = if has_u { u0.dot(v_rel) } else { 0.0 };
                let m_sum = (if a.dynamic { a.mass_inv } else { 0.0 })
                    + (if b.dynamic { b.mass_inv } else { 0.0 });
                let m_eff = if m_sum > 1e-14 { 1.0 / m_sum } else { 0.0 };
                let mut next_t = jt_sum - m_eff * vt;
                let mut next_u = if has_u { ju_sum - m_eff * vu } else { 0.0 };
                let limit = total_jn * self.friction;
                let norm_sq = next_t * next_t + next_u * next_u;
                if norm_sq > limit * limit {
                    let scale = limit / norm_sq.sqrt();
                    next_t *= scale;
                    next_u *= scale;
                }
                let dt_j = next_t - jt_sum;
                let du_j = next_u - ju_sum;
                if dt_j != 0.0 {
                    a.apply_axis_impulse(t0, V::ZERO, dt_j, 1.0);
                    b.apply_axis_impulse(t0, V::ZERO, dt_j, -1.0);
                }
                if du_j != 0.0 {
                    a.apply_axis_impulse(u0, V::ZERO, du_j, 1.0);
                    b.apply_axis_impulse(u0, V::ZERO, du_j, -1.0);
                }
                let total_tw = t0 * next_t + u0 * next_u;
                for i in 0..self.count {
                    let cp = &mut self.points[i];
                    if cp.normal_mass > 0.0 && cp.normal_impulse > 0.0 {
                        let w_i = cp.normal_impulse * inv_jn;
                        let pt_tw = total_tw * w_i;
                        cp.tangent_impulse = [
                            pt_tw.dot(cp.t),
                            if has_u { pt_tw.dot(cp.u) } else { 0.0 },
                        ];
                    } else {
                        cp.tangent_impulse = [0.0; 2];
                    }
                }
            } else if jt_sum != 0.0 || ju_sum != 0.0 {
                if jt_sum != 0.0 {
                    a.apply_axis_impulse(t0, V::ZERO, -jt_sum, 1.0);
                    b.apply_axis_impulse(t0, V::ZERO, -jt_sum, -1.0);
                }
                if ju_sum != 0.0 {
                    a.apply_axis_impulse(u0, V::ZERO, -ju_sum, 1.0);
                    b.apply_axis_impulse(u0, V::ZERO, -ju_sum, -1.0);
                }
                for i in 0..self.count {
                    self.points[i].tangent_impulse = [0.0; 2];
                }
            }
            return;
        }
        for i in 0..self.count {
            let cp = &mut self.points[i];
            if cp.normal_mass <= 0.0 {
                continue;
            }
            if cp.normal_impulse > 0.0 {
                let [aa, ab, bb] = cp.tangent_inv;
                let vt = cp.t.dot(a.v - b.v) + cp.ra_t.dot(a.w) - cp.rb_t.dot(b.w);
                let has_u = bb != 0.0 || ab != 0.0;
                let vu = if has_u {
                    cp.u.dot(a.v - b.v) + cp.ra_u.dot(a.w) - cp.rb_u.dot(b.w)
                } else {
                    0.0
                };
                let mut next_t = cp.tangent_impulse[0] - aa * vt - ab * vu;
                let mut next_u = if has_u {
                    cp.tangent_impulse[1] - ab * vt - bb * vu
                } else {
                    0.0
                };
                let limit = cp.normal_impulse * self.friction;
                let norm_sq = next_t * next_t + next_u * next_u;
                if norm_sq > limit * limit {
                    let scale = limit / norm_sq.sqrt();
                    next_t *= scale;
                    next_u *= scale;
                }
                let dt_j = next_t - cp.tangent_impulse[0];
                let du_j = next_u - cp.tangent_impulse[1];
                cp.tangent_impulse = [next_t, next_u];
                if dt_j != 0.0 {
                    a.apply_axis_impulse(cp.t, cp.ia_t, dt_j, 1.0);
                    b.apply_axis_impulse(cp.t, cp.ib_t, dt_j, -1.0);
                }
                if du_j != 0.0 {
                    a.apply_axis_impulse(cp.u, cp.ia_u, du_j, 1.0);
                    b.apply_axis_impulse(cp.u, cp.ib_u, du_j, -1.0);
                }
            } else if cp.tangent_impulse[0] != 0.0 || cp.tangent_impulse[1] != 0.0 {
                // Normal impulse dropped to zero: remove any lingering
                // warm-started or previous-iteration tangential impulse.
                let dt_j = -cp.tangent_impulse[0];
                let du_j = -cp.tangent_impulse[1];
                cp.tangent_impulse = [0.0; 2];
                if dt_j != 0.0 {
                    a.apply_axis_impulse(cp.t, cp.ia_t, dt_j, 1.0);
                    b.apply_axis_impulse(cp.t, cp.ib_t, dt_j, -1.0);
                }
                if du_j != 0.0 {
                    a.apply_axis_impulse(cp.u, cp.ia_u, du_j, 1.0);
                    b.apply_axis_impulse(cp.u, cp.ib_u, du_j, -1.0);
                }
            }
        }

        // Pass 3: gentle torsional (drilling) friction and rolling resistance
        // for 3D single-point curved contacts so spinning or gently rocking
        // spheres dissipate finite-patch torque and settle to sleep.
        if self.count == 1 && a.plane.is_none() && b.plane.is_none() {
            let cp = &mut self.points[0];
            if cp.normal_impulse > 0.0
                && (a.inv_inertia != Mat::ZERO || b.inv_inertia != Mat::ZERO)
            {
                let ra_len = (a.q * cp.local_ra).length();
                let rb_len = (b.q * cp.local_rb).length();
                let arm = if a.dynamic && b.dynamic {
                    ra_len.min(rb_len)
                } else if a.dynamic {
                    ra_len
                } else {
                    rb_len
                }
                .min(1.0);
                if arm > 1e-6 {
                    let ia = if a.dynamic { a.inv_inertia } else { Mat::ZERO };
                    let ib = if b.dynamic { b.inv_inertia } else { Mat::ZERO };
                    let i_sum = ia + ib;
                    let base_torque = self.friction * cp.normal_impulse * arm;

                    // Twist (drilling) friction about the contact normal `n`.
                    let k_n = cp.n.dot(i_sum * cp.n);
                    if k_n > 1e-14 {
                        let wn = cp.n.dot(a.w - b.w);
                        let limit_twist = TWIST_FRICTION_RATIO * base_torque;
                        let next = (cp.twist_impulse - wn / k_n).clamp(-limit_twist, limit_twist);
                        let dj = next - cp.twist_impulse;
                        cp.twist_impulse = next;
                        if dj.abs() >= 1e-14 {
                            if a.dynamic {
                                a.w += (ia * cp.n) * dj;
                                a.woken = true;
                            }
                            if b.dynamic {
                                b.w -= (ib * cp.n) * dj;
                                b.woken = true;
                            }
                        }
                    }

                    // Rolling resistance about `(t, u)` perpendicular to `n`.
                    let it = i_sum * cp.t;
                    let iu = i_sum * cp.u;
                    let k_tt = cp.t.dot(it);
                    let k_uu = cp.u.dot(iu);
                    let k_tu = cp.t.dot(iu);
                    let det = k_tt * k_uu - k_tu * k_tu;
                    let (aa, ab, bb) = if det > 1e-24 {
                        (k_uu / det, -k_tu / det, k_tt / det)
                    } else {
                        (
                            if k_tt > 1e-14 { 1.0 / k_tt } else { 0.0 },
                            0.0,
                            if k_uu > 1e-14 { 1.0 / k_uu } else { 0.0 },
                        )
                    };
                    let dw = a.w - b.w;
                    let wt = cp.t.dot(dw);
                    let wu = cp.u.dot(dw);
                    let mut next_rt = cp.roll_impulse[0] - (aa * wt + ab * wu);
                    let mut next_ru = cp.roll_impulse[1] - (ab * wt + bb * wu);
                    let limit_roll = ROLL_FRICTION_RATIO * base_torque;
                    let norm_sq = next_rt * next_rt + next_ru * next_ru;
                    if norm_sq > limit_roll * limit_roll {
                        let scale = limit_roll / norm_sq.sqrt();
                        next_rt *= scale;
                        next_ru *= scale;
                    }
                    let dt_r = next_rt - cp.roll_impulse[0];
                    let du_r = next_ru - cp.roll_impulse[1];
                    cp.roll_impulse = [next_rt, next_ru];
                    let ang = cp.t * dt_r + cp.u * du_r;
                    if ang.length_squared() >= 1e-28 {
                        if a.dynamic {
                            a.w += ia * ang;
                            a.woken = true;
                        }
                        if b.dynamic {
                            b.w -= ib * ang;
                            b.woken = true;
                        }
                    }
                }
            }
        }
    }

    /// Apply post-relaxation restitution once per impact on points whose
    /// initial closing speed exceeded `BOUNCE_SPEED` and which generated
    /// positive normal impulse.
    pub(super) fn apply_restitution(&mut self, bodies: &mut [SolverBody]) {
        if self.restitution <= 0.0 {
            return;
        }
        let (a, b) = pair_mut(bodies, self.pair);
        if !a.dynamic && !b.dynamic {
            return;
        }
        for i in 0..self.count {
            let cp = &mut self.points[i];
            if cp.bounced
                || cp.initial_vn >= -BOUNCE_SPEED
                || cp.normal_impulse <= 0.0
                || cp.normal_mass <= 0.0
            {
                continue;
            }
            let vn = cp.normal_speed(a, b);
            let target = -self.restitution * cp.initial_vn;
            if vn < target {
                let delta = cp.normal_mass * (target - vn);
                if delta > 0.0 {
                    a.apply_axis_impulse(cp.n, cp.ia_n, delta, 1.0);
                    b.apply_axis_impulse(cp.n, cp.ib_n, delta, -1.0);
                    cp.normal_impulse += delta;
                }
            }
            cp.bounced = true;
        }
    }

    /// Accumulate this substep's solved normal impulses into per-tick event
    /// totals for `ContactEvent.impulse` reporting.
    pub(super) fn record_substep_impulse(&mut self) {
        for i in 0..self.count {
            let cp = &mut self.points[i];
            cp.accumulated_event_impulse += cp.normal_impulse;
            let [t0, t1] = cp.tangent_impulse;
            cp.accumulated_tangent_impulse += (t0 * t0 + t1 * t1).sqrt();
        }
    }

    /// Total normal impulse delivered across all substeps of this tick.
    pub(super) fn total_event_impulse(&self) -> f64 {
        self.points[..self.count]
            .iter()
            .map(|cp| cp.accumulated_event_impulse)
            .sum()
    }

    /// Total tangential friction impulse magnitude delivered across all substeps of this tick.
    pub(super) fn total_tangent_impulse(&self) -> f64 {
        self.points[..self.count]
            .iter()
            .map(|cp| cp.accumulated_tangent_impulse)
            .sum()
    }

    /// Returns `true` if at least one point actually touched during the tick
    /// (as opposed to a speculative-only near miss).
    pub(super) fn any_touched(&self) -> bool {
        self.points[..self.count].iter().any(|cp| cp.touched)
    }

    /// Export touching points to a serializable [`CachedManifold`] for next
    /// tick's warm-start cache and deterministic checkpoints.
    pub(super) fn export_manifold(
        &self,
        a_id: &str,
        b_id: &str,
        a: &SolverBody,
        b: &SolverBody,
    ) -> Option<CachedManifold> {
        if !a.dynamic && !b.dynamic {
            return None;
        }
        let plane = a.plane.or(b.plane);
        let mut exported = Vec::with_capacity(self.count);
        let mut best_normal = V::ZERO;
        let mut best_sep = f64::INFINITY;

        for cp in &self.points[..self.count] {
            if !cp.touched
                || (cp.normal_impulse <= 0.0 && cp.base_sep > MARGIN)
                || !cp.normal_impulse.is_finite()
                || cp.normal_impulse < 0.0
                || !cp.tangent_impulse[0].is_finite()
                || !cp.tangent_impulse[1].is_finite()
                || !cp.local_a.is_finite()
                || !cp.local_b.is_finite()
            {
                continue;
            }
            let local_a = arr(cp.local_a);
            let local_b = arr(cp.local_b);
            if !bounded(local_a, 2.0 * MAX_POSITION) || !bounded(local_b, 2.0 * MAX_POSITION) {
                continue;
            }
            let normal_impulse = zero(cp.normal_impulse as f32);
            if !normal_impulse.is_finite() || normal_impulse < 0.0 {
                continue;
            }
            let mut tw = cp.t * cp.tangent_impulse[0] + cp.u * cp.tangent_impulse[1];
            if let Some(plane) = plane {
                tw = plane.project(tw);
            }
            let tangent_impulse = arr(tw);
            if !tangent_impulse.iter().all(|v| v.is_finite()) {
                continue;
            }
            if cp.base_sep < best_sep {
                best_sep = cp.base_sep;
                best_normal = cp.n;
            }
            exported.push(CachedPoint {
                local_a,
                local_b,
                feature: cp.feature,
                normal_impulse,
                tangent_impulse,
            });
        }

        if exported.is_empty() {
            return None;
        }
        if let Some(plane) = plane {
            best_normal = plane.project(best_normal).try_normalize().unwrap_or(V::X);
        } else {
            best_normal = best_normal.try_normalize().unwrap_or(V::Y);
        }
        let normal = arr(best_normal);
        if !(0.999..=1.001).contains(&vec(normal).length_squared()) {
            return None;
        }
        Some(CachedManifold {
            a: a_id.to_owned(),
            b: b_id.to_owned(),
            normal,
            points: exported,
        })
    }

    /// Deepest touched contact witness for `ContactEvent` observation reporting.
    /// Return the deepest touched contact along with its feature metadata and
    /// pre-solve closing and tangential relative speeds.
    pub(super) fn deepest_touched_detail(
        &self,
        bodies: &[SolverBody],
    ) -> Option<(geometry::Contact, geometry::Feature, f64, f64)> {
        let a = &bodies[self.pair.0 as usize];
        let b = &bodies[self.pair.1 as usize];
        let a_orig = a.origin();
        let b_orig = b.origin();
        let mut best: Option<(geometry::Contact, geometry::Feature, f64, f64)> = None;
        for cp in &self.points[..self.count] {
            if !cp.touched {
                continue;
            }
            let ra = a.q * cp.local_ra;
            let rb = b.q * cp.local_rb;
            let sep_end = cp.base_sep + cp.n.dot((a.dp + ra - cp.ra0) - (b.dp + rb - cp.rb0));
            let gap = cp.base_sep.min(sep_end);
            if best.is_none_or(|(old, ..)| gap < old.gap) {
                let pa = a_orig + a.q * cp.local_a;
                let pb = b_orig + b.q * cp.local_b;
                best = Some((
                    geometry::Contact {
                        p: 0.5 * (pa + pb),
                        n: cp.n,
                        gap,
                    },
                    cp.feature_info,
                    (-cp.initial_vn).max(0.0),
                    cp.initial_vt.max(0.0),
                ));
            }
        }
        best
    }

    #[allow(dead_code)]
    pub(super) fn deepest_touched(&self, bodies: &[SolverBody]) -> Option<geometry::Contact> {
        self.deepest_touched_detail(bodies).map(|(c, ..)| c)
    }

    /// Report support contacts where `cp.touched && vn <= 0.10`, invoking
    /// `mark(body_global, support_global, normal_toward_body)` for both sides.
    pub(super) fn check_supports(
        &self,
        bodies: &[SolverBody],
        mut mark: impl FnMut(usize, usize, V),
    ) {
        let a = &bodies[self.pair.0 as usize];
        let b = &bodies[self.pair.1 as usize];
        for cp in &self.points[..self.count] {
            if !cp.touched {
                continue;
            }
            if cp.normal_speed(a, b) <= SUPPORT_MAX_VN {
                mark(self.global_pair.0, self.global_pair.1, cp.n);
                mark(self.global_pair.1, self.global_pair.0, -cp.n);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::physics::geometry::{Collider, Contact, Feature};

    /// Lightweight rigid body descriptor used to drive multi-tick Soft Step
    /// unit tests directly against `ContactConstraint` + `geometry::contacts_in`.
    struct TestBody {
        id: String,
        shape: Shape,
        body: SolverBody,
        local_inv_inertia: V,
        friction: f64,
        restitution: f64,
    }

    impl TestBody {
        fn dynamic_box(
            id: &str,
            half: [f32; 3],
            mass: f64,
            pos: V,
            q: Q,
            friction: f64,
            restitution: f64,
            plane: Option<Plane>,
            lock_rotation: bool,
        ) -> Self {
            let hx = 2.0 * f64::from(half[0]);
            let hy = 2.0 * f64::from(half[1]);
            let hz = 2.0 * f64::from(half[2]);
            let local_inv_inertia = if lock_rotation {
                V::ZERO
            } else if let Some(p) = plane {
                let b = Body {
                    mass: mass as f32,
                    shape: Shape::Box { half_extents: half },
                    ..Default::default()
                };
                p.normal() / p.moment(&b)
            } else {
                let ix = mass * (hy * hy + hz * hz) / 12.0;
                let iy = mass * (hx * hx + hz * hz) / 12.0;
                let iz = mass * (hx * hx + hy * hy) / 12.0;
                dvec3(1.0 / ix, 1.0 / iy, 1.0 / iz)
            };
            let inv_inertia = Self::world_inv_inertia(q, local_inv_inertia, plane);
            Self {
                id: id.to_owned(),
                shape: Shape::Box { half_extents: half },
                body: SolverBody {
                    v: V::ZERO,
                    w: V::ZERO,
                    dp: V::ZERO,
                    p0: pos,
                    q,
                    q0: q,
                    mass_inv: 1.0 / mass,
                    inv_inertia,
                    com: V::ZERO,
                    plane,
                    up: V::Y,
                    global: 0,
                    dynamic: true,
                    sleeping: false,
                    woken: false,
                },
                local_inv_inertia,
                friction,
                restitution,
            }
        }

        fn dynamic_sphere(
            id: &str,
            radius: f32,
            mass: f64,
            pos: V,
            friction: f64,
            restitution: f64,
            plane: Option<Plane>,
        ) -> Self {
            let r = f64::from(radius);
            let local_inv_inertia = if let Some(p) = plane {
                let moment = 0.5 * mass * r * r;
                p.normal() / moment
            } else {
                let i = 0.4 * mass * r * r;
                V::splat(1.0 / i)
            };
            let inv_inertia = Self::world_inv_inertia(Q::IDENTITY, local_inv_inertia, plane);
            Self {
                id: id.to_owned(),
                shape: Shape::Sphere { radius },
                body: SolverBody {
                    v: V::ZERO,
                    w: V::ZERO,
                    dp: V::ZERO,
                    p0: pos,
                    q: Q::IDENTITY,
                    q0: Q::IDENTITY,
                    mass_inv: 1.0 / mass,
                    inv_inertia,
                    com: V::ZERO,
                    plane,
                    up: V::Y,
                    global: 0,
                    dynamic: true,
                    sleeping: false,
                    woken: false,
                },
                local_inv_inertia,
                friction,
                restitution,
            }
        }

        fn static_box(
            id: &str,
            half: [f32; 3],
            pos: V,
            q: Q,
            friction: f64,
            restitution: f64,
            plane: Option<Plane>,
        ) -> Self {
            Self {
                id: id.to_owned(),
                shape: Shape::Box { half_extents: half },
                body: SolverBody {
                    v: V::ZERO,
                    w: V::ZERO,
                    dp: V::ZERO,
                    p0: pos,
                    q,
                    q0: q,
                    mass_inv: 0.0,
                    inv_inertia: Mat::ZERO,
                    com: V::ZERO,
                    plane,
                    up: V::Y,
                    global: 0,
                    dynamic: false,
                    sleeping: false,
                    woken: false,
                },
                local_inv_inertia: V::ZERO,
                friction,
                restitution,
            }
        }

        fn world_inv_inertia(q: Q, local_inv: V, plane: Option<Plane>) -> Mat {
            if local_inv == V::ZERO {
                Mat::ZERO
            } else if plane.is_some() {
                Mat::from_diagonal(local_inv)
            } else {
                let r = Mat::from_quat(q);
                r * Mat::from_diagonal(local_inv) * r.transpose()
            }
        }

        fn collider(&self) -> Collider<'_> {
            Collider {
                shape: &self.shape,
                tree: None,
                hull: None,
                p: self.body.origin(),
                q: self.body.q,
            }
        }
    }

    struct SimParams {
        gravity: V,
        dt: f64,
        substeps: usize,
        iterations: usize,
        relax_iterations: usize,
        hertz: f64,
        damping_ratio: f64,
        contact_speed: f64,
        speculative_distance: f64,
        warm_scale: f64,
        plane: Option<Plane>,
    }

    impl Default for SimParams {
        fn default() -> Self {
            Self {
                gravity: dvec3(0.0, -9.81, 0.0),
                dt: 1.0 / 60.0,
                substeps: 4,
                iterations: 4,
                relax_iterations: 1,
                hertz: f64::from(DEFAULT_CONTACT_HERTZ),
                damping_ratio: f64::from(DEFAULT_CONTACT_DAMPING_RATIO),
                contact_speed: f64::from(DEFAULT_CONTACT_SPEED),
                speculative_distance: f64::from(DEFAULT_SPECULATIVE_DISTANCE),
                warm_scale: 1.0,
                plane: None,
            }
        }
    }

    /// Face-biased 3D OBB-OBB SAT + Sutherland-Hodgman clipping for stack tests.
    /// Avoids the pre-existing `polygons.rs` `1e-10` edge-axis tiebreaker that
    /// collapses 4-corner stacked face patches to 1 edge point under sub-degree
    /// tilts and millimetre soft-constraint overlaps.
    fn obb_face_contacts(
        pa: V,
        qa: Q,
        ha: V,
        pb: V,
        qb: Q,
        hb: V,
        margin: f64,
    ) -> Vec<(Contact, Feature)> {
        let ax_a = [qa * V::X, qa * V::Y, qa * V::Z];
        let ax_b = [qb * V::X, qb * V::Y, qb * V::Z];
        let rad = |ax: [V; 3], h: V, n: V| {
            h.x * ax[0].dot(n).abs() + h.y * ax[1].dot(n).abs() + h.z * ax[2].dot(n).abs()
        };
        let mut best_gap = f64::NEG_INFINITY;
        let mut best_n = V::Y;
        let mut ref_is_a = true;
        for (is_a, axes) in [(true, ax_a), (false, ax_b)] {
            for axis in axes {
                let d = (pa - pb).dot(axis);
                let n = if d >= 0.0 { axis } else { -axis };
                let gap = d.abs() - rad(ax_a, ha, n) - rad(ax_b, hb, n);
                if gap > best_gap + 1e-10 {
                    best_gap = gap;
                    best_n = n;
                    ref_is_a = is_a;
                }
            }
        }
        if best_gap > margin {
            return Vec::new();
        }
        let face_poly = |p: V, ax: [V; 3], h: V, dir: V| -> [V; 4] {
            let mut idx = 0;
            for j in 1..3 {
                if dir.dot(ax[j]).abs() > dir.dot(ax[idx]).abs() {
                    idx = j;
                }
            }
            let u = (idx + 1) % 3;
            let v = (idx + 2) % 3;
            let c = p + ax[idx] * (h[idx] * dir.dot(ax[idx]).signum());
            let du = ax[u] * h[u];
            let dv = ax[v] * h[v];
            [c - du - dv, c + du - dv, c + du + dv, c - du + dv]
        };
        let (ref_pts, side, inc_pts) = if ref_is_a {
            (
                face_poly(pa, ax_a, ha, -best_n),
                -best_n,
                face_poly(pb, ax_b, hb, best_n),
            )
        } else {
            (
                face_poly(pb, ax_b, hb, best_n),
                best_n,
                face_poly(pa, ax_a, ha, -best_n),
            )
        };
        // Clip incident quad against the 4 side planes of the reference face.
        let mut poly: Vec<V> = inc_pts.to_vec();
        let ref_center = (ref_pts[0] + ref_pts[1] + ref_pts[2] + ref_pts[3]) * 0.25;
        for i in 0..4 {
            let a0 = ref_pts[i];
            let a1 = ref_pts[(i + 1) % 4];
            let mut inward = side.cross(a1 - a0);
            if inward.dot(ref_center - a0) < 0.0 {
                inward = -inward;
            }
            let len = inward.length();
            if len < 1e-12 {
                continue;
            }
            inward /= len;
            let mut next = Vec::with_capacity(poly.len() + 1);
            for k in 0..poly.len() {
                let p0 = poly[k];
                let p1 = poly[(k + 1) % poly.len()];
                let d0 = (p0 - a0).dot(inward);
                let d1 = (p1 - a0).dot(inward);
                if d0 >= -1e-9 {
                    next.push(p0);
                }
                if (d0 >= -1e-9) != (d1 >= -1e-9) {
                    let t = (d0 / (d0 - d1)).clamp(0.0, 1.0);
                    next.push(p0 + (p1 - p0) * t);
                }
            }
            poly = next;
            if poly.is_empty() {
                break;
            }
        }
        let mut out: Vec<Contact> = Vec::new();
        for v in poly {
            let gap = (v - ref_pts[0]).dot(side);
            if gap > margin {
                continue;
            }
            let c = Contact {
                p: v - side * (0.5 * gap),
                n: best_n,
                gap,
            };
            if let Some(old) = out
                .iter_mut()
                .find(|old| old.p.distance_squared(c.p) < 1e-10)
            {
                if c.gap < old.gap {
                    *old = c;
                }
                continue;
            }
            if out.len() < 4 {
                out.push(c);
            } else {
                let score = |pts: [Contact; 4]| {
                    let p = pts.map(|x| x.p);
                    let deepest = pts.iter().fold(f64::INFINITY, |d, x| d.min(x.gap));
                    let area = (p[1] - p[0]).cross(p[3] - p[2]).length_squared()
                        + (p[2] - p[0]).cross(p[3] - p[1]).length_squared()
                        + (p[3] - p[0]).cross(p[2] - p[1]).length_squared();
                    let spread: f64 = p
                        .iter()
                        .map(|&x| p.iter().map(|&y| x.distance_squared(y)).sum::<f64>())
                        .sum();
                    (-deepest, area, spread)
                };
                let cur = [out[0], out[1], out[2], out[3]];
                let mut best = cur;
                let mut best_s = score(cur);
                for slot in 0..4 {
                    let mut cand = cur;
                    cand[slot] = c;
                    let s = score(cand);
                    if s > best_s {
                        best = cand;
                        best_s = s;
                    }
                }
                out.copy_from_slice(&best);
            }
        }
        out.into_iter().map(|c| (c, Feature::NONE)).collect()
    }

    /// Run one full Box3D Soft Step tick across all colliding pairs with
    /// per-point manifold warm-starting carried across ticks.
    fn step_tick(
        items: &mut [TestBody],
        cache: &mut BTreeMap<(String, String), CachedManifold>,
        params: &SimParams,
    ) -> Vec<ContactConstraint> {
        step_tick_with_mode(items, cache, params, false)
    }

    fn step_tick_with_mode(
        items: &mut [TestBody],
        cache: &mut BTreeMap<(String, String), CachedManifold>,
        params: &SimParams,
        use_face_biased_obb: bool,
    ) -> Vec<ContactConstraint> {
        let h = params.dt / params.substeps as f64;
        let inv_h = 1.0 / h;
        for (idx, item) in items.iter_mut().enumerate() {
            item.body.global = idx as u32;
            item.body.p0 = item.body.com_pos();
            item.body.dp = V::ZERO;
            item.body.q0 = item.body.q;
            item.body.woken = false;
            item.body.inv_inertia =
                TestBody::world_inv_inertia(item.body.q, item.local_inv_inertia, params.plane);
        }

        let mut constraints = Vec::new();
        for i in 0..items.len() {
            for j in (i + 1)..items.len() {
                if !items[i].body.dynamic && !items[j].body.dynamic {
                    continue;
                }
                let friction = (items[i].friction * items[j].friction).sqrt();
                let restitution = items[i].restitution.max(items[j].restitution);
                let key = (items[i].id.clone(), items[j].id.clone());
                let cached = cache.get(&key);
                let seen_index = constraints.len() as u32;

                if use_face_biased_obb {
                    if let (
                        Shape::Box { half_extents: ha },
                        Shape::Box { half_extents: hb },
                    ) = (&items[i].shape, &items[j].shape)
                    {
                        let list = obb_face_contacts(
                            items[i].body.origin(),
                            items[i].body.q,
                            vec(*ha),
                            items[j].body.origin(),
                            items[j].body.q,
                            vec(*hb),
                            params.speculative_distance,
                        );
                        if list.is_empty() {
                            continue;
                        }
                        let cs: Vec<Contact> = list.iter().map(|&(c, _)| c).collect();
                        let fs: Vec<Feature> = list.iter().map(|&(_, f)| f).collect();
                        constraints.push(ContactConstraint::prepare_contacts(
                            (i as u32, j as u32),
                            (i, j),
                            seen_index,
                            &items[i].body,
                            &items[j].body,
                            &cs,
                            &fs,
                            friction,
                            restitution,
                            params.hertz,
                            params.damping_ratio,
                            params.contact_speed,
                            SLOP,
                            h,
                            cached,
                        ));
                        continue;
                    }
                }

                let patch = geometry::contacts_in(
                    items[i].collider(),
                    items[j].collider(),
                    params.speculative_distance,
                    params.plane,
                );
                if patch.contacts().is_empty() {
                    continue;
                }
                constraints.push(ContactConstraint::prepare(
                    (i as u32, j as u32),
                    (i, j),
                    seen_index,
                    &items[i].body,
                    &items[j].body,
                    &patch,
                    friction,
                    restitution,
                    params.hertz,
                    params.damping_ratio,
                    params.contact_speed,
                    SLOP,
                    h,
                    cached,
                ));
            }
        }

        let mut solver_bodies: Vec<SolverBody> = items.iter().map(|t| t.body).collect();
        let local_invs: Vec<V> = items.iter().map(|t| t.local_inv_inertia).collect();

        for s in 0..params.substeps {
            // 1. Velocity kick (gravity)
            for b in &mut solver_bodies {
                if b.dynamic && !b.sleeping {
                    b.v += params.gravity * h;
                }
            }
            // 2. Refresh Jacobians after prior substep rotations
            if s > 0 {
                for c in &mut constraints {
                    let (i, j) = (c.pair.0 as usize, c.pair.1 as usize);
                    c.refresh_jacobians(&solver_bodies[i], &solver_bodies[j]);
                }
            }
            // 3. Warm start
            for c in &mut constraints {
                c.warm_start(&mut solver_bodies, params.warm_scale);
            }
            // 4. Biased velocity solve (TGS_Soft)
            for _ in 0..params.iterations {
                for c in &mut constraints {
                    c.solve(&mut solver_bodies, inv_h, true);
                }
            }
            // 5. Integrate positions and orientations
            for (b, &loc_inv) in solver_bodies.iter_mut().zip(&local_invs) {
                if b.dynamic && !b.sleeping {
                    b.dp += b.v * h;
                    if b.w != V::ZERO {
                        b.q = (Q::from_scaled_axis(b.w * h) * b.q).normalize();
                        b.inv_inertia = TestBody::world_inv_inertia(b.q, loc_inv, params.plane);
                    }
                }
            }
            // 6. Bias-free velocity relaxation
            for _ in 0..params.relax_iterations {
                for c in &mut constraints {
                    c.solve(&mut solver_bodies, inv_h, false);
                }
            }
            // 7. Post-relaxation restitution
            for c in &mut constraints {
                c.apply_restitution(&mut solver_bodies);
            }
            // 8. Accumulate event impulses
            for c in &mut constraints {
                c.record_substep_impulse();
            }
        }

        for (item, sb) in items.iter_mut().zip(&solver_bodies) {
            item.body = *sb;
        }

        cache.clear();
        for c in &constraints {
            let (i, j) = (c.pair.0 as usize, c.pair.1 as usize);
            if let Some(m) = c.export_manifold(&items[i].id, &items[j].id, &solver_bodies[i], &solver_bodies[j]) {
                cache.insert((items[i].id.clone(), items[j].id.clone()), m);
            }
        }

        constraints
    }

    #[test]
    fn falling_box_lands_and_settles_with_zero_bounce() {
        let mut bodies = vec![
            TestBody::dynamic_box(
                "box",
                [0.5, 0.5, 0.5],
                1.0,
                dvec3(0.0, 2.0, 0.0),
                Q::IDENTITY,
                0.6,
                0.0,
                None,
                false,
            ),
            TestBody::static_box(
                "floor",
                [5.0, 0.5, 5.0],
                dvec3(0.0, -0.5, 0.0),
                Q::IDENTITY,
                0.6,
                0.0,
                None,
            ),
        ];
        let mut cache = BTreeMap::new();
        let params = SimParams::default();
        let mut max_upward_after_hit = 0.0f64;
        let mut hit = false;

        for _ in 0..180 {
            let cs = step_tick(&mut bodies, &mut cache, &params);
            if cs.iter().any(|c| c.any_touched()) {
                hit = true;
            }
            if hit {
                max_upward_after_hit = max_upward_after_hit.max(bodies[0].body.v.y);
            }
        }

        assert!(hit, "box must contact the floor");
        assert!(
            max_upward_after_hit < 0.05,
            "zero-restitution box bounced upward at {max_upward_after_hit} m/s"
        );
        let final_pos = bodies[0].body.com_pos();
        assert!(
            (final_pos.y - 0.5).abs() < 0.002,
            "resting box y={} expected ~0.5",
            final_pos.y
        );
        assert!(
            bodies[0].body.v.length() < 1e-4,
            "resting box velocity {:?} did not settle",
            bodies[0].body.v
        );
        assert!(
            bodies[0].body.w.length() < 1e-4,
            "resting box angular velocity {:?} did not settle",
            bodies[0].body.w
        );

        // Verify check_supports reports the floor supporting the box.
        let cs = step_tick(&mut bodies, &mut cache, &params);
        let sb: Vec<SolverBody> = bodies.iter().map(|b| b.body).collect();
        let mut box_supported = false;
        for c in &cs {
            c.check_supports(&sb, |who, by, n| {
                if who == 0 && by == 1 && n.y > 0.99 {
                    box_supported = true;
                }
            });
            // Expected tick normal impulse ~= m * g * dt = 9.81 / 60 = 0.1635 N*s
            assert!(
                (c.total_event_impulse() - 9.81 / 60.0).abs() < 1e-3,
                "tick event impulse={} expected ~{}",
                c.total_event_impulse(),
                9.81 / 60.0
            );
        }
        assert!(box_supported, "check_supports must report floor support");
    }

    #[test]
    fn bouncing_sphere_hits_exact_rebound_velocity() {
        // Place sphere just inside speculative distance moving down at -10 m/s
        // with zero gravity so rebound speed equals exactly 0.7 * 10 = 7.0 m/s.
        let mut bodies = vec![
            TestBody::dynamic_sphere(
                "ball",
                0.5,
                2.0,
                dvec3(0.0, 0.515, 0.0),
                0.0,
                0.7,
                None,
            ),
            TestBody::static_box(
                "floor",
                [5.0, 0.5, 5.0],
                dvec3(0.0, -0.5, 0.0),
                Q::IDENTITY,
                0.0,
                0.0,
                None,
            ),
        ];
        bodies[0].body.v = dvec3(0.0, -10.0, 0.0);

        let params = SimParams {
            gravity: V::ZERO,
            substeps: 4,
            ..Default::default()
        };
        let mut cache = BTreeMap::new();
        let cs = step_tick(&mut bodies, &mut cache, &params);
        assert!(cs[0].any_touched());
        assert!(
            (bodies[0].body.v.y - 7.0).abs() < 1e-9,
            "rebound velocity={} expected 7.0",
            bodies[0].body.v.y
        );
        // Ball should also have separated cleanly above the floor on substeps 1..3.
        assert!(
            bodies[0].body.com_pos().y > 0.55,
            "ball should rebound upward, y={}",
            bodies[0].body.com_pos().y
        );
    }

    #[test]
    fn ten_box_vertical_stack_stays_rock_solid_240_ticks() {
        let mut bodies = Vec::with_capacity(11);
        for i in 0..10 {
            bodies.push(TestBody::dynamic_box(
                &format!("b{i:02}"),
                [0.5, 0.5, 0.5],
                1.0,
                dvec3(0.0, 0.5 + i as f64, 0.0),
                Q::IDENTITY,
                0.6,
                0.0,
                None,
                false,
            ));
        }
        bodies.push(TestBody::static_box(
            "floor",
            [10.0, 0.5, 10.0],
            dvec3(0.0, -0.5, 0.0),
            Q::IDENTITY,
            0.6,
            0.0,
            None,
        ));

        let mut cache = BTreeMap::new();
        let params = SimParams::default();

        for _ in 0..240 {
            step_tick_with_mode(&mut bodies, &mut cache, &params, true);
        }

        for i in 0..10 {
            let p = bodies[i].body.com_pos();
            let expected_y = 0.5 + i as f64;
            let lateral = (p.x * p.x + p.z * p.z).sqrt();
            assert!(
                lateral < 0.01,
                "box {i} drifted laterally by {lateral:.5} m (pos={p:?})"
            );
            assert!(
                (p.y - expected_y).abs() < 0.03,
                "box {i} y={:.5} expected ~{expected_y:.2}",
                p.y
            );
            assert!(
                bodies[i].body.v.length() < 0.01,
                "box {i} velocity {:?} still jittering",
                bodies[i].body.v
            );
            assert!(
                bodies[i].body.w.length() < 0.01,
                "box {i} angular velocity {:?} still jittering",
                bodies[i].body.w
            );
        }
    }

    #[test]
    fn hundred_to_one_mass_ratio_compression_and_stability() {
        // Test 1: Default Box3D parameters (30 Hz, zeta=10, 4 substeps) with
        // full 3D unlocked rotation: 100 kg cube on 1 kg cube on static floor.
        // Analytical Hooke's-law equilibrium:
        //   d_AB = slop + (1 + 100/1) * g / (2*pi*30)^2 ~= 0.02794 m (2.79 cm)
        //   d_BF = slop + (101/1)     * g / (2*pi*60)^2 ~= 0.00702 m (0.70 cm)
        //   total ~= 0.03496 m (3.50 cm)
        let run_case = |hertz: f64, lock_rotation: bool| -> (f64, f64, f64, f64) {
            let mut bodies = vec![
                TestBody::dynamic_box(
                    "heavy",
                    [0.5, 0.5, 0.5],
                    100.0,
                    dvec3(0.0, 1.5, 0.0),
                    Q::IDENTITY,
                    0.6,
                    0.0,
                    None,
                    lock_rotation,
                ),
                TestBody::dynamic_box(
                    "light",
                    [0.5, 0.5, 0.5],
                    1.0,
                    dvec3(0.0, 0.5, 0.0),
                    Q::IDENTITY,
                    0.6,
                    0.0,
                    None,
                    lock_rotation,
                ),
                TestBody::static_box(
                    "floor",
                    [10.0, 0.5, 10.0],
                    dvec3(0.0, -0.5, 0.0),
                    Q::IDENTITY,
                    0.6,
                    0.0,
                    None,
                ),
            ];
            let mut cache = BTreeMap::new();
            let params = SimParams {
                hertz,
                ..Default::default()
            };
            for _ in 0..240 {
                step_tick_with_mode(&mut bodies, &mut cache, &params, true);
            }
            let p_heavy = bodies[0].body.com_pos();
            let p_light = bodies[1].body.com_pos();
            let total_sag = 1.5 - p_heavy.y;
            let light_sag = 0.5 - p_light.y;
            let inter_pen = (p_light.y + 1.0) - p_heavy.y;
            let max_speed = bodies[0].body.v.length().max(bodies[1].body.v.length());
            let max_lateral = (p_heavy.x * p_heavy.x + p_heavy.z * p_heavy.z)
                .sqrt()
                .max((p_light.x * p_light.x + p_light.z * p_light.z).sqrt());
            assert!(
                max_lateral < 0.01,
                "100:1 stack toppled/drifted: lateral={max_lateral}"
            );
            assert!(
                max_speed < 0.005,
                "100:1 stack failed to settle: speed={max_speed}"
            );
            (total_sag, inter_pen, light_sag, max_speed)
        };

        // 1) Default 30 Hz, 3D unlocked: matches analytical TGS_Soft Hooke's law (~3.50 cm total).
        let (sag_30, inter_30, floor_30, _) = run_case(30.0, false);
        assert!(
            (inter_30 - 0.02794).abs() < 0.002,
            "30 Hz 3D unlocked inter-box compression={:.5} m (expected ~0.02794 m)",
            inter_30
        );
        assert!(
            (floor_30 - 0.00702).abs() < 0.001,
            "30 Hz 3D unlocked floor compression={:.5} m (expected ~0.00702 m)",
            floor_30
        );
        assert!(
            (sag_30 - 0.03496).abs() < 0.0025,
            "30 Hz 3D unlocked total sag={:.5} m (expected ~0.03496 m)",
            sag_30
        );

        // 2) Default 30 Hz, lock_rotation=true (4 parallel corner springs): < 1 cm total (~0.88 cm).
        let (sag_30_locked, _, _, _) = run_case(30.0, true);
        assert!(
            sag_30_locked < 0.01,
            "30 Hz lock_rotation total sag={:.5} m expected < 0.01 m",
            sag_30_locked
        );

        // 3) 60 Hz (at Nyquist cap 0.25 * 240 Hz), 3D unlocked: < 2 cm total (~1.40 cm).
        let (sag_60, _, _, _) = run_case(60.0, false);
        assert!(
            sag_60 < 0.02,
            "60 Hz 3D unlocked total sag={:.5} m expected < 0.02 m",
            sag_60
        );
    }

    #[test]
    fn static_friction_holds_body_on_30_degree_incline() {
        let angle = 30.0f64.to_radians();
        let ramp_q = Q::from_rotation_z(-angle);
        let ramp_n = ramp_q * V::Y;
        let ramp_t = ramp_q * V::X; // downhill direction (+x, -y)

        // Ramp top face sits at distance 0.5 along ramp_n from ramp center.
        let ramp_pos = V::ZERO;
        let box_start = ramp_pos + ramp_n * 1.0;

        // Case 1: mu = 0.8 > tan(30 deg) ~= 0.577 -> must hold without slipping.
        let mut hold = vec![
            TestBody::dynamic_box(
                "block",
                [0.5, 0.5, 0.5],
                2.0,
                box_start,
                ramp_q,
                0.8,
                0.0,
                None,
                false,
            ),
            TestBody::static_box(
                "ramp",
                [10.0, 0.5, 4.0],
                ramp_pos,
                ramp_q,
                0.8,
                0.0,
                None,
            ),
        ];
        let mut cache = BTreeMap::new();
        let params = SimParams::default();
        for _ in 0..240 {
            step_tick(&mut hold, &mut cache, &params);
        }
        let disp = hold[0].body.com_pos() - box_start;
        let slip = disp.dot(ramp_t).abs();
        assert!(
            slip < 0.005,
            "block slipped {slip:.5} m down 30 deg ramp with mu=0.8 (v={:?})",
            hold[0].body.v
        );
        assert!(
            hold[0].body.v.length() < 0.005,
            "block velocity {:?} not stationary on ramp",
            hold[0].body.v
        );

        // Case 2: mu = 0.3 < tan(30 deg) -> must slide downhill.
        // With rotation locked (k_tu = 0), coupled 2x2 disk friction matches
        // textbook analytical kinetic friction a = g*(sin 30 - 0.3*cos 30) ~= 2.356 m/s^2
        // (displacement over 1.0 s ~= 1.183 m).
        let mut slide_locked = vec![
            TestBody::dynamic_box(
                "block",
                [0.5, 0.5, 0.5],
                2.0,
                box_start,
                ramp_q,
                0.3,
                0.0,
                None,
                true,
            ),
            TestBody::static_box(
                "ramp",
                [10.0, 0.5, 4.0],
                ramp_pos,
                ramp_q,
                0.3,
                0.0,
                None,
            ),
        ];
        let mut slide_cache = BTreeMap::new();
        for _ in 0..60 {
            step_tick(&mut slide_locked, &mut slide_cache, &params);
        }
        let slid_locked = (slide_locked[0].body.com_pos() - box_start).dot(ramp_t);
        assert!(
            (slid_locked - 1.183).abs() < 0.02,
            "rotation-locked low-friction block slid {slid_locked:.4} m, expected ~1.183 m"
        );

        // With 3D unlocked rotation, coupled 2x2 corner cross-coupling
        // (k_tu / k_uu = 0.375) scales kinetic disk friction by cos(atan(0.375)) = 0.9363,
        // giving analytical displacement ~= 1.264 m with zero tumbling.
        let mut slide_free = vec![
            TestBody::dynamic_box(
                "block",
                [0.5, 0.5, 0.5],
                2.0,
                box_start,
                ramp_q,
                0.3,
                0.0,
                None,
                false,
            ),
            TestBody::static_box(
                "ramp",
                [10.0, 0.5, 4.0],
                ramp_pos,
                ramp_q,
                0.3,
                0.0,
                None,
            ),
        ];
        let mut slide_free_cache = BTreeMap::new();
        for _ in 0..60 {
            step_tick(&mut slide_free, &mut slide_free_cache, &params);
        }
        let slid_free = (slide_free[0].body.com_pos() - box_start).dot(ramp_t);
        assert!(
            (slid_free - 1.264).abs() < 0.02,
            "3D unlocked low-friction block slid {slid_free:.4} m, expected ~1.264 m"
        );
        assert!(
            slide_free[0].body.w.length() < 0.01,
            "sliding block should not tumble: w={:?}",
            slide_free[0].body.w
        );
    }

    #[test]
    fn speculative_contact_stops_fast_body_without_penetration() {
        // Fast sphere approaching floor: gap = +0.015 m, vn = -10 m/s, zero gravity.
        // Single-point speculative barrier stops right on the surface to machine precision.
        let mut sphere = vec![
            TestBody::dynamic_sphere(
                "ball",
                0.5,
                1.0,
                dvec3(0.0, 0.515, 0.0),
                0.5,
                0.0,
                None,
            ),
            TestBody::static_box(
                "floor",
                [5.0, 0.5, 5.0],
                dvec3(0.0, -0.5, 0.0),
                Q::IDENTITY,
                0.5,
                0.0,
                None,
            ),
        ];
        sphere[0].body.v = dvec3(0.0, -10.0, 0.0);

        let params = SimParams {
            gravity: V::ZERO,
            substeps: 4,
            ..Default::default()
        };
        let mut sphere_cache = BTreeMap::new();
        let sphere_cs = step_tick(&mut sphere, &mut sphere_cache, &params);
        assert!(sphere_cs[0].any_touched(), "speculative sphere contact must engage");
        assert!(
            (sphere[0].body.com_pos().y - 0.5).abs() < 1e-12,
            "fast sphere stopped at y={:.12}, expected 0.5",
            sphere[0].body.com_pos().y
        );
        assert!(
            sphere[0].body.v.y.abs() < 1e-12,
            "fast sphere still moving: vy={}",
            sphere[0].body.v.y
        );

        // Fast 4-corner box approaching floor: gap = +0.015 m, vn = -10 m/s, zero gravity.
        // Must stop right on the surface with zero penetration (within MARGIN skin).
        let mut bodies = vec![
            TestBody::dynamic_box(
                "fast",
                [0.5, 0.5, 0.5],
                1.0,
                dvec3(0.0, 0.515, 0.0),
                Q::IDENTITY,
                0.5,
                0.0,
                None,
                false,
            ),
            TestBody::static_box(
                "floor",
                [5.0, 0.5, 5.0],
                dvec3(0.0, -0.5, 0.0),
                Q::IDENTITY,
                0.5,
                0.0,
                None,
            ),
        ];
        bodies[0].body.v = dvec3(0.0, -10.0, 0.0);

        let mut cache = BTreeMap::new();
        let cs = step_tick(&mut bodies, &mut cache, &params);
        assert!(cs[0].any_touched(), "speculative box contact must engage");
        let y = bodies[0].body.com_pos().y;
        assert!(
            y >= 0.5 - 1e-6 && y <= 0.5 + MARGIN,
            "fast box penetrated or stopped too far: y={y:.9}, expected in [0.5, {}]",
            0.5 + MARGIN
        );
        assert!(
            bodies[0].body.v.y.abs() < 0.02,
            "fast box still moving: vy={}",
            bodies[0].body.v.y
        );

        // Speculative near-miss: gap = +0.015 m, vn = -0.2 m/s (travels only
        // 0.0033 m in 1/60 s -> never reaches floor). Must remain untouched.
        let mut miss = vec![
            TestBody::dynamic_box(
                "slow",
                [0.5, 0.5, 0.5],
                1.0,
                dvec3(0.0, 0.515, 0.0),
                Q::IDENTITY,
                0.5,
                0.0,
                None,
                false,
            ),
            TestBody::static_box(
                "floor",
                [5.0, 0.5, 5.0],
                dvec3(0.0, -0.5, 0.0),
                Q::IDENTITY,
                0.5,
                0.0,
                None,
            ),
        ];
        miss[0].body.v = dvec3(0.0, -0.2, 0.0);
        let mut miss_cache = BTreeMap::new();
        let miss_cs = step_tick(&mut miss, &mut miss_cache, &params);
        assert!(
            !miss_cs[0].any_touched(),
            "speculative near-miss must not report touched"
        );
        assert!(
            miss_cache.is_empty(),
            "speculative near-miss must not export a cached manifold"
        );
        assert!(
            (miss[0].body.v.y - (-0.2)).abs() < 1e-12,
            "speculative near-miss must not alter velocity"
        );
    }

    #[test]
    fn a_loaded_edge_keeps_both_ends_until_it_slides_or_lifts() {
        // A long box lying on one edge across a narrow support. A tiny tilt
        // makes SAT select a single end even while both ends remain buried.
        let half = 0.05;
        let bottom = TestBody::static_box(
            "base",
            [half, half, 0.12],
            V::ZERO,
            Q::IDENTITY,
            0.6,
            0.0,
            None,
        );
        let make = |tilt: f64, dx: f64, depth: f64| {
            TestBody::dynamic_box(
                "bar",
                [0.12, half, half],
                1.0,
                dvec3(dx, f64::from(half) * (1.0 + 2.0_f64.sqrt()) - depth, 0.0),
                Q::from_rotation_z(tilt) * Q::from_rotation_x(std::f64::consts::FRAC_PI_4),
                0.6,
                0.0,
                None,
                false,
            )
        };
        let prepare = |top: &TestBody, old: Option<&CachedManifold>| {
            let patch = geometry::contacts(top.collider(), bottom.collider(), MARGIN);
            ContactConstraint::prepare(
                (0, 1),
                (0, 1),
                0,
                &top.body,
                &bottom.body,
                &patch,
                0.6,
                0.0,
                30.0,
                10.0,
                3.0,
                SLOP,
                1.0 / 240.0,
                old,
            )
        };
        let flat = make(0.0, 0.0, 0.002);
        let mut start = prepare(&flat, None);
        assert_eq!(start.count, 2);
        for cp in &mut start.points[..start.count] {
            cp.normal_impulse = 0.1;
        }
        let old = start
            .export_manifold("bar", "base", &flat.body, &bottom.body)
            .unwrap();
        for tilt in [-0.002, 0.002] {
            let tilted = make(tilt, 0.0, 0.002);
            let kept = prepare(&tilted, Some(&old));
            assert_eq!(kept.count, 2);
            assert!(kept.points[0].local_b.x * kept.points[1].local_b.x < 0.0);
            assert!(kept.points[..2].iter().all(|cp| cp.normal_impulse > 0.0));
            let slid = make(tilt, 2.0 * MARGIN, 0.002);
            assert_eq!(prepare(&slid, Some(&old)).count, 1);
            let lifted = make(tilt, 0.0, -0.002);
            assert_eq!(prepare(&lifted, Some(&old)).count, 0);
        }
    }

    #[test]
    fn warm_start_round_trip_preserves_normal_and_tangent_impulses_after_rotation() {
        // Build a pair of touching bodies, seed known normal and tangent
        // impulses, export to CachedManifold, rotate the pair slightly so the
        // contact normal tilts and the canonical tangent basis changes, then
        // re-prepare and verify both normal and tangential impulses survive.
        let mut a = TestBody::dynamic_box(
            "a",
            [0.5, 0.5, 0.5],
            2.0,
            dvec3(0.0, 1.0, 0.0),
            Q::IDENTITY,
            0.8,
            0.0,
            None,
            false,
        );
        let mut b = TestBody::dynamic_box(
            "b",
            [0.5, 0.5, 0.5],
            2.0,
            dvec3(0.0, 0.0, 0.0),
            Q::IDENTITY,
            0.8,
            0.0,
            None,
            false,
        );
        let patch0 = geometry::contacts(a.collider(), b.collider(), 0.02);
        assert_eq!(patch0.contacts().len(), 4);

        let h = 1.0 / 240.0;
        let mut c0 = ContactConstraint::prepare(
            (0, 1),
            (0, 1),
            0,
            &a.body,
            &b.body,
            &patch0,
            0.8,
            0.0,
            30.0,
            10.0,
            3.0,
            SLOP,
            h,
            None,
        );
        for (i, cp) in c0.points[..c0.count].iter_mut().enumerate() {
            cp.normal_impulse = 1.0 + 0.25 * i as f64;
            cp.tangent_impulse = [0.2 * (i as f64 + 1.0) * 0.5, -0.15 * (i as f64 + 1.0) * 0.5];
            cp.touched = true;
        }
        let expected_world_tangents: Vec<(V, f64, V)> = c0.points[..c0.count]
            .iter()
            .map(|cp| {
                (
                    cp.local_a,
                    cp.normal_impulse,
                    cp.t * cp.tangent_impulse[0] + cp.u * cp.tangent_impulse[1],
                )
            })
            .collect();

        let manifold = c0
            .export_manifold("a", "b", &a.body, &b.body)
            .expect("must export 4 touching points");
        assert_eq!(manifold.points.len(), 4);

        // Rotate both bodies rigidly by 12 degrees around an oblique axis so
        // the contact normal tilts (cos 12 deg ~= 0.978 > 0.95) and the
        // canonical tangent basis rotates, while local anchors stay invariant.
        let dq = Q::from_axis_angle(dvec3(1.0, 0.5, -0.3).normalize(), 12.0f64.to_radians());
        a.body.q = dq;
        a.body.q0 = dq;
        a.body.p0 = dq * dvec3(0.0, 1.0, 0.0);
        b.body.q = dq;
        b.body.q0 = dq;
        b.body.p0 = V::ZERO;

        let patch1 = geometry::contacts(a.collider(), b.collider(), 0.02);
        assert_eq!(patch1.contacts().len(), 4);

        let c1 = ContactConstraint::prepare(
            (0, 1),
            (0, 1),
            0,
            &a.body,
            &b.body,
            &patch1,
            0.8,
            0.0,
            30.0,
            10.0,
            3.0,
            SLOP,
            h,
            Some(&manifold),
        );

        assert_eq!(c1.count, 4);
        for cp in &c1.points[..c1.count] {
            let &(_, orig_jn, orig_tw) = expected_world_tangents
                .iter()
                .find(|&&(la, _, _)| la.distance_squared(cp.local_a) < 1e-6)
                .expect("matching corner");
            assert!(
                (cp.normal_impulse - orig_jn).abs() < 1e-5,
                "warm-started normal impulse {} != {}",
                cp.normal_impulse,
                orig_jn
            );
            // World tangent vector projected onto the new tangent plane should
            // match `orig_tw - (orig_tw . n_new) * n_new` closely.
            let proj_expected = orig_tw - cp.n * orig_tw.dot(cp.n);
            let recovered = cp.t * cp.tangent_impulse[0] + cp.u * cp.tangent_impulse[1];
            assert!(
                (recovered - proj_expected).length() < 1e-5,
                "recovered tangent {:?} != projected {:?}",
                recovered,
                proj_expected
            );
        }
    }

    #[test]
    fn planar_xy_mode_produces_strictly_zero_out_of_plane_impulses() {
        let plane = Some(Plane::Xy);
        let mut bodies = vec![
            TestBody::dynamic_box(
                "box",
                [0.5, 0.5, 0.5],
                2.0,
                dvec3(0.0, 0.8, 0.0),
                Q::from_rotation_z(0.25),
                0.7,
                0.3,
                plane,
                false,
            ),
            TestBody::static_box(
                "floor",
                [5.0, 0.5, 0.5],
                dvec3(0.0, -0.5, 0.0),
                Q::IDENTITY,
                0.7,
                0.0,
                plane,
            ),
        ];
        // Give initial horizontal + vertical velocity and planar Z spin.
        bodies[0].body.v = dvec3(3.0, -4.0, 0.0);
        bodies[0].body.w = dvec3(0.0, 0.0, 2.5);

        let mut cache = BTreeMap::new();
        let params = SimParams {
            plane,
            ..Default::default()
        };

        for _ in 0..120 {
            let _ = step_tick(&mut bodies, &mut cache, &params);
            let b = &bodies[0].body;
            assert_eq!(b.v.z, 0.0, "planar XY linear Z velocity must stay 0");
            assert_eq!(b.dp.z, 0.0, "planar XY linear Z displacement must stay 0");
            assert_eq!(b.w.x, 0.0, "planar XY angular X velocity must stay 0");
            assert_eq!(b.w.y, 0.0, "planar XY angular Y velocity must stay 0");
            for m in cache.values() {
                assert_eq!(m.normal[2], 0.0, "exported planar normal Z must be 0");
                for pt in &m.points {
                    assert_eq!(
                        pt.tangent_impulse[2], 0.0,
                        "exported planar tangent impulse Z must be 0"
                    );
                }
            }
        }
    }

    #[test]
    fn sleeping_pair_not_woken_needlessly_by_warm_start() {
        let mut a = TestBody::dynamic_box(
            "a",
            [0.5, 0.5, 0.5],
            1.0,
            dvec3(0.0, 0.5, 0.0),
            Q::IDENTITY,
            0.6,
            0.0,
            None,
            false,
        );
        a.body.sleeping = true;
        let b = TestBody::static_box(
            "floor",
            [5.0, 0.5, 5.0],
            dvec3(0.0, -0.5, 0.0),
            Q::IDENTITY,
            0.6,
            0.0,
            None,
        );
        let patch = geometry::contacts(a.collider(), b.collider(), 0.02);
        let cached = CachedManifold {
            a: "a".into(),
            b: "floor".into(),
            normal: [0.0, 1.0, 0.0],
            points: patch
                .contacts()
                .iter()
                .zip(patch.features())
                .enumerate()
                .map(|(slot, (c, f))| CachedPoint {
                    local_a: CachedPoint::to_local(c.p, a.body.origin(), a.body.q),
                    local_b: CachedPoint::to_local(c.p, b.body.origin(), b.body.q),
                    feature: f.key(slot as u8),
                    normal_impulse: 0.05,
                    tangent_impulse: [0.01, 0.0, 0.0],
                })
                .collect(),
        };
        let mut c = ContactConstraint::prepare(
            (0, 1),
            (0, 1),
            0,
            &a.body,
            &b.body,
            &patch,
            0.6,
            0.0,
            30.0,
            10.0,
            3.0,
            MARGIN,
            1.0 / 240.0,
            Some(&cached),
        );
        let mut sb = [a.body, b.body];
        c.warm_start(&mut sb, 1.0);
        assert!(!sb[0].woken, "sleeping body must not wake on resting warm_start");
        assert_eq!(sb[0].v, V::ZERO);
        assert_eq!(sb[0].w, V::ZERO);
        c.solve(&mut sb, 240.0, true);
        assert!(!sb[0].woken, "sleeping body within MARGIN slop must stay asleep");
    }

    #[test]
    fn fallback_geometric_warm_start_when_feature_changes() {
        let a = TestBody::dynamic_box(
            "a",
            [0.5, 0.5, 0.5],
            1.0,
            dvec3(0.0, 0.5, 0.0),
            Q::IDENTITY,
            0.6,
            0.0,
            None,
            false,
        );
        let b = TestBody::static_box(
            "floor",
            [5.0, 0.5, 5.0],
            dvec3(0.0, -0.5, 0.0),
            Q::IDENTITY,
            0.6,
            0.0,
            None,
        );
        let patch = geometry::contacts(a.collider(), b.collider(), 0.02);
        let c_first = patch.contacts()[0];
        let cached = CachedManifold {
            a: "a".into(),
            b: "floor".into(),
            normal: [0.0, 1.0, 0.0],
            points: vec![CachedPoint {
                // Slightly shifted by 0.005 m (< 0.02 m fallback threshold), different feature key.
                local_a: CachedPoint::to_local(
                    c_first.p + dvec3(0.005, 0.0, 0.0),
                    a.body.origin(),
                    a.body.q,
                ),
                local_b: CachedPoint::to_local(
                    c_first.p + dvec3(0.005, 0.0, 0.0),
                    b.body.origin(),
                    b.body.q,
                ),
                feature: Feature::NONE.with_triangle(999).key(3),
                normal_impulse: 2.0,
                tangent_impulse: [0.5, 0.0, -0.25],
            }],
        };
        let c = ContactConstraint::prepare(
            (0, 1),
            (0, 1),
            0,
            &a.body,
            &b.body,
            &patch,
            0.6,
            0.0,
            30.0,
            10.0,
            3.0,
            SLOP,
            1.0 / 240.0,
            Some(&cached),
        );
        assert!((c.points[0].normal_impulse - 2.0).abs() < 1e-6);
        let recovered = c.points[0].t * c.points[0].tangent_impulse[0]
            + c.points[0].u * c.points[0].tangent_impulse[1];
        assert!((recovered - dvec3(0.5, 0.0, -0.25)).length() < 1e-6);
    }

    #[test]
    fn non_zero_center_of_mass_and_refresh_jacobians() {
        // Verify lever arms and local_a/local_b stay exact when com != 0 and
        // refresh_jacobians updates effective mass after rotation.
        let mut a = TestBody::dynamic_box(
            "a",
            [1.0, 0.25, 0.25],
            3.0,
            dvec3(0.0, 0.25, 0.0),
            Q::IDENTITY,
            0.5,
            0.0,
            None,
            false,
        );
        a.body.com = dvec3(0.2, 0.0, 0.0);
        // Shift p0 to CoM so origin() stays at (0, 0.25, 0).
        a.body.p0 = dvec3(0.2, 0.25, 0.0);
        let b = TestBody::static_box(
            "floor",
            [5.0, 0.5, 5.0],
            dvec3(0.0, -0.5, 0.0),
            Q::IDENTITY,
            0.5,
            0.0,
            None,
        );
        let patch = geometry::contacts(a.collider(), b.collider(), 0.02);
        let mut c = ContactConstraint::prepare(
            (0, 1),
            (0, 1),
            0,
            &a.body,
            &b.body,
            &patch,
            0.5,
            0.0,
            30.0,
            10.0,
            3.0,
            SLOP,
            1.0 / 240.0,
            None,
        );
        // Every point's local_a should reconstruct the witness point via origin().
        for (cp, raw) in c.points[..c.count].iter().zip(patch.contacts()) {
            let witness_a = raw.p + raw.n * (0.5 * raw.gap);
            let rebuilt = a.body.origin() + a.body.q * cp.local_a;
            assert!((rebuilt - witness_a).length() < 1e-12);
            let rebuilt_com = a.body.com_pos() + a.body.q * cp.local_ra;
            assert!((rebuilt_com - witness_a).length() < 1e-12);
        }

        // Rotate body A by 45 degrees and verify refresh_jacobians updates normal_mass.
        let before_mass = c.points[0].normal_mass;
        let q_rot = Q::from_rotation_z(45.0f64.to_radians());
        a.body.q = q_rot;
        a.body.inv_inertia = TestBody::world_inv_inertia(q_rot, a.local_inv_inertia, None);
        c.refresh_jacobians(&a.body, &b.body);
        assert!(
            (c.points[0].normal_mass - before_mass).abs() > 1e-4,
            "refresh_jacobians should update normal_mass after rotation"
        );
    }

    #[test]
    fn multi_normal_patch_and_liftoff_tangent_cleanup() {
        // 1) Multi-normal patch (e.g. sphere wedged in a 90-degree mesh corner):
        //    point 0 pushes along +Y, point 1 pushes along +X.
        let mut ball = TestBody::dynamic_sphere(
            "ball",
            0.5,
            1.0,
            dvec3(0.5, 0.5, 0.0),
            0.0,
            0.0,
            None,
        );
        ball.body.v = dvec3(-3.0, -4.0, 0.0);
        let mesh = TestBody::static_box(
            "corner",
            [1.0, 1.0, 1.0],
            V::ZERO,
            Q::IDENTITY,
            0.0,
            0.0,
            None,
        );
        let contacts = [
            Contact {
                p: dvec3(0.5, 0.0, 0.0),
                n: V::Y,
                gap: 0.0,
            },
            Contact {
                p: dvec3(0.0, 0.5, 0.0),
                n: V::X,
                gap: 0.0,
            },
        ];
        let features = [
            Feature::NONE.with_triangle(0),
            Feature::NONE.with_triangle(1),
        ];
        let mut c = ContactConstraint::prepare_contacts(
            (0, 1),
            (0, 1),
            0,
            &ball.body,
            &mesh.body,
            &contacts,
            &features,
            0.0,
            0.0,
            30.0,
            10.0,
            3.0,
            SLOP,
            1.0 / 240.0,
            None,
        );
        let mut sb = [ball.body, mesh.body];
        c.solve(&mut sb, 240.0, false);
        assert!(
            sb[0].v.x.abs() < 1e-9 && sb[0].v.y.abs() < 1e-9,
            "multi-normal corner should arrest both X and Y closing speeds: {:?}",
            sb[0].v
        );

        // 2) Liftoff tangent cleanup: warm-started normal + tangent impulses must
        //    both be completely undone when the body is separating (vn > 0).
        let mut lifter = TestBody::dynamic_sphere(
            "lifter",
            0.5,
            1.0,
            dvec3(0.0, 0.5, 0.0),
            0.8,
            0.0,
            None,
        );
        lifter.body.v = dvec3(0.0, 5.0, 0.0);
        let floor = TestBody::static_box(
            "floor",
            [5.0, 0.5, 5.0],
            dvec3(0.0, -0.5, 0.0),
            Q::IDENTITY,
            0.8,
            0.0,
            None,
        );
        let c_lift = [Contact {
            p: V::ZERO,
            n: V::Y,
            gap: 0.0,
        }];
        let f_lift = [Feature::NONE];
        let cached = CachedManifold {
            a: "lifter".into(),
            b: "floor".into(),
            normal: [0.0, 1.0, 0.0],
            points: vec![CachedPoint {
                local_a: [0.0, -0.5, 0.0],
                local_b: [0.0, 0.5, 0.0],
                feature: Feature::NONE.key(0),
                normal_impulse: 1.0,
                tangent_impulse: [0.4, 0.0, -0.3],
            }],
        };
        let mut c2 = ContactConstraint::prepare_contacts(
            (0, 1),
            (0, 1),
            0,
            &lifter.body,
            &floor.body,
            &c_lift,
            &f_lift,
            0.8,
            0.0,
            30.0,
            10.0,
            3.0,
            SLOP,
            1.0 / 240.0,
            Some(&cached),
        );
        let mut sb2 = [lifter.body, floor.body];
        c2.warm_start(&mut sb2, 1.0);
        c2.solve(&mut sb2, 240.0, true);
        assert_eq!(c2.points[0].normal_impulse, 0.0);
        assert_eq!(c2.points[0].tangent_impulse, [0.0, 0.0]);
        assert!(
            (sb2[0].v - dvec3(0.0, 5.0, 0.0)).length() < 1e-12,
            "liftoff should leave zero phantom warm-start velocity: {:?}",
            sb2[0].v
        );
        assert!(
            sb2[0].w.length() < 1e-12,
            "liftoff should leave zero phantom warm-start spin: {:?}",
            sb2[0].w
        );
    }
}
