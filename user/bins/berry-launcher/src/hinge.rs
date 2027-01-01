//! 铰链命令是幂等快照，不是需要逐条重播的事件。只保留最新一条未确认命令。
use berry_guiproto as gp;

type Wire = [u8; 9];

#[derive(Default)]
pub struct Delivery {
    epoch: Option<u8>,
    observed: Option<Wire>,
    ack: Option<Wire>,
    pending: Option<(Wire, u64, usize)>,
}

impl Delivery {
    /// 仅 WM 世代变化使全部确认失效。普通的窗口移动和自己写入角度产生的
    /// 表变更不得把插值目标反向改成上一帧的中间值。
    pub fn external_change(&mut self, version: u32, band: &gp::Hinge) -> bool {
        let epoch = (version >> 24) as u8;
        if self.epoch.is_some_and(|e| e != epoch) { *self = Self::default(); }
        self.epoch = Some(epoch);
        let mut wire = [0; 9];
        if gp::encode_wm_hinge_req(&mut wire, band).is_none() { return false; }
        if self.observed.replace(wire) == Some(wire) || self.ack == Some(wire) { return false; }
        if self.pending.is_some_and(|(value, _, _)| value == wire) {
            self.pending = None;
            self.ack = Some(wire);
            return false;
        }
        self.ack = None;
        self.pending = None;
        true
    }

    pub fn deadline(&self) -> Option<u64> { self.pending.map(|(_, due, _)| due) }

    pub fn offer(&mut self, value: Wire, now: u64, send: impl FnOnce(&Wire) -> Option<u8>) {
        if self.ack == Some(value) { self.pending = None; return; }
        if let Some((old, due, retries)) = self.pending {
            if due > now {
                self.pending = Some((value, due, if old == value { retries } else { 0 }));
                return;
            }
            if old == value { return self.retry(now, send); }
        }
        self.attempt(value, now, 0, send);
    }

    pub fn retry(&mut self, now: u64, send: impl FnOnce(&Wire) -> Option<u8>) {
        if let Some((value, due, retries)) = self.pending {
            if now >= due { self.attempt(value, now, retries, send); }
        }
    }

    fn attempt(&mut self, value: Wire, now: u64, retries: usize, send: impl FnOnce(&Wire) -> Option<u8>) {
        const DELAYS: [u64; 3] = [16_000_000, 32_000_000, 64_000_000];
        self.pending = None;
        match send(&value) {
            Some(gp::ST_OK) => self.ack = Some(value),
            Some(gp::ST_BUSY) => {
                // BUSY 未落地，原有确认仍有效。退避是独立于绘制的闹钟，终点无后帧也可补送。
                if let Some(due) = DELAYS.get(retries).and_then(|delay| now.checked_add(*delay)) {
                    self.pending = Some((value, due, retries + 1));
                }
            }
            _ => self.ack = None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(angle_deg: u16) -> (gp::Hinge, Wire) {
        let h = gp::Hinge { x: 530, y: 0, w: 20, h: 0, angle_deg };
        let mut w = [0; 9];
        gp::encode_wm_hinge_req(&mut w, &h).unwrap();
        (h, w)
    }

    #[test]
    fn terminal_busy_retries_only_latest_without_redraw() {
        let mut d = Delivery::default();
        let (_, a) = sample(75);
        let (_, b) = sample(90);
        d.offer(a, 5, |_| Some(gp::ST_BUSY));
        let due = d.deadline().unwrap();
        d.offer(b, 8, |_| panic!("backoff"));
        d.retry(due - 1, |_| panic!("early"));
        d.retry(due, |v| { assert_eq!(*v, b); Some(gp::ST_OK) });
        assert_eq!(d.deadline(), None);
        d.offer(b, due + 1, |_| panic!("already delivered"));
        d.offer(a, due + 2, |_| Some(gp::ST_BUSY));
        for _ in 0..3 { d.retry(d.deadline().unwrap(), |_| Some(gp::ST_BUSY)); }
        assert_eq!(d.deadline(), None);
        d.offer(a, u64::MAX, |_| Some(gp::ST_BUSY));
        assert_eq!(d.deadline(), None);
    }

    #[test]
    fn wm_feedback_does_not_steal_animation_target_or_replay_after_restart() {
        let mut d = Delivery::default();
        let (h, value) = sample(75);
        assert!(d.external_change(1, &sample(90).0));
        d.offer(value, 0, |_| Some(gp::ST_OK));
        assert!(!d.external_change(2, &h));
        assert!(!d.external_change(3, &h));
        d.offer(value, 1, |_| panic!("echo"));
        d.offer(sample(85).1, 2, |_| Some(gp::ST_BUSY));
        assert!(d.external_change(0x0100_0001, &h));
        assert_eq!(d.deadline(), None);
        d.offer(value, 3, |_| Some(gp::ST_OK));
        assert_eq!(d.ack, Some(value));
    }
}
