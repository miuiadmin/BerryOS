//! Exact EEVDF weighted virtual clock math, frequency/capacity-invariant scaling,
//! lag conservation across wakeups/migrations, and Linux 6.12+ 5% `DlServer`.
//!
//! Pure integer `#![no_std]` fixed-point arithmetic — zero floating-point ops,
//! zero heap allocations, zero `unsafe`.
//!
//! # Key Components
//! - [`WeightedVClock`]: maintains `min_vruntime` ($v_0$), `avg_load` ($\sum w_i$),
//!   and `avg_vruntime_num` ($\sum w_i (v_i - v_0)$ in `i128`) so that
//!   $V(t) = v_0 + \lfloor \text{avg\_vruntime\_num} / \text{avg\_load} \rfloor$
//!   with zero overflow, shift-invariant rebasing, and exact weighted lag
//!   conservation $\sum_i w_i (V - v_i) = 0$.
//! - [`scaled_vdelta`]: frequency & capacity-invariant virtual runtime advancement
//!   using Q10 run scale (`0..=1024`, matching `berry-peltface`), ensuring equal
//!   work on Little (`cap = 256`) and Prime (`cap = 1024`) cores advances
//!   `vruntime` at the exact same rate per unit of work (1/4 wall-time rate on
//!   Little vs Prime).
//! - [`DlServer`]: Constant Bandwidth Server (CBS) Fair starvation shield
//!   (default `50 ms / 1000 ms` = 5% bandwidth) guaranteeing Fair tasks always
//!   make forward progress even under sustained RT/DL saturation.

/// Q10 fixed-point unity scale for CPU capacity & frequency (`1024` = Prime @ max freq).
/// Matches `berry_peltface::UTIL_MAX`.
pub const SCALE_Q10: u32 = 1024;

/// Baseline EEVDF task weight (`NICE_0_WEIGHT = 1024`).
/// Matches `berry_sliceface::SCALE`.
pub const WEIGHT_BASE: u32 = 1024;

/// Default `DlServer` runtime budget per period: 50 ms (in nanoseconds).
pub const DL_SERVER_DEFAULT_RUNTIME_NS: u64 = 50_000_000;

/// Default `DlServer` replenishment period: 1,000 ms = 1 s (5% Fair bandwidth shield).
pub const DL_SERVER_DEFAULT_PERIOD_NS: u64 = 1_000_000_000;

// ---- Weighted Virtual Clock & Lag Conservation ----

/// Exact weighted virtual clock $V(t)$ for a per-CPU EEVDF runqueue.
///
/// Stores the weighted average in shifted numerator form:
/// - `min_vruntime`: reference anchor $v_0$
/// - `avg_load`: total weight $W = \sum_i w_i$
/// - `avg_vruntime_num`: signed weighted sum $\sum_i w_i (v_i - v_0)$ in `i128`
///
/// The exact rational virtual time is $V_{\text{exact}} = v_0 + \text{avg\_vruntime\_num} / W$,
/// which identically satisfies weighted lag conservation:
/// $$\sum_i w_i (V_{\text{exact}} - v_i) = 0.$$
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WeightedVClock {
    min_vruntime: u64,
    avg_load: u64,
    avg_vruntime_num: i128,
}

impl Default for WeightedVClock {
    fn default() -> Self {
        Self::new(0)
    }
}

impl WeightedVClock {
    /// Creates an empty weighted virtual clock anchored at `initial_vruntime`.
    #[inline]
    pub const fn new(initial_vruntime: u64) -> Self {
        WeightedVClock {
            min_vruntime: initial_vruntime,
            avg_load: 0,
            avg_vruntime_num: 0,
        }
    }

    /// Reference anchor $v_0$.
    #[inline]
    pub const fn min_vruntime(&self) -> u64 {
        self.min_vruntime
    }

    /// Total active weight $W = \sum_i w_i$.
    #[inline]
    pub const fn avg_load(&self) -> u64 {
        self.avg_load
    }

    /// Signed weighted offset numerator $\sum_i w_i (v_i - v_0)$.
    #[inline]
    pub const fn avg_vruntime_num(&self) -> i128 {
        self.avg_vruntime_num
    }

