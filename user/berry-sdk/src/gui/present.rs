//! 帧回执的可测试部分：宿主和 musl 使用同一套 wire 解码、相位及句柄清账逻辑。
use super::{Phase, PhaseError, PresentSeq};
use berry_guiproto as gp;
use berry_sys::Handle;

impl PresentSeq {
    /// 仅在尚未发送或对端明确拒收时使用；超时丢答不代表对端没收到。
    pub(super) fn abort_submit(&mut self) -> Result<(), PhaseError> {
        match self.phase {
            Phase::Submitted { frame_token: 0, .. } => {
                self.phase = Phase::Idle;
                Ok(())
            }
            other => Err(PhaseError::NotAllowed(other)),
        }
    }

    pub(super) fn require_callback(&self, token: u32) -> Result<(), PhaseError> {
        if token == 0 {
            return Err(PhaseError::ZeroToken);
        }
        match self.phase {
            Phase::Submitted { frame_token, .. } if frame_token == token => Ok(()),
            other => Err(PhaseError::NotAllowed(other)),
        }
    }

    pub(super) fn require_release(&self) -> Result<(), PhaseError> {
        match self.phase {
            Phase::FrameDone { .. } => Ok(()),
            other => Err(PhaseError::NotAllowed(other)),
        }
    }
}

