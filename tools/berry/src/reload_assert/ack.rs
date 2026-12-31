//! The bsh UserDebug lane emits one ACK per request and a matching stable
//! line only for applied ACKs. Neither line contains P0 records or an app id.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AckView {
    pub request: u64,
    pub status: String,
    pub generation: u64,
    pub frame: u64,
    pub steady: bool,
}

impl AckView {
    pub(crate) fn confirmed(&self) -> bool {
        self.status == "applied" && self.steady
    }

    fn follows(&self, previous: &Self) -> bool {
        // GuestAppReloadSession consumes rejected request ids too. Reapplying
        // identical bytes is a successful no-op: both coordinates stay put.
        self.request > previous.request
            && (previous.status != "applied" || previous.steady)
            && ((self.generation, self.frame) == (previous.generation, previous.frame)
                || (self.status == "applied"
                    && previous.generation.checked_add(1) == Some(self.generation)
                    && previous.frame.checked_add(1) == Some(self.frame)))
    }
}

fn ack_line(line: &str) -> Option<AckView> {
    let (fields, diagnostic) = line
        .strip_prefix("APP_RELOAD ACK ")?
        .split_once(" diagnostic=")?;
    let mut fields = fields.split_ascii_whitespace();
    let number = |field: &str, name: &str| {
        let value = field.strip_prefix(name)?;
        value.bytes().all(|b| b.is_ascii_digit()).then_some(())?;
        value.parse::<u64>().ok()
    };
    let request = number(fields.next()?, "request=")?;
    let status = fields.next()?.strip_prefix("status=")?;
    let generation = number(fields.next()?, "generation=")?;
    let frame = number(fields.next()?, "committed_frame=")?;
    if fields.next().is_some()
        || diagnostic.is_empty()
        || diagnostic.contains('=')
        || request == 0
        || status.is_empty()
        || (status == "applied" && (generation == 0 || frame == 0))
    {
        return None;
    }
    Some(AckView {
        request,
        status: status.into(),
        generation,
        frame,
        steady: false,
    })
}

pub(crate) enum Window<'a> {
    History,
    /// Only bytes appended after sending one command; never borrow a prior ACK.
    Fresh(Option<&'a AckView>),
}