    /// Returns `true` when no entities are tracked on this clock (`avg_load == 0`).
    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.avg_load == 0
    }

    /// Computes integer weighted average virtual time
    /// $V = v_0 + \lfloor \text{avg\_vruntime\_num} / \text{avg\_load} \rfloor$.
    ///
    /// Uses Euclidean floor division so the result is:
    /// 1. Strictly invariant under any [`Self::rebase`] of `min_vruntime`.
    /// 2. Always `>= min_i v_i`, guaranteeing at least one eligible entity
    ///    (`v_i <= V`) whenever `avg_load > 0`.
    #[inline]
    pub fn avg_vruntime(&self) -> u64 {
        if self.avg_load == 0 {
            return self.min_vruntime;
        }
        let q = self.avg_vruntime_num.div_euclid(self.avg_load as i128);
        let v = (self.min_vruntime as i128) + q;
        v.clamp(0, u64::MAX as i128) as u64
    }

    /// Adds an entity `(vruntime, weight)` directly into the weighted clock.
    ///
    /// Zero weight is clamped to `1` to prevent division by zero.
    #[inline]
    pub fn add_entity(&mut self, vruntime: u64, weight: u32) {
        let w = weight.max(1) as u64;
        let diff = (vruntime as i128) - (self.min_vruntime as i128);
        self.avg_vruntime_num += (w as i128) * diff;
        self.avg_load += w;
    }

    /// Removes an entity `(vruntime, weight)` from the weighted clock.
    ///
    /// When the last entity leaves (`w >= avg_load`), `min_vruntime` is updated
    /// to the final `avg_vruntime()` and the accumulators reset cleanly to zero.
    #[inline]
    pub fn remove_entity(&mut self, vruntime: u64, weight: u32) {
        let w = weight.max(1) as u64;
        if w >= self.avg_load {
            let last_v = self.avg_vruntime();
            self.min_vruntime = last_v;
            self.avg_load = 0;
            self.avg_vruntime_num = 0;
            return;
        }
        let diff = (vruntime as i128) - (self.min_vruntime as i128);
        self.avg_vruntime_num -= (w as i128) * diff;
        self.avg_load -= w;
    }

    /// Advances an already-enqueued entity's virtual runtime from `old_vruntime`
    /// to `new_vruntime` in O(1).
    #[inline]
    pub fn advance_entity(&mut self, old_vruntime: u64, new_vruntime: u64, weight: u32) {
        let w = weight.max(1) as u64;
        let delta = (new_vruntime as i128) - (old_vruntime as i128);
        self.avg_vruntime_num += (w as i128) * delta;
    }

    /// Updates the weight of an already-enqueued entity at `vruntime` in O(1)
    /// (e.g., on priority-inheritance boost or unboost).
    #[inline]
    pub fn update_weight(&mut self, vruntime: u64, old_weight: u32, new_weight: u32) {
        let old_w = old_weight.max(1) as u64;
        let new_w = new_weight.max(1) as u64;
        if old_w == new_w {
            return;
        }
        let diff = (vruntime as i128) - (self.min_vruntime as i128);
        let dw = (new_w as i128) - (old_w as i128);
        self.avg_vruntime_num += dw * diff;
        self.avg_load = self.avg_load.saturating_sub(old_w).saturating_add(new_w);
    }

    /// Rebases the reference anchor `min_vruntime` to `new_min_vruntime` without
    /// altering $V(t)$ or any entity's lag.
    ///
    /// Keeps `avg_vruntime_num` small over arbitrarily long uptimes.
    #[inline]
    pub fn rebase(&mut self, new_min_vruntime: u64) {
        if self.avg_load == 0 {
            if new_min_vruntime > self.min_vruntime {
                self.min_vruntime = new_min_vruntime;
            }
            return;
        }
        let delta = (new_min_vruntime as i128) - (self.min_vruntime as i128);
        self.avg_vruntime_num -= delta * (self.avg_load as i128);
        self.min_vruntime = new_min_vruntime;
    }

    /// Computes an entity's signed virtual lag $\text{lag}_i = V - v_i$.
    ///
    /// Positive lag (`> 0`) means the entity is behind $V(t)$ (owed service / eligible);
    /// negative lag (`< 0`) means the entity is ahead of $V(t)$ (received excess service).
    #[inline]
    pub fn entity_lag(&self, vruntime: u64) -> i64 {
        let lag = (self.avg_vruntime() as i128) - (vruntime as i128);
        lag.clamp(i64::MIN as i128, i64::MAX as i128) as i64
    }

    /// Enqueues an entity carrying virtual lag `vlag` (from wakeup or cross-CPU
    /// migration), clamping `vlag` to `[-max_lag, +max_lag]`, computing its new
    /// `vruntime` on this CPU's clock, adding it to the clock, and returning the
    /// assigned `vruntime`.
    ///
    /// # Lag-Preserving Placement
    /// When existing load $W > 0$, setting
    /// $$v_i = V - \text{lag}_i \cdot \frac{W + w_i}{W}$$
    /// shifts the post-enqueue virtual time to $V' = V - \text{lag}_i \cdot \frac{w_i}{W}$
    /// so that:
    /// 1. The entity's post-enqueue lag is $V' - v_i = \text{lag}_i$ (exact
    ///    cross-CPU migration lag invariance regardless of $V_A \ne V_B$ or $W_A \ne W_B$).
    /// 2. Weighted lag conservation $\sum_k w_k (V' - v_k) = 0$ holds identically.
    ///
    /// When the runqueue is empty ($W = 0$), the sole entity anchors at `avg_vruntime()`
    /// so $V'$ stays monotonic and zero-lag.
    pub fn enqueue_with_lag(&mut self, vlag: i64, weight: u32, max_lag: i64) -> u64 {
        let w = weight.max(1) as u64;
        let cap = max_lag.max(0);
        let clamped_lag = vlag.clamp(-cap, cap);
        let v_before = self.avg_vruntime();

        let vruntime = if self.avg_load == 0 {
            v_before
        } else {
            let load = self.avg_load as i128;
            let total = load + (w as i128);
            let shift = (clamped_lag as i128).saturating_mul(total) / load;
            ((v_before as i128) - shift).clamp(0, u64::MAX as i128) as u64
        };

        self.add_entity(vruntime, weight);
        vruntime
    }

    /// Captures an entity's signed virtual lag $\text{lag}_i = V - v_i$ clamped to
    /// `[-max_lag, +max_lag]`, then removes the entity from this CPU's clock.
    ///
    /// The returned `vlag` can be stored on the sleeping/migrating task and passed
    /// to [`Self::enqueue_with_lag`] on wakeup or on a different CPU's clock.
    pub fn dequeue_capture_lag(&mut self, vruntime: u64, weight: u32, max_lag: i64) -> i64 {
        let cap = max_lag.max(0);
        let raw_lag = self.entity_lag(vruntime);
        let clamped = raw_lag.clamp(-cap, cap);
        self.remove_entity(vruntime, weight);
        clamped
    }

    /// Computes the exact scaled weighted lag sum
    /// $$\sum_i w_i (W \cdot V_{\text{exact}} - W \cdot v_i) = \sum_i w_i (W v_0 + \text{avg\_vruntime\_num} - W v_i)$$
    /// over `entities = &[(vruntime, weight)]`.
    ///
    /// Returns `0` identically whenever `entities` matches the entities tracked by
    /// this clock — proving exact $\sum w_i (V - v_i) = 0$ without floating point.
    pub fn weighted_lag_sum_scaled(&self, entities: &[(u64, u32)]) -> i128 {
        let load = self.avg_load as i128;
        let v_exact_num = load * (self.min_vruntime as i128) + self.avg_vruntime_num;
        let mut sum: i128 = 0;
        for &(vrt, weight) in entities {
            let w = weight.max(1) as i128;
            sum += w * (v_exact_num - load * (vrt as i128));
        }
        sum
    }
}

