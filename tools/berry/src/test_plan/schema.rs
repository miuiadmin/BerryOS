//! Parse and validate the entire document *before* touching the console.
use super::{require, BerryError, Result, SCHEMA};
use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Plan {
    pub schema: String,
    pub id: String,
    pub steps: Vec<Step>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(super) enum Kind {
    Tree,
    Snapshot,
    Tap,
    Swipe,
    Input,
    Shell,
    Sleep,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub(super) enum TargetId {
    Node(u32),
    Binding(String),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Step {
    pub id: String,
    pub kind: Kind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_id: Option<TargetId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    pub assert: Assertion,
    pub timeout_ms: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Assertion {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contains: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matches: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stable: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
}

fn valid_id(id: &str) -> bool {
    (1..=48).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

impl Plan {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let input =
            std::str::from_utf8(bytes).map_err(|_| BerryError::protocol("plan is not UTF-8"))?;
        let mut budget = serde_saphyr::Budget::default();
        budget.max_depth = 8;
        budget.max_anchors = 0;
        budget.max_aliases = 0;
        budget.max_merge_keys = 0;
        let mut options = serde_saphyr::Options::default();
        options.budget = Some(budget);
        let plan: Self = serde_saphyr::from_str_with_options(input, options)
            .map_err(|e| BerryError::protocol(format!("test plan YAML: {e}")))?;
        plan.validate()?;
        Ok(plan)
    }

    pub fn validate(&self) -> Result<()> {
        require(
            self.schema == SCHEMA && valid_id(&self.id),
            "invalid schema or plan id",
        )?;
        require((1..=64).contains(&self.steps.len()), "expected 1..64 steps")?;
        let mut ids = HashSet::new();
        // GUI8 publishes one tree per boot; a mutation consumes that export.
        let mut exported = false;
        let mut tree = None;
        for step in &self.steps {
            require(
                valid_id(&step.id) && ids.insert(&step.id),
                "invalid or duplicate step id",
            )?;
            step.validate(tree)
                .map_err(|e| BerryError::protocol(format!("{}: {e}", step.id)))?;
            match step.kind {
                Kind::Tree => {
                    require(!exported, "GUI8 tree already exported")?;
                    tree = Some(step.id.as_str());
                    exported = true;
                }
                Kind::Tap | Kind::Input | Kind::Swipe => tree = None,
                _ => {}
            }
        }
        Ok(())
    }
}

impl Step {
    fn validate(&self, tree: Option<&str>) -> Result<()> {
        use Kind::*;
        let target = self.target.as_deref();
        let action = matches!(self.kind, Tap | Swipe | Input);
        require(
            (1..=60_000).contains(&self.timeout_ms),
            "timeout_ms outside 1..60000",
        )?;
        let valid_target = match &self.target_id {
            None => !action,
            Some(TargetId::Node(n)) => action && *n > 0,
            Some(TargetId::Binding(name)) => self.kind == Tap && name == "SEMTARGET",
        };
        require(valid_target, "invalid target_id")?;
        require(
            (self.kind == Input) == self.text.is_some(),
            "invalid text field",
        )?;
        require(
            matches!(self.kind, Shell | Swipe | Sleep) || self.args.is_empty(),
            "unexpected args",
        )?;
        if action {
            require(
                tree.is_some() && target == tree,
                "action requires a prior unconsumed tree",
            )?;
        }
        let a = &self.assert;
        let output = a.contains.is_some() || a.matches.is_some();
        require(
            a.contains.is_none() || a.matches.is_none(),
            "choose contains or matches",
        )?;
        require(
            a.stable.is_none() || (a.stable == Some(true) && !output),
            "invalid stable assertion",
        )?;
        require(
            a.exit_code.is_none() || self.kind == Shell,
            "exit_code requires shell",
        )?;
        if let Some(pattern) = a.contains.as_ref().or(a.matches.as_ref()) {
            require(
                !pattern.trim().is_empty()
                    && pattern.len() <= 256
                    && !pattern.contains(['\r', '\n', '\0']),
                "bad pattern",
            )?;
            a.regex()?;
        }
        let ok = match self.kind {
            Tree => target.is_none() && output,
            Snapshot => {
                if output {
                    target.is_some() && target == tree
                } else {
                    target.is_none() && a.stable.is_some() && self.stable_delay_ms().is_some()
                }
            }
            Tap => output,
            Swipe => {
                output
                    && self.args.len() == 1
                    && matches!(self.args[0].as_str(), "left" | "right" | "up" | "down")
            }
            Input => {
                output
                    && self.text.as_ref().is_some_and(|s| {
                        (1..=64).contains(&s.len())
                            && s.bytes().all(|b| b.is_ascii_graphic() || b == b' ')
                            && !s.contains("SEMDISPATCH")
                            && !s.contains("BUISWAP")
                    })
            }
            Sleep => target.is_none() && a.stable.is_some() && self.stable_delay_ms().is_some(),
            Shell => {
                // Never pass an arbitrary command line, expression or script to bsh.
                (output || a.exit_code.is_some())
                    && a.stable.is_none()
                    && matches!(
                        target,
                        Some(
                            "uname"
                                | "sysinfo"
                                | "pwd"
                                | "uptime"
                                | "echo"
                                | "type"
                                | "free"
                                | "ps"
                                | "ls"
                        )
                    )
                    && self.args.len() <= 8
                    && self.args.join(" ").len() <= 96
                    && self.args.iter().all(|s| {
                        !s.is_empty()
                            && s.bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b"._-/".contains(&b))
                    })
            }
        };
        require(ok, "invalid step parameters or missing assertion")
    }

    /// Minimum delay between two captures, shared by preflight, the live
    /// runner and replay. A label snapshot is a single shot, not a delay.
    pub fn stable_delay_ms(&self) -> Option<u64> {
        if self.kind == Kind::Snapshot && self.assert.stable == Some(true) {
            return (120 < self.timeout_ms).then_some(120);
        }
        if self.kind != Kind::Sleep {
            return None;
        }
        let [s] = self.args.as_slice() else {
            return None;
        };
        s.parse()
            .ok()
            .filter(|n| (1..=5000).contains(n) && *n < self.timeout_ms)
    }
}

impl Assertion {
    fn regex(&self) -> Result<Option<Regex>> {
        self.matches
            .as_deref()
            .map(|p| {
                RegexBuilder::new(p)
                    .size_limit(1 << 20)
                    .build()
                    .map_err(|e| BerryError::protocol(format!("matches: {e}")))
            })
            .transpose()
    }

    pub fn check(&self, lines: &[String]) -> Result<()> {
        let re = self.regex()?;
        if self.contains.is_some() || re.is_some() {
            require(
                lines.iter().any(|line| {
                    !line.trim().is_empty()
                        && (self.contains.as_ref().is_some_and(|s| line.contains(s))
                            || re.as_ref().is_some_and(|r| r.is_match(line)))
                }),
                "output assertion failed",
            )?;
        }
        Ok(())
    }
}
