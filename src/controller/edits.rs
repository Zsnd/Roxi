//! A UI action may wait behind an earlier edit while the worker polls the core.
//! Preserve the settings shown when saving so unrelated edits can be merged.
use crate::model::{Action, Rule, Settings};
use anyhow::{Context, Result, ensure};

const CONFLICT: &str = "该设置已变更，请核对后重新保存";

pub(super) struct Request {
    pub action: Action,
    base: Option<Box<Settings>>,
}

impl From<Action> for Request {
    fn from(action: Action) -> Self {
        Self { action, base: None }
    }
}

impl Request {
    pub fn edit(action: Action, base: &Settings) -> Self {
        Self {
            action,
            base: Some(Box::new(base.clone())),
        }
    }

    pub fn resolve(mut self, current: &Settings, pending: bool) -> Result<Action> {
        let Some(base) = self.base else {
            return Ok(self.action);
        };
        ensure!(!pending, "请先处理待确认的操作，再重新保存");
        if *base == *current {
            return Ok(self.action);
        }
        let connect = matches!(self.action, Action::SaveAndConnect(_));
        if let Action::Save(next) | Action::SaveAndConnect(next) = &mut self.action {
            // Save-and-connect always targets the server the user actually saw.
            ensure!(
                !connect || current.server == base.server || current.server == next.server,
                CONFLICT
            );
            // Keep the entire server selection atomic. A delayed edit must
            // never put an old active node back after a background handoff.
            let same_nodes = |a: &Settings, b: &Settings| {
                a.server == b.server && a.backups == b.backups && a.auto_switch == b.auto_switch
            };
            if same_nodes(&base, next) {
                next.server.clone_from(&current.server);
                next.backups.clone_from(&current.backups);
                next.auto_switch = current.auto_switch;
            } else {
                ensure!(
                    same_nodes(&base, current) || same_nodes(current, next),
                    CONFLICT
                );
            }
            merge(&base.policy, &current.policy, &mut next.policy)?;
            merge(&base.capture, &current.capture, &mut next.capture)?;
            merge(&base.proxy_port, &current.proxy_port, &mut next.proxy_port)?;
            merge(&base.adaptive, &current.adaptive, &mut next.adaptive)?;
            merge(&base.autostart, &current.autostart, &mut next.autostart)?;
            merge_rules(&base.rules, &current.rules, &mut next.rules)?;
            next.was_running = current.was_running;
        }
        Ok(self.action)
    }
}

fn merge<T: Eq + Clone>(base: &T, current: &T, next: &mut T) -> Result<()> {
    if base == next {
        next.clone_from(current);
    } else {
        ensure!(current == base || current == next, CONFLICT);
    }
    Ok(())
}

fn merge_rules(base: &[Rule], current: &[Rule], next: &mut Vec<Rule>) -> Result<()> {
    if current == base || current == next {
        return Ok(());
    }
    // Each rule control adds one rule, edits one, or removes one. Match the
    // original row including its values, not an index that may have shifted.
    let mut merged = current.to_vec();
    let i = base
        .iter()
        .zip(next.iter())
        .take_while(|(a, b)| a == b)
        .count();
    match (&base[i..], &next[i..]) {
        ([], []) => {}
        ([], [new]) => {
            if !merged.contains(new) {
                merged.push(new.clone());
            }
        }
        ([old, rest @ ..], tail) => {
            let index = merged.iter().position(|r| r == old).context(CONFLICT)?;
            match tail {
                [new, other @ ..] if rest == other => merged[index] = new.clone(),
                other if rest == other => {
                    merged.remove(index);
                }
                _ => anyhow::bail!(CONFLICT),
            }
        }
        _ => anyhow::bail!(CONFLICT),
    }
    *next = merged;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Capture, Policy, parse_link};

    #[test]
    fn save_and_connect_preserves_prior_options_without_switching_to_an_unseen_server() -> Result<()>
    {
        let base = Settings {
            server: Some(parse_link("hy2://test@one.example.org")?),
            ..Default::default()
        };
        let mut current = Settings {
            adaptive: false,
            autostart: true,
            capture: Capture::Tun,
            policy: Policy::Global,
            ..base.clone()
        };
        let connect = || Request::edit(Action::SaveAndConnect(base.clone()), &base);
        let Action::SaveAndConnect(merged) = connect().resolve(&current, false)? else {
            panic!("lost connect intent");
        };
        assert!(merged == current);
        current.server = Some(parse_link("hy2://test@two.example.org")?);
        assert!(connect().resolve(&current, false).is_err());
        let next = Settings {
            policy: Policy::Direct,
            ..base.clone()
        };
        assert!(
            Request::edit(Action::Save(next), &base)
                .resolve(&current, false)
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn queued_rule_edit_and_delete_follow_the_original_after_a_prior_deletion() -> Result<()> {
        let base: Vec<_> = ["a.test", "b.test", "c.test"]
            .map(|name| Rule {
                value: name.into(),
                ..Default::default()
            })
            .into();
        let current = &base[1..];
        let mut edit = base.clone();
        edit[1].enabled = false;
        merge_rules(&base, current, &mut edit)?;
        assert_eq!(edit.len(), 2);
        assert_eq!(edit[0].value, "b.test");
        assert!(!edit[0].enabled);
        assert_eq!(edit[1], base[2]);
        let mut delete = base.clone();
        delete.pop();
        merge_rules(&base, &edit, &mut delete)?;
        assert_eq!(delete, edit[..1]);
        let mut stale = base.clone();
        stale[0].enabled = false;
        assert!(merge_rules(&base, current, &mut stale).is_err());
        Ok(())
    }
}