// ---- Frequency & Capacity-Invariant Virtual Time Scaling ----

/// Frequency & capacity-invariant virtual runtime delta.
///
/// Computes:
/// $$\Delta v = \left\lfloor \frac{\Delta \text{cycles} \cdot \text{run\_scale\_q10} \cdot \text{WEIGHT\_BASE}}{\text{SCALE\_Q10} \cdot \max(\text{weight}, 1)} \right\rfloor = \left\lfloor \frac{\Delta \text{cycles} \cdot \text{run\_scale\_q10}}{\max(\text{weight}, 1)} \right\rfloor$$
///
/// Because `SCALE_Q10 == WEIGHT_BASE == 1024`, running 1 ms on a Little core
/// (`run_scale_q10 = 256`) advances `vruntime` at exactly 1/4 the rate of a
/// Prime core (`run_scale_q10 = 1024`), delivering true cross-cluster fairness
/// across heterogeneous big.LITTLE / Prime-Mid-Little topologies and DVFS states.
#[inline]
pub const fn scaled_vdelta(delta_cycles: u64, run_scale_q10: u32, weight: u32) -> u64 {
    if delta_cycles == 0 || run_scale_q10 == 0 {
        return 0;
    }
    let w = if weight == 0 { 1 } else { weight } as u128;
    let num = (delta_cycles as u128) * (run_scale_q10 as u128);
    let q = num / w;
    if q > u64::MAX as u128 {
        u64::MAX
    } else {
        q as u64
    }
}