/// 关收不能在首错处短路。协议外的 0 不是有效句柄，不交给内核。
pub(super) fn drain(handles: &[Handle], mut close: impl FnMut(Handle) -> i32) -> bool {
    let mut ok = true;
    for &handle in handles {
        if handle == 0 || close(handle) != 0 {
            ok = false;
        }
    }
    ok
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum SubmitStep {
    Ack(u32),
    Busy,
    Rejected(u8),
    Invalid,
    CloseFailed,
}

/// 只在已知的 1B 拒收应答后允许复用代际。空帧、错误长度、未知状态和
/// 非法随行均不能证明对端没有持有别名。保留未确认态，防止覆盖或重复提交。
pub(super) fn submit_reply(
    seq: &mut PresentSeq,
    bytes: &[u8],
    handles: &[Handle],
    close: impl FnMut(Handle) -> i32,
) -> Result<SubmitStep, PhaseError> {
    if !drain(handles, close) {
        return Ok(SubmitStep::CloseFailed);
    }
    if !handles.is_empty() {
        return Ok(SubmitStep::Invalid);
    }
    if let Some(token) = gp::parse_submit_ack(bytes) {
        seq.submit_acked(token)?;
        return Ok(SubmitStep::Ack(token));
    }
    match gp::parse_status_rep(bytes) {
        Some(gp::ST_BUSY) => Ok(SubmitStep::Busy),
        Some(status) if status != gp::ST_OK => {
            seq.abort_submit()?;
            Ok(SubmitStep::Rejected(status))
        }
        _ => Ok(SubmitStep::Invalid),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum ReleaseStep {
    Done,
    Busy,
    BadReply,
    CountMismatch,
    CloseFailed,
}

/// 启动清账和运行期共用。RETURN-ALL 没有客户端身份字段，允许空表和跨代别名。
/// 先处理实际收到的全部句柄，再解释不可信的 count；带句柄的 BUSY 不是重试指令。
pub(super) fn release_reply(
    bytes: &[u8],
    handles: &[Handle],
    close: impl FnMut(Handle) -> i32,
) -> ReleaseStep {
    if !drain(handles, close) {
        return ReleaseStep::CloseFailed;
    }
    match gp::parse_release_rep(bytes) {
        Some(rep) if rep.count == handles.len() && rep.count <= usize::from(gp::CREDITS_MAX) => {
            ReleaseStep::Done
        }
        Some(_) => ReleaseStep::CountMismatch,
        None if bytes == [gp::ST_BUSY] && handles.is_empty() => ReleaseStep::Busy,
        None => ReleaseStep::BadReply,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abort_only_pending_and_reuses_id() {
        let mut seq = PresentSeq::new();
        assert!(seq.abort_submit().is_err());
        let id = seq.begin_submit().unwrap();
        seq.abort_submit().unwrap();
        assert_eq!(seq.phase(), Phase::Idle);
        assert_eq!(seq.begin_submit(), Ok(id));
        seq.submit_acked(5).unwrap();
        let saved = seq.clone();
        assert!(seq.abort_submit().is_err());
        assert_eq!(seq, saved);
        seq.frame_done(1).unwrap();
        assert!(seq.abort_submit().is_err());
        assert_eq!(seq.require_release(), Ok(()));
    }

    #[test]
    fn busy_keeps_the_id_and_a_definite_refusal_allows_retry() {
        let mut seq = PresentSeq::new();
        let id = seq.begin_submit().unwrap();
        let pending = seq.clone();
        assert_eq!(
            submit_reply(&mut seq, &[gp::ST_BUSY], &[], |_| panic!()),
            Ok(SubmitStep::Busy)
        );
        assert_eq!(seq, pending);
        assert_eq!(
            submit_reply(&mut seq, &[gp::ST_FULL], &[], |_| panic!()),
            Ok(SubmitStep::Rejected(gp::ST_FULL))
        );
        assert_eq!(seq.begin_submit(), Ok(id));
        let mut reply = [0; 8];
        gp::encode_submit_ack(&mut reply, 19);
        assert_eq!(
            submit_reply(&mut seq, &reply, &[], |_| panic!()),
            Ok(SubmitStep::Ack(19))
        );
        assert_eq!(seq.require_callback(19), Ok(()));
    }

    #[test]
    fn ambiguous_submit_never_authorizes_reuse() {
        let mut seq = PresentSeq::new();
        seq.begin_submit().unwrap();
        let pending = seq.clone();
        let mut ack = [0; 8];
        gp::encode_submit_ack(&mut ack, 0);
        assert_eq!(
            submit_reply(&mut seq, &ack, &[], |_| panic!()),
            Err(PhaseError::ZeroToken)
        );
        for bytes in [&[][..], &[gp::ST_OK], &[0xff], &ack[..ack.len() - 1]] {
            assert_eq!(
                submit_reply(&mut seq, bytes, &[], |_| panic!()),
                Ok(SubmitStep::Invalid)
            );
            assert_eq!(seq, pending);
            assert!(seq.begin_submit().is_err());
        }
        gp::encode_submit_ack(&mut ack, 19);
        let mut closed = Vec::new();
        let result = submit_reply(&mut seq, &ack, &[8, 9], |h| {
            closed.push(h);
            0
        });
        assert_eq!(closed, [8, 9]);
        assert_eq!(result, Ok(SubmitStep::Invalid));
        assert_eq!(seq, pending);
    }

    #[test]
    fn callback_and_release_require_the_right_phase_and_token() {
        let mut seq = PresentSeq::new();
        assert!(seq.require_callback(5).is_err());
        assert!(seq.require_release().is_err());
        seq.begin_submit().unwrap();
        assert!(seq.require_callback(5).is_err());
        assert!(seq.require_release().is_err());
        seq.submit_acked(5).unwrap();
        assert_eq!(seq.require_callback(0), Err(PhaseError::ZeroToken));
        assert!(seq.require_callback(6).is_err());
        assert!(seq.require_release().is_err());
        assert_eq!(seq.require_callback(5), Ok(()));
        seq.frame_done(2).unwrap();
        assert!(seq.require_callback(5).is_err());
        assert_eq!(seq.require_release(), Ok(()));
        seq.released().unwrap();
        assert!(seq.require_release().is_err());
    }

    fn release(ids: &[u32], handles: &[Handle]) -> ReleaseStep {
        let mut frame = [0; 32];
        let len = gp::encode_release_rep(&mut frame, ids).unwrap();
        let mut closed = Vec::new();
        let step = release_reply(&frame[..len], handles, |h| {
            closed.push(h);
            0
        });
        assert_eq!(closed, handles);
        step
    }

    #[test]
    fn return_all_requires_exact_attachments_including_empty() {
        use ReleaseStep::*;
        assert_eq!(release(&[], &[]), Done);
        assert_eq!(release(&[], &[11]), CountMismatch);
        assert_eq!(release(&[7], &[]), CountMismatch);
        assert_eq!(release(&[7], &[11]), Done);
        assert_eq!(release(&[7], &[11, 12]), CountMismatch);
        assert_eq!(release(&[7, 9], &[11]), CountMismatch);
        assert_eq!(release(&[7, 9], &[11, 12]), Done);
        // 不同批次可复用编号；返回列表只证明计数，非属主凭据。
        assert_eq!(release(&[9, 9], &[11, 12]), Done);
        assert_eq!(release(&[7, 8, 9], &[11, 12, 13]), CountMismatch);
    }

    #[test]
    fn malformed_and_busy_replies_never_skip_cleanup() {
        use ReleaseStep::*;
        assert_eq!(release_reply(&[gp::ST_BUSY], &[], |_| panic!()), Busy);
        for bytes in [
            &[][..],
            &[gp::ST_OK, 1, 0, 0],
            &[gp::ST_BUSY],
            &[gp::ST_BAD],
        ] {
            let mut closed = Vec::new();
            let result = release_reply(bytes, &[11, 12], |h| {
                closed.push(h);
                0
            });
            assert_eq!(result, BadReply);
            assert_eq!(closed, [11, 12]);
        }
    }

    #[test]
    fn close_failure_or_zero_does_not_strand_the_rest() {
        let mut closed = Vec::new();
        let result = release_reply(&[], &[11, 0, 12], |h| {
            closed.push(h);
            if h == 11 {
                -1
            } else {
                0
            }
        });
        assert_eq!(result, ReleaseStep::CloseFailed);
        assert_eq!(closed, [11, 12]);
        assert!(!drain(&[0], |_| panic!()));
        assert!(!drain(&[11], |_| -1));
    }
}