pub(crate) fn scan(log: &[u8], window: Window<'_>) -> Result<Option<AckView>, &'static str> {
    let mut latest: Option<AckView> = None;
    for raw in String::from_utf8_lossy(log).split_inclusive('\n') {
        let line = raw.trim_ascii();
        let is_ack = line.starts_with("APP_RELOAD ACK");
        if !is_ack && !line.starts_with("dev-loop: semantic-stable") {
            continue;
        }
        if !raw.ends_with('\n') {
            // A live writer may still finish the line. In history a partial
            // receipt must not trigger a second automatic fixture reload.
            return match window {
                Window::History => Err("partial reload receipt"),
                Window::Fresh(_) => Ok(None),
            };
        }
        if is_ack {
            let ack = ack_line(line).ok_or("malformed APP_RELOAD ACK")?;
            let previous = match window {
                Window::History => latest.as_ref(),
                Window::Fresh(previous) => {
                    // Both shell adapters send exactly last_request_id + 1.
                    let last = previous.map_or(0, |p| p.request);
                    if latest.is_some() || last.checked_add(1) != Some(ack.request) {
                        return Err("unexpected fresh APP_RELOAD request");
                    }
                    previous
                }
            };
            if previous.is_some_and(|p| !ack.follows(p)) {
                return Err("out-of-order APP_RELOAD ACK");
            }
            latest = Some(ack);
        } else {
            let ack = latest.as_mut().ok_or("semantic-stable before ACK")?;
            let expected = format!(
                "dev-loop: semantic-stable generation={} frame={} nodes=ok",
                ack.generation, ack.frame
            );
            if ack.status != "applied" || ack.steady || line != expected {
                return Err("duplicate or mismatched semantic-stable receipt");
            }
            ack.steady = true;
        }
    }
    Ok(latest)
}

/// Inspect the latest ACK, including rejections, without treating it as proof.
pub fn parse_latest_ack(log: &[u8]) -> Option<AckView> {
    scan(log, Window::History).ok().flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACK: &str = "APP_RELOAD ACK request=1 status=applied generation=1 committed_frame=1 diagnostic=committed\r\n";
    const STABLE: &str = "dev-loop: semantic-stable generation=1 frame=1 nodes=ok\r\n";

    #[test]
    fn only_a_complete_matching_pair_confirms_an_ack() {
        let pair = format!("{ACK}noise\n{STABLE}");
        let live = scan(pair.as_bytes(), Window::Fresh(None)).unwrap().unwrap();
        assert!(live.confirmed());
        assert_eq!(parse_latest_ack(pair.as_bytes()), Some(live));
        for bad in [
            ACK.to_string(),
            format!("{ACK}launcher: SEMTREE end n=1 p=1\nberryctl: tree-query done\n"),
            format!("{STABLE}{ACK}"),
            format!("{pair}{STABLE}"),
            format!("{pair}APP_RELOAD ACK request=2\n"),
            pair.replace("applied", "stale"),
            pair.replace("request=1", "request=0"),
            pair.replace("request=1", "request=+1"),
            pair.replace("request=1", "request=1 request=2"),
            pair.replace("diagnostic=committed", "diagnostic=committed app=OTHER"),
            pair.replace("status=applied", "status=stale status=applied"),
            pair.replace("stable generation=1", "stable generation=2"),
            pair.replace(" frame=1", " frame=2"),
            pair.replace("nodes=ok", "nodes=bad"),
            pair.replace("nodes=ok", "nodes=bad nodes=ok"),
        ] {
            assert!(
                !parse_latest_ack(bad.as_bytes()).is_some_and(|a| a.confirmed()),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn rejected_attempt_consumes_request_but_not_generation_or_frame() {
        let first = format!("{ACK}{STABLE}");
        let rejection = ACK
            .replace("request=1", "request=2")
            .replace("applied", "stale")
            .replace("committed\r", "rejected\r");
        let history = format!("{first}{rejection}");
        let previous = parse_latest_ack(history.as_bytes()).unwrap();
        assert!(!previous.confirmed());
        let third = first
            .replace("request=1", "request=3")
            .replace("generation=1", "generation=2")
            .replace("frame=1", "frame=2");
        let ack = scan(third.as_bytes(), Window::Fresh(Some(&previous)))
            .unwrap()
            .unwrap();
        assert!(ack.confirmed());
        assert_eq!((ack.request, ack.generation, ack.frame), (3, 2, 2));
        assert_eq!(
            parse_latest_ack(format!("{history}{third}").as_bytes()),
            Some(ack)
        );
    }

    #[test]
    fn fresh_window_rejects_replay_and_allows_a_new_noop_request() {
        let pair = format!("{ACK}{STABLE}");
        let previous = parse_latest_ack(pair.as_bytes()).unwrap();
        let fresh = |text: &str| scan(text.as_bytes(), Window::Fresh(Some(&previous)));
        let next = pair.replace("request=1", "request=2");
        assert!(fresh(&next).unwrap().unwrap().confirmed());
        assert!(fresh(next.trim_end()).unwrap().is_none());
        assert!(fresh(&pair).is_err());
        assert!(fresh(&next.replace("request=2", "request=3")).is_err());
        assert!(fresh(STABLE).is_err());
        assert!(fresh(&format!("{next}{}", next.replace("request=2", "request=3"))).is_err());
        assert!(fresh(&next.replace("generation=1", "generation=2")).is_err());
        for bad in [
            format!("{pair}{pair}"),
            format!("{next}{pair}"),
            format!("{ACK}{next}"),
        ] {
            assert!(scan(bad.as_bytes(), Window::History).is_err(), "{bad:?}");
        }
    }
}