/// Computes virtual slice length $r_i / w_i = \max(1, \lfloor \text{slice\_cycles} \cdot 1024 / \max(\text{weight}, 1) \rfloor)$
/// used to arm a task's virtual deadline `vdeadline = vruntime + scaled_vslice(slice, weight)`.
#[inline]
pub const fn scaled_vslice(slice_cycles: u64, weight: u32) -> u64 {
    let w = if weight == 0 { 1 } else { weight } as u128;
    let q = ((slice_cycles as u128) * (WEIGHT_BASE as u128)) / w;
    if q == 0 {
        1
    } else if q > u64::MAX as u128 {
        u64::MAX
    } else {
        q as u64
    }
}

// ---- Linux 6.12+ 5% Fair Starvation Shield (`DlServer`) ----

/// Operating state of a Fair starvation-shield CBS deadline server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DlServerState {
    /// Inactive: no Fair tasks waiting (or server configured with 0 runtime).
    Stopped,
    /// Eligible to run at EDF priority with remaining CBS budget `runtime_left_ns > 0`.
    Active,
    /// Budget exhausted for current period; waiting until `now_ns >= deadline_ns`.
    Throttled,
}

/// Constant Bandwidth Server (CBS) Fair starvation shield (Linux 6.12+ `dl_server`).
///
/// Guarantees that Fair tasks receive at least `runtime_ns / period_ns` CPU
/// bandwidth (default `50 ms / 1000 ms` = **5%**) even under 100% RT/Deadline
/// CPU saturation, while strictly capping the shield to that exact bandwidth
/// envelope via CBS admission and postponement rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DlServer {
    runtime_ns: u64,
    period_ns: u64,
    runtime_left_ns: u64,
    deadline_ns: u64,
    state: DlServerState,
}

impl Default for DlServer {
    fn default() -> Self {
        Self::new_default()
    }
}

impl DlServer {
    /// Creates a `DlServer` with the default 5% bandwidth shield (`50 ms / 1000 ms`).
    #[inline]
    pub const fn new_default() -> Self {
        Self::new(DL_SERVER_DEFAULT_RUNTIME_NS, DL_SERVER_DEFAULT_PERIOD_NS)
    }

    /// Creates a configurable `DlServer` with `(runtime_ns, period_ns)`.
    ///
    /// Clamps `period_ns >= 1` and `runtime_ns <= period_ns` to guarantee a valid
    /// `[0%, 100%]` CBS bandwidth without panicking.
    #[inline]
    pub const fn new(runtime_ns: u64, period_ns: u64) -> Self {
        let p = if period_ns == 0 { 1 } else { period_ns };
        let r = if runtime_ns > p { p } else { runtime_ns };
        DlServer {
            runtime_ns: r,
            period_ns: p,
            runtime_left_ns: 0,
            deadline_ns: 0,
            state: DlServerState::Stopped,
        }
    }

    /// Configured CBS budget per period (ns).
    #[inline]
    pub const fn runtime_ns(&self) -> u64 {
        self.runtime_ns
    }

    /// Configured CBS period (ns).
    #[inline]
    pub const fn period_ns(&self) -> u64 {
        self.period_ns
    }

    /// Remaining runtime budget in the current period (ns).
    #[inline]
    pub const fn runtime_left_ns(&self) -> u64 {
        self.runtime_left_ns
    }

    /// Current CBS absolute deadline (ns).
    #[inline]
    pub const fn deadline_ns(&self) -> u64 {
        self.deadline_ns
    }

    /// Current server state.
    #[inline]
    pub const fn state(&self) -> DlServerState {
        self.state
    }

    /// Returns `true` when the server is active and eligible to serve Fair tasks.
    #[inline]
    pub const fn is_active(&self) -> bool {
        matches!(self.state, DlServerState::Active)
    }

    /// Returns `true` when the server has exhausted its current period's budget.
    #[inline]
    pub const fn is_throttled(&self) -> bool {
        matches!(self.state, DlServerState::Throttled)
    }

