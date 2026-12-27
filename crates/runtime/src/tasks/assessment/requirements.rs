//! Grant names identify immutable decision windows. Spending follows the missing
//! verifier result, even if a different check now uses its former name.
use super::{Assessment, MAX_CHECKS, TaskState, WorkflowRecord, digest, invalid, valid_digest};
use crate::{RuntimeError, Steering};
use milkdrift_blueprint::ProtectedCheck;
use milkdrift_persistence::review::Action;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

const FULL: &str =
    "The workflow cannot retain another displaced review account. Direct the work manually.";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::tasks) struct Displaced {
    balances: BTreeMap<String, (u16, u8)>,
    incomplete: bool,
}

impl Displaced {
    pub(in crate::tasks) fn is_empty(&self) -> bool {
        self.balances.is_empty() && !self.incomplete
    }
}

fn criterion(check: &ProtectedCheck) -> Result<String, RuntimeError> {
    digest(&(&check.verifier, &check.output, &check.positive))
}

pub(super) fn requirement(
    direction: &Steering,
    name: &str,
) -> Result<Option<String>, RuntimeError> {
    if direction.checks.is_empty() && name == "objective" {
        return digest(&"objective").map(Some);
    }
    direction
        .checks
        .iter()
        .find(|c| c.name == name)
        .map(criterion)
        .transpose()
}

pub(super) struct Allocation {
    pub(super) requirement: String,
    pub(super) rounds: u16,
    pub(super) streak: u8,
    pub(super) detached: Displaced,
}

impl Assessment {
    // Earlier writers charged each name independently. Disabling a grant
    // ends its authority but leaves every spent round to be accounted for.
    fn needs_binding(&self) -> bool {
        self.requirement.is_none() && (self.enabled || self.rounds != 0)
    }
}

impl WorkflowRecord {
    // Older writers did not identify an active grant's criterion. A truncated
    // decision window or an amendment after delegation can conceal a swap.
    pub(in crate::tasks) fn ambiguous_grants(&self) -> bool {
        if !self.assessment.values().any(Assessment::needs_binding) {
            return false;
        }
        let Some(direction) = &self.steering else {
            return true;
        };
        let mut decisions = direction.changes.iter();
        if decisions
            .next()
            .is_none_or(|d| d.action != Action::Enroll.as_str())
            || !decisions.any(|d| d.action == Action::Assess.as_str())
            || decisions.any(|d| d.action == Action::Amend.as_str())
        {
            return true;
        }
        let mut claimed = BTreeSet::new();
        self.assessment.iter().any(|(name, p)| {
            if !p.needs_binding() {
                return false;
            }
            if p.retired_requirement.is_some() {
                return true;
            }
            // A previous writer reported a frozen dispatch as entered. A
            // later entry cannot make that old running premise trustworthy.
            if p.source.is_some()
                && p.observed
                    .values()
                    .any(|o| o.entered && matches!(o.state, TaskState::Running | TaskState::Queued))
            {
                return true;
            }
            let Some(c) = direction.checks.iter().find(|c| &c.name == name) else {
                return !direction.checks.is_empty() || name != "objective";
            };
            !claimed.insert((&c.verifier, &c.output, &c.positive))
        })
    }

    pub(super) fn bind_earlier_grants(&mut self) -> Result<(), RuntimeError> {
        if !self.ambiguous_grants()
            && let Some(direction) = &self.steering
        {
            for (name, p) in &mut self.assessment {
                if p.needs_binding() {
                    p.requirement = requirement(direction, name)?;
                }
            }
        }
        Ok(())
    }

    // Compare the two complete directions at amendment. Waiting for the
    // next grant loses intermediate renames and can charge an unrelated
    // survivor after a swap. A replacement can clear stalls, never rounds.
    pub(super) fn amend_balances(&mut self, next: &Steering) -> Result<(), RuntimeError> {
        let Some(previous) = &self.steering else {
            return Ok(());
        };
        let criteria = |s: &Steering| {
            s.checks
                .iter()
                .map(criterion)
                .collect::<Result<BTreeSet<_>, RuntimeError>>()
        };
        let before = criteria(previous)?;
        let after = criteria(next)?;
        let mut balances = BTreeMap::new();
        for (key, rounds) in self
            .assessment
            .values()
            .filter_map(|p| Some((p.requirement.as_ref()?, p.rounds)))
            .chain(
                self.detached_reviews
                    .balances
                    .iter()
                    .map(|(key, p)| (key, p.0)),
            )
        {
            let spent = balances.entry(key.clone()).or_insert(0);
            *spent = (*spent).max(rounds);
        }
        // An omitted floor could have come from any retained account.
        // Actual spending is never discarded to make space for a grant.
        let unknown = if self.detached_reviews.incomplete {
            balances.values().copied().max().unwrap_or_default()
        } else {
            0
        };
        // A label can move in the same edit as its verdict changes. Once
        // exact survivors are set aside, any disappearing result could be
        // the predecessor of a new one. Preserve the largest possible floor
        // without combining independent accounts or charging aliases twice.
        let rounds = before
            .difference(&after)
            .map(|old| balances.get(old).copied().unwrap_or(unknown))
            .max()
            .unwrap_or_default();
        if rounds == 0 {
            return Ok(());
        }
        // Raise returning accounts first. Their old grants remain readable
        // and must never serve as a cheaper fallback on the next grant.
        let mut introduced: Vec<_> = after.difference(&before).collect();
        introduced.sort_by_key(|key| !balances.contains_key(*key));
        for key in introduced {
            let prior = balances.get(key);
            if prior.is_some_and(|spent| *spent >= rounds) {
                continue;
            }
            if prior.is_none() && self.detached_reviews.incomplete {
                // Freeing a slot cannot reconstruct an omitted balance.
                break;
            }
            if self.detached_reviews.balances.len() == MAX_CHECKS
                && !self.detached_reviews.balances.contains_key(key)
            {
                if prior.is_some() {
                    return Err(invalid(FULL));
                }
                // A new account without a retained floor cannot be granted.
                // The owner can still direct that work manually.
                self.detached_reviews.incomplete = true;
                break;
            }
            self.detached_reviews
                .balances
                .insert(key.clone(), (rounds, 0));
        }
        Ok(())
    }