    /// Returns `true` when the server is stopped (no Fair tasks waiting).
    #[inline]
    pub const fn is_stopped(&self) -> bool {
        matches!(self.state, DlServerState::Stopped)
    }

    /// Server bandwidth in permille (`runtime_ns * 1000 / period_ns`; default = `50` = 5.0%).
    #[inline]
    pub const fn bandwidth_permille(&self) -> u32 {
        (((self.runtime_ns as u128) * 1000) / (self.period_ns as u128)) as u32
    }

    /// Tickless timer wakeup timestamp when throttled (`Some(deadline_ns)`), or `None`.
    #[inline]
    pub const fn next_wakeup_ns(&self) -> Option<u64> {
        match self.state {
            DlServerState::Throttled => Some(self.deadline_ns),
            DlServerState::Stopped | DlServerState::Active => None,
        }
    }

    /// Zero-laxity defer timestamp `deadline_ns - runtime_left_ns` when `Active`,
    /// enabling Linux 6.12+ defer-mode activation (lets RT run first until the
    /// server must preempt to guarantee its full `runtime_ns` before `deadline_ns`).
    #[inline]
    pub const fn zero_laxity_ns(&self) -> Option<u64> {
        match self.state {
            DlServerState::Active => Some(self.deadline_ns.saturating_sub(self.runtime_left_ns)),
            DlServerState::Stopped | DlServerState::Throttled => None,
        }
    }

    /// Activates the server when Fair tasks are waiting under RT/DL pressure.
    ///
    /// Enforces the CBS admission inequality:
    /// $$\text{runtime\_left} \cdot P > (d - t) \cdot Q$$
    /// so rapid stop/start cycling can never exceed the configured `Q / P` bandwidth.
    pub fn start(&mut self, now_ns: u64) {
        if self.runtime_ns == 0 {
            self.state = DlServerState::Stopped;
            return;
        }
        match self.state {
            DlServerState::Active => {
                if now_ns >= self.deadline_ns {
                    let next_dl = self.deadline_ns.saturating_add(self.period_ns);
                    self.deadline_ns = if now_ns >= next_dl {
                        now_ns.saturating_add(self.period_ns)
                    } else {
                        next_dl
                    };
                    self.runtime_left_ns = self.runtime_ns;
                }
            }
            DlServerState::Throttled => {
                if now_ns >= self.deadline_ns {
                    self.deadline_ns = now_ns.saturating_add(self.period_ns);
                    self.runtime_left_ns = self.runtime_ns;
                    self.state = DlServerState::Active;
                }
            }
            DlServerState::Stopped => {
                if now_ns >= self.deadline_ns {
                    // Fresh period: grant full runtime with deadline = now + period.
                    self.deadline_ns = now_ns.saturating_add(self.period_ns);
                    self.runtime_left_ns = self.runtime_ns;
                    self.state = DlServerState::Active;
                } else if self.runtime_left_ns == 0 {
                    // Previously exhausted within this same period: stay throttled until deadline.
                    self.state = DlServerState::Throttled;
                } else {
                    // CBS bandwidth check: would remaining runtime exceed Q/P in (deadline - now)?
                    let rem_window = self.deadline_ns - now_ns;
                    let lhs = (self.runtime_left_ns as u128) * (self.period_ns as u128);
                    let rhs = (rem_window as u128) * (self.runtime_ns as u128);
                    if lhs > rhs {
                        // Postpone deadline to a fresh period to preserve bandwidth invariant.
                        self.deadline_ns = now_ns.saturating_add(self.period_ns);
                        self.runtime_left_ns = self.runtime_ns;
                    }
                    self.state = DlServerState::Active;
                }
            }
        }
    }

    /// Stops the server when no Fair tasks remain runnable, retaining `deadline_ns`
    /// and `runtime_left_ns` so an immediate restart remains CBS-bounded.
    #[inline]
    pub fn stop(&mut self) {
        self.state = DlServerState::Stopped;
    }

    /// Accounts `delta_ns` of Fair execution served by this `DlServer`.
    ///
    /// Transitions to [`DlServerState::Throttled`] when `runtime_left_ns` reaches `0`.
    /// Returns `true` iff the server is now throttled.
    pub fn account_runtime(&mut self, delta_ns: u64, now_ns: u64) -> bool {
        if self.state != DlServerState::Active {
            return matches!(self.state, DlServerState::Throttled);
        }
        // CBS 过载与越期保护：若本段运行超出剩余预算或已越过当前 deadline_ns，
        // 顺延 deadline_ns 并按超额债务推进周期，杜绝跨 deadline 背靠背吃 2× 预算。
        if delta_ns >= self.runtime_left_ns {
            let overrun = delta_ns - self.runtime_left_ns;
            self.runtime_left_ns = 0;
            if now_ns >= self.deadline_ns {
                let next_dl = self.deadline_ns.saturating_add(self.period_ns);
                self.deadline_ns = if now_ns >= next_dl {
                    now_ns.saturating_add(self.period_ns)
                } else {
                    next_dl
                };
            }
            if overrun > 0 && self.runtime_ns > 0 {
                let extra_periods = overrun / self.runtime_ns;
                if extra_periods > 0 {
                    self.deadline_ns = self
                        .deadline_ns
                        .saturating_add(extra_periods.saturating_mul(self.period_ns));
                }
            }
            self.state = DlServerState::Throttled;
            true
        } else {
            self.runtime_left_ns -= delta_ns;
            if now_ns >= self.deadline_ns {
                let next_dl = self.deadline_ns.saturating_add(self.period_ns);
                self.deadline_ns = if now_ns >= next_dl {
                    now_ns.saturating_add(self.period_ns)
                } else {
                    next_dl
                };
                self.runtime_left_ns = self.runtime_ns;
            }
            false
        }
    }