    pub(super) fn allocation(
        &self,
        direction: &Steering,
        name: &str,
    ) -> Result<Allocation, RuntimeError> {
        let key = requirement(direction, name)?.ok_or_else(|| invalid("check absent"))?;
        if self.ambiguous_grants() {
            return Err(invalid(
                "Earlier review authority cannot be linked to a requirement. Review spending and direct work manually.",
            ));
        }
        if !self.assessment.contains_key(name) && self.assessment.len() >= MAX_CHECKS {
            return Err(invalid("the workflow already has eight review accounts"));
        }
        // Select the most recent owner of each account before replacing any
        // label. An older disabled grant can still show its original decisions.
        let mut accounts: BTreeMap<String, (&str, &Assessment)> = BTreeMap::new();
        for (label, p) in &self.assessment {
            let basis = match &p.requirement {
                Some(key) => key.clone(),
                None if !p.enabled && p.rounds == 0 => continue,
                None => requirement(direction, label)?
                    .ok_or_else(|| invalid("earlier grant is ambiguous"))?,
            };
            if (label != name && basis == key && (p.enabled || p.source.is_some()))
                || (label == name && basis != key && p.source.is_some())
            {
                return Err(invalid(
                    "close the outstanding review for this requirement before reassigning it",
                ));
            }
            if accounts
                .get(&basis)
                .is_none_or(|(_, prior)| (p.rounds, p.epoch) > (prior.rounds, prior.epoch))
            {
                accounts.insert(basis, (label, p));
            }
        }
        let mut detached = self.detached_reviews.clone();
        let spent = detached
            .balances
            .remove(&key)
            .or_else(|| accounts.get(&key).map(|(_, p)| (p.rounds, p.streak)));
        if spent.is_none() && detached.incomplete {
            return Err(invalid(
                "An earlier amendment exceeded the displaced review account limit. Spending for this requirement is unknown. Direct the work manually.",
            ));
        }
        let (rounds, streak) = spent.unwrap_or_default();
        if let Some((basis, (_, prior))) = accounts.iter().find(|(_, (label, _))| *label == name)
            && *basis != key
            && prior.rounds > 0
            && !detached.balances.contains_key(basis)
        {
            detached
                .balances
                .insert(basis.clone(), (prior.rounds, prior.streak));
            if detached.balances.len() > MAX_CHECKS {
                return Err(invalid(FULL));
            }
        }
        Ok(Allocation {
            requirement: key,
            rounds,
            streak,
            detached,
        })
    }

    pub(super) fn check_requirements(&self) -> Result<(), RuntimeError> {
        let corrupt = || {
            RuntimeError::InvalidHistory("invalid review requirement or displaced spending".into())
        };
        if self.detached_reviews.balances.len() > MAX_CHECKS
            || !self.detached_reviews.is_empty() && self.assessment.is_empty()
            || self
                .detached_reviews
                .balances
                .iter()
                .any(|(basis, (rounds, streak))| {
                    !valid_digest(basis)
                        || !(1..=32).contains(rounds)
                        || u16::from(*streak) > *rounds
                })
        {
            return Err(corrupt());
        }
        let mut enabled = BTreeSet::new();
        for (name, p) in &self.assessment {
            if let Some(basis) = &p.requirement
                && (!valid_digest(basis)
                    || p.enabled
                        && (!enabled.insert(basis)
                            || self.detached_reviews.balances.contains_key(basis)
                            || requirement(self.steering.as_ref().ok_or_else(corrupt)?, name)?
                                .as_ref()
                                != Some(basis)))
            {
                return Err(corrupt());
            }
        }
        Ok(())
    }
}