    /// Replenishes a throttled server once `now_ns >= deadline_ns`, using CBS
    /// postponement when overdue by a full period or more (`now_ns >= deadline + period`).
    ///
    /// Returns `true` iff the server was replenished and transitioned back to `Active`.
    pub fn replenish_if_due(&mut self, now_ns: u64) -> bool {
        if self.state != DlServerState::Throttled || now_ns < self.deadline_ns {
            return false;
        }
        let next_dl = self.deadline_ns.saturating_add(self.period_ns);
        self.deadline_ns = if now_ns >= next_dl {
            now_ns.saturating_add(self.period_ns)
        } else {
            next_dl
        };
        self.runtime_left_ns = self.runtime_ns;
        self.state = DlServerState::Active;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weighted_lag_conservation_exact_zero_mixed_weights() {
        let mut clock = WeightedVClock::new(10_000);
        let mut entities: Vec<(u64, u32)> = vec![
            (10_200, 128),
            (10_500, 512),
            (10_100, 1024),
            (11_000, 2048),
            (9_800, 4096),
            (10_750, 8192),
        ];

        for &(vrt, w) in &entities {
            clock.add_entity(vrt, w);
        }
        assert_eq!(clock.avg_load(), 128 + 512 + 1024 + 2048 + 4096 + 8192);
        // Exact rational weighted lag sum sum(w_i * (V - v_i)) == 0!
        assert_eq!(clock.weighted_lag_sum_scaled(&entities), 0);

        // Rebase min_vruntime across wildly different anchors: avg_vruntime() and
        // lag conservation must be 100% invariant!
        let v_orig = clock.avg_vruntime();
        for anchor in [0u64, 5_000, 10_500, 100_000, 1_000_000_000] {
            clock.rebase(anchor);
            assert_eq!(clock.avg_vruntime(), v_orig, "rebase to {anchor} shifted V");
            assert_eq!(clock.weighted_lag_sum_scaled(&entities), 0);
        }

        // Advance individual entities and update weights: lag sum stays 0 identically.
        let old_v0 = entities[0].0;
        entities[0].0 = old_v0 + 3_333;
        clock.advance_entity(old_v0, entities[0].0, entities[0].1);
        assert_eq!(clock.weighted_lag_sum_scaled(&entities), 0);

        let old_w2 = entities[2].1;
        entities[2].1 = 4096;
        clock.update_weight(entities[2].0, old_w2, entities[2].1);
        assert_eq!(clock.weighted_lag_sum_scaled(&entities), 0);

        // At least one entity is always eligible (v_i <= avg_vruntime()).
        let min_v = entities.iter().map(|&(v, _)| v).min().unwrap();
        assert!(min_v <= clock.avg_vruntime());

        // Dequeue everything and verify clean reset.
        for &(vrt, w) in &entities {
            clock.remove_entity(vrt, w);
        }
        assert!(clock.is_empty());
        assert_eq!(clock.avg_load(), 0);
        assert_eq!(clock.avg_vruntime_num(), 0);
    }

    #[test]
    fn cross_cpu_migration_lag_invariance_and_clamping() {
        // CPU A has virtual clock near 100_000 with 2 tasks.
        let mut cpu_a = WeightedVClock::new(100_000);
        cpu_a.add_entity(100_000, 1024);
        cpu_a.add_entity(100_000, 2048);
        assert_eq!(cpu_a.avg_vruntime(), 100_000);

        // Enqueue task T (weight=1024) with positive wakeup lag +300 on CPU A.
        let max_lag = 1_000;
        let t_vrt_a = cpu_a.enqueue_with_lag(300, 1024, max_lag);
        // Verify exact lag on CPU A: V_A' - t_vrt_a == +300.
        assert_eq!(cpu_a.entity_lag(t_vrt_a), 300);
        // Exact weighted lag sum on CPU A is 0!
        assert_eq!(
            cpu_a.weighted_lag_sum_scaled(&[(100_000, 1024), (100_000, 2048), (t_vrt_a, 1024)]),
            0
        );

        // Migrate T from CPU A to CPU B, whose virtual clock is completely different
        // (9_000_000) and has different existing load (weight = 512).
        let carried_lag = cpu_a.dequeue_capture_lag(t_vrt_a, 1024, max_lag);
        assert_eq!(carried_lag, 300);
        assert_eq!(cpu_a.avg_vruntime(), 100_000);

        let mut cpu_b = WeightedVClock::new(9_000_000);
        cpu_b.add_entity(9_000_000, 512);
        let t_vrt_b = cpu_b.enqueue_with_lag(carried_lag, 1024, max_lag);
        // T preserves its exact lag (+300) on CPU B despite different clock & load!
        assert_eq!(cpu_b.entity_lag(t_vrt_b), 300);
        assert_eq!(
            cpu_b.weighted_lag_sum_scaled(&[(9_000_000, 512), (t_vrt_b, 1024)]),
            0
        );

        // Extreme lag values are strictly clamped to [-max_lag, +max_lag].
        let mut cpu_c = WeightedVClock::new(500_000);
        cpu_c.add_entity(500_000, 1024);
        let vrt_pos = cpu_c.enqueue_with_lag(50_000, 1024, max_lag);
        assert_eq!(cpu_c.entity_lag(vrt_pos), max_lag);
        let cap_pos = cpu_c.dequeue_capture_lag(vrt_pos, 1024, max_lag);
        assert_eq!(cap_pos, max_lag);

        let vrt_neg = cpu_c.enqueue_with_lag(-50_000, 1024, max_lag);
        assert_eq!(cpu_c.entity_lag(vrt_neg), -max_lag);
        let cap_neg = cpu_c.dequeue_capture_lag(vrt_neg, 1024, max_lag);
        assert_eq!(cap_neg, -max_lag);
    }

    #[test]
    fn capacity_and_freq_invariant_vdelta_prime_vs_little() {
        let one_ms: u64 = 1_000_000;
        let weight: u32 = WEIGHT_BASE; // 1024

        // Prime (cap = 1024) vs Mid (cap = 512) vs Little (cap = 256).
        let dv_prime = scaled_vdelta(one_ms, 1024, weight);
        let dv_mid = scaled_vdelta(one_ms, 512, weight);
        let dv_little = scaled_vdelta(one_ms, 256, weight);

        assert_eq!(dv_prime, one_ms);
        assert_eq!(dv_mid, one_ms / 2);
        assert_eq!(dv_little, one_ms / 4);
        assert_eq!(dv_prime, dv_little * 4);

        // Equal work fairness: 4ms on Little (cap=256) == 1ms on Prime (cap=1024)!
        assert_eq!(
            scaled_vdelta(4 * one_ms, 256, weight),
            scaled_vdelta(one_ms, 1024, weight)
        );

        // Higher weight advances vruntime slower proportionally.
        let dv_2x_weight = scaled_vdelta(one_ms, 1024, weight * 2);
        assert_eq!(dv_2x_weight * 2, dv_prime);

        // Edge cases: zero delta, zero scale, zero weight (clamped to 1, no panic).
        assert_eq!(scaled_vdelta(0, 1024, weight), 0);
        assert_eq!(scaled_vdelta(one_ms, 0, weight), 0);
        assert_eq!(scaled_vdelta(100, 1024, 0), 102_400);

        // scaled_vslice never returns 0.
        assert_eq!(scaled_vslice(1, 1_000_000), 1);
        assert_eq!(scaled_vslice(4_000, 1024), 4_000);
        assert_eq!(scaled_vslice(4_000, 2048), 2_000);
    }

    #[test]
    fn dl_server_5_percent_cbs_throttling_and_replenishment() {
        let mut srv = DlServer::new_default();
        assert_eq!(srv.runtime_ns(), 50_000_000);
        assert_eq!(srv.period_ns(), 1_000_000_000);
        assert_eq!(srv.bandwidth_permille(), 50); // 5.0%
        assert!(srv.is_stopped());
        assert_eq!(srv.next_wakeup_ns(), None);

        // Fair tasks become runnable under RT saturation at t = 10ms.
        let t0 = 10_000_000u64;
        srv.start(t0);
        assert!(srv.is_active());
        assert_eq!(srv.runtime_left_ns(), 50_000_000);
        assert_eq!(srv.deadline_ns(), t0 + 1_000_000_000);
        // Zero-laxity defer point = deadline - runtime = t0 + 950ms.
        assert_eq!(srv.zero_laxity_ns(), Some(t0 + 950_000_000));

        // Serve 30ms of Fair work: still active with 20ms left.
        assert!(!srv.account_runtime(30_000_000, t0 + 30_000_000));
        assert!(srv.is_active());
        assert_eq!(srv.runtime_left_ns(), 20_000_000);

        // Serve remaining 20ms: exhausts 50ms budget -> Throttled!
        assert!(srv.account_runtime(20_000_000, t0 + 50_000_000));
        assert!(srv.is_throttled());
        assert_eq!(srv.runtime_left_ns(), 0);
        assert_eq!(srv.next_wakeup_ns(), Some(t0 + 1_000_000_000));

        // Cannot bypass throttle by calling replenish early or stop+start early!
        assert!(!srv.replenish_if_due(t0 + 500_000_000));
        assert!(srv.is_throttled());
        srv.stop();
        assert!(srv.is_stopped());
        srv.start(t0 + 500_000_000);
        assert!(srv.is_throttled(), "stop/start before deadline must not bypass CBS cap");

        // At deadline (t0 + 1000ms), server replenishes into a new period!
        let t1 = t0 + 1_000_000_000;
        assert!(srv.replenish_if_due(t1));
        assert!(srv.is_active());
        assert_eq!(srv.runtime_left_ns(), 50_000_000);
        assert_eq!(srv.deadline_ns(), t1 + 1_000_000_000);

        // Overdue replenishment (e.g., long idle or stall across multiple periods):
        // CBS postponement re-anchors to now + period (no burst backlog!).
        assert!(srv.account_runtime(50_000_000, t1 + 50_000_000));
        assert!(srv.is_throttled());
        let t_late = t1 + 5_500_000_000;
        assert!(srv.replenish_if_due(t_late));
        assert!(srv.is_active());
        assert_eq!(srv.deadline_ns(), t_late + 1_000_000_000);
        assert_eq!(srv.runtime_left_ns(), 50_000_000);
    }

    #[test]
    fn dl_server_cbs_admission_on_stop_start_and_zero_budget() {
        // Test CBS bandwidth protection when stopping with leftover runtime and
        // restarting late in the same period.
        let mut srv = DlServer::new(50_000_000, 1_000_000_000);
        srv.start(0);
        // Consume 20ms -> 30ms left, deadline = 1000ms.
        assert!(!srv.account_runtime(20_000_000, 20_000_000));
        srv.stop();

        // Restart at 100ms: 30ms in 900ms window (3.33% <= 5%) -> keeps deadline 1000ms & 30ms left.
        srv.start(100_000_000);
        assert!(srv.is_active());
        assert_eq!(srv.deadline_ns(), 1_000_000_000);
        assert_eq!(srv.runtime_left_ns(), 30_000_000);
        srv.stop();

        // Restart at 500ms: 30ms in 500ms window (6% > 5%) -> postpones deadline to 1500ms!
        srv.start(500_000_000);
        assert!(srv.is_active());
        assert_eq!(srv.deadline_ns(), 1_500_000_000);
        assert_eq!(srv.runtime_left_ns(), 50_000_000);

        // Zero-runtime server stays disabled cleanly.
        let mut disabled = DlServer::new(0, 1_000_000_000);
        disabled.start(100);
        assert!(disabled.is_stopped());
        assert_eq!(disabled.bandwidth_permille(), 0);
    }
}
