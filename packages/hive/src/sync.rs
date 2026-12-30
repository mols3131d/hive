//! Explicit, operator-only sequential handoff. No host access from ordinary
//! workspace operations. Each lifecycle call takes and drops its own lock.
mod args;
mod control;
mod github;
mod handoff;
mod package;
mod view;

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::cli::CommonOptions;
use crate::diagnostics::{self, Stage};
use crate::dolt::{self, is_uuid};
use crate::error::{ErrorCode, HiveError};
use crate::workspace::runtime::{token as nonce, transfer};

pub(crate) use args::SyncCommand;
use args::{Device, Enrollment};
use control::{Anchor, Attempt, Chain, Decision, Offer, Outcome, Pair, Published};
use package::digest;

// Field order is part of the v1 signed pair and the persisted journal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Github {
    repo: String,
    repo_id: u64,
    node_id: String,
    account: String,
    release_id: u64,
    control_branch: String,
}

// A single-parent commit still needs its signature and transition verified.
#[derive(Debug, Clone)]
struct Commit {
    oid: String,
    parent: String,
    body: Vec<u8>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum Phase {
    // Never reuse an approval, even after a local abort at the same revisions.
    Owned { nonce: String },
    Waiting,
    Frozen(Attempt),
    Uploading(Attempt),
    Publishing(Offer),
    Offered(Published),
    Received(Published),
    Accepting(Published),
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    pair: Pair,
    device: Device,
    root: Option<PathBuf>,
    anchor: Anchor,
    phase: Phase,
}

const RETIRED_TRANSFER: &str = "This transfer includes private files. Preserve all copies and resolve it with the original Hive version.";

fn unverified() -> HiveError {
    HiveError::new(
        ErrorCode::AuthorityUnverified,
        "Could not verify the handoff, exact local state or signed control history. Preserve all copies and inspect sync status.",
    )
}

fn invalid(message: &'static str) -> HiveError {
    HiveError::new(ErrorCode::InvalidArgument, message)
}

fn bytes(value: &impl Serialize) -> Result<Vec<u8>, HiveError> {
    serde_json::to_vec(value).map_err(|_| unverified())
}

fn approve(expected: &str, actual: &str) -> Result<(), HiveError> {
    if expected != actual {
        return Err(HiveError::new(
            ErrorCode::StaleRevision,
            "Approval differs from the current selection. Review a fresh preview.",
        ));
    }
    Ok(())
}

impl Phase {
    fn required_access(&self) -> transfer::RequiredAccess {
        use transfer::RequiredAccess;
        match self {
            Self::Owned { .. } => RequiredAccess::Active,
            Self::Waiting => RequiredAccess::Waiting,
            Self::Frozen(_) | Self::Uploading(_) | Self::Publishing(_) | Self::Offered(_) => {
                RequiredAccess::Frozen
            }
            Self::Received(_) | Self::Accepting(_) => RequiredAccess::Incoming,
        }
    }

    fn can_activate(&self, chain: &Chain) -> bool {
        let (Self::Received(p) | Self::Accepting(p)) = self else {
            return false;
        };
        match &chain.pending {
            Some(pending) => pending == p,
            None => {
                matches!(self, Self::Accepting(_))
                    && matches!(&chain.outcome, Some(Outcome::Accepted(accepted)) if accepted == p)
            }
        }
    }

    fn can_retire(&self, outcome: &Outcome) -> bool {
        match (self, outcome) {
            (Self::Waiting, Outcome::Aborted(_) | Outcome::Cancelled(_)) => true,
            (Self::Received(local) | Self::Accepting(local), Outcome::Cancelled(p)) => local == p,
            (Self::Publishing(local), Outcome::Accepted(p)) => local == &p.offer,
            (Self::Offered(local), Outcome::Accepted(p)) => local == p,
            _ => false,
        }
    }
}

impl Journal {
    fn load(id: &str) -> Result<Self, HiveError> {
        Self::load_observed(id).map(|(journal, _)| journal)
    }

    fn load_observed(id: &str) -> Result<(Self, transfer::Observation), HiveError> {
        if !is_uuid(id) {
            return Err(invalid("Supply a canonical workspace UUID."));
        }
        let current = transfer::read(id)?.ok_or_else(|| {
            HiveError::new(ErrorCode::NotFound, "This installation is not enrolled.")
        })?;
        let journal: Self = serde_json::from_str(&current.journal).map_err(|_| unverified())?;
        if journal.pair.workspace_id != id || journal.encode()? != current.journal {
            return Err(unverified());
        }
        Ok((journal, current))
    }

    fn encode(&self) -> Result<String, HiveError> {
        serde_json::to_string(self).map_err(|_| unverified())
    }

    fn enroll(id: &str, root: Option<&Path>, args: &Enrollment) -> Result<Value, HiveError> {
        if !is_uuid(id)
            || !args.approve_pair
            || args.source_key == args.receiver_key
            || !crate::config_git::is_full_lowercase_oid(&args.seed)
            || args.seed.len() != 40
            || root.is_some() != (args.device == Device::Source)
        {
            return Err(invalid(
                "Check the approved pair, keys and seed. Only the initial source requires --workspace.",
            ));
        }
        if let Some(path) = root {
            crate::local_path::json_path(path)?;
            if !path.is_absolute()
                || std::fs::canonicalize(path)
                    .map_err(|_| unverified())?
                    .as_os_str()
                    != path.as_os_str()
            {
                return Err(invalid("Supply the canonical absolute workspace path."));
            }
        }
        let pair = Pair {
            workspace_id: id.to_owned(),
            github: Github {
                repo: args.repo.clone(),
                repo_id: args.repo_id,
                node_id: args.node_id.clone(),
                account: args.account.clone(),
                release_id: args.release_id,
                control_branch: args.control_branch.clone(),
            },
            source_key: args.source_key.clone(),
            receiver_key: args.receiver_key.clone(),
            seed: args.seed.clone(),
        };
        package::check_keys(pair.key(args.device), pair.key(args.device.peer()))?;
        pair.github.preflight(&pair.seed, &pair.seed)?;
        let journal = Self {
            pair,
            device: args.device,
            root: root.map(Path::to_owned),
            anchor: Anchor {
                owner: Device::Source,
                generation: 0,
                tip: args.seed.clone(),
            },
            phase: if root.is_some() {
                Phase::Owned { nonce: nonce()? }
            } else {
                Phase::Waiting
            },
        };
        let next = journal.encode()?;
        match root {
            Some(path) => transfer::enroll(id, path, &next)?,
            None => transfer::reserve(id, &next)?,
        }
        journal.status(None)
    }

    fn root(&self) -> Result<&Path, HiveError> {
        self.root.as_deref().ok_or_else(unverified)
    }

    fn next(&self, phase: Phase) -> Self {
        Self {
            phase,
            ..self.clone()
        }
    }

    fn advance(&self, phase: Phase) -> Result<Self, HiveError> {
        let next = self.next(phase);
        transfer::advance(&self.pair.workspace_id, &self.encode()?, &next.encode()?)?;
        Ok(next)
    }

    fn chain(&self) -> Result<Chain, HiveError> {
        let commits = self.pair.github.chain(&self.anchor.tip)?;
        Chain::verify(&self.pair, &self.anchor, commits, |_, _| Ok(()))
    }

    fn publish_decision(&self, chain: &Chain, decision: Decision) -> Result<String, HiveError> {
        let (parent, body) = chain.signed_decision(&self.pair, self.device, decision)?;
        self.pair.github.publish(parent, &body)
    }

    // A checkpoint can only move a blocked installation into waiting.
    // Only the first completed generation can resolve a local transfer.
    fn catch_up(&self) -> Result<Value, HiveError> {
        if matches!(
            self.phase,
            Phase::Owned { .. } | Phase::Frozen(_) | Phase::Uploading(_)
        ) {
            return Err(unverified());
        }
        let prefix = self.pair.github.checkpoint_prefix(&self.anchor.tip)?;
        let chain = Chain::verify(&self.pair, &self.anchor, prefix, |anchor, outcome| {
            let first = self.anchor.generation.checked_add(1) == Some(anchor.generation);
            let phase = if first { &self.phase } else { &Phase::Waiting };
            if anchor.owner == self.device || !phase.can_retire(outcome) {
                return Err(unverified());
            }
            Ok(())
        })?;
        // A page can end with an offer. Leave that edge for the next read.
        if chain.anchor.generation == self.anchor.generation {
            return Err(unverified());
        }
        let next = Self {
            anchor: chain.anchor,
            phase: Phase::Waiting,
            ..self.clone()
        };
        transfer::advance(&self.pair.workspace_id, &self.encode()?, &next.encode()?)?;
        next.status(None)
    }

    fn offer_approval(&self, pins: &transfer::Pins, evidence: &str) -> Result<String, HiveError> {
        // Preserve the original no-private-files approval input for paired installations.
        Ok(digest(&bytes(&("offer", self, pins, evidence, false))?))
    }

    fn readme_approval(
        &self,
        issue: &str,
        commit: &str,
        parent: &str,
        markdown: &str,
    ) -> Result<String, HiveError> {
        Ok(digest(&bytes(&(
            "readme", self, issue, commit, parent, markdown,
        ))?))
    }

    fn activation_approval(&self, offer: &Published) -> Result<String, HiveError> {
        if offer.offer.attempt.conversations {
            return Err(HiveError::new(
                ErrorCode::AuthorityUnverified,
                RETIRED_TRANSFER,
            ));
        }
        Ok(digest(&bytes(&(
            "activate",
            &self.pair,
            self.device,
            self.root()?,
            &self.anchor,
            offer,
        ))?))
    }

    fn remote_next(&self, chain: &Chain, local: &'static str) -> &'static str {
        if self.phase.can_activate(chain) {
            return local;
        }
        if chain.anchor.owner != self.device {
            return if chain.pending.is_some() {
                "Keep prior roots blocked. Review the current remote transfer ID and use sync receive with a fresh target."
            } else {
                "The peer owns the workspace. Keep prior roots blocked and wait for a new offer."
            };
        }
        if matches!(self.phase, Phase::Received(_) | Phase::Accepting(_)) {
            return "The remote decision does not match the local restore. Preserve all copies and inspect the control history.";
        }
        local
    }

    fn status(&self, remote: Option<&transfer::Observation>) -> Result<Value, HiveError> {
        let (phase, attempt, next) = match &self.phase {
            Phase::Owned { .. } => (
                "owned",
                None,
                "Start explicitly for local work or preview after verified stop.",
            ),
            Phase::Waiting => ("waiting", None, "Check sync status --remote for an offer."),
            Phase::Frozen(tx) => (
                "frozen",
                Some(tx),
                "Use sync cancel to reopen the unchanged source before publication.",
            ),
            Phase::Uploading(tx) => (
                "uploading",
                Some(tx),
                "Use sync cancel to abort on the control branch. Preserve any uploaded attachment.",
            ),
            Phase::Publishing(offer) => (
                "publishing",
                Some(&offer.attempt),
                "Check sync status --remote. Cancel by transfer ID or receive the verified offer on the peer.",
            ),
            Phase::Offered(p) => (
                "offered",
                Some(&p.offer.attempt),
                "Check sync status --remote before cancelling or receiving a return offer.",
            ),
            Phase::Received(p) => (
                "received",
                Some(&p.offer.attempt),
                "Review the restored root and offer before sync activate.",
            ),
            Phase::Accepting(p) => (
                "accepting",
                Some(&p.offer.attempt),
                "Retry sync activate with the same target and approval.",
            ),
        };
        let id = &self.pair.workspace_id;
        let (chain, pins) = if let Some(prior) = remote {
            let chain = self.chain()?;
            let pins = transfer::observe_status(id, prior, self.phase.required_access())?;
            (Some(chain), pins)
        } else if matches!(self.phase, Phase::Received(_) | Phase::Accepting(_)) {
            (None, Some(transfer::incoming_pins(id, &self.encode()?)?))
        } else {
            (None, None)
        };
        let retired = attempt.is_some_and(|tx| tx.conversations)
            || chain
                .as_ref()
                .and_then(|c| c.pending.as_ref())
                .is_some_and(|p| p.offer.attempt.conversations);
        let next = if retired {
            RETIRED_TRANSFER
        } else {
            chain.as_ref().map_or(next, |c| self.remote_next(c, next))
        };
        let mut result = json!({
            "workspace_id":self.pair.workspace_id,"device":self.device,"root":self.root,
            "destination":self.pair.github,"phase":phase,"next":next,
            "active":matches!(self.phase,Phase::Owned{..}),
            "generation":attempt.map_or(self.anchor.generation, |tx| tx.generation),
            "transfer_id":attempt.map(|tx| &tx.id),
        });
        if let Phase::Received(p) | Phase::Accepting(p) = &self.phase {
            // Report the exact registered restore even if the initial response
            // was lost. Activation separately rechecks the target on disk.
            result["snapshot"] = pins.ok_or_else(unverified)?.summary();
            if !retired && chain.as_ref().is_none_or(|c| self.phase.can_activate(c)) {
                result["approval"] = self.activation_approval(p)?.into();
            }
            result["offer"] = json!(p.oid);
        }
        if let Some(chain) = chain {
            let (decision, tx) = if let Some(p) = &chain.pending {
                ("offered", Some(&p.offer.attempt))
            } else {
                match &chain.outcome {
                    Some(Outcome::Aborted(tx)) => ("aborted", Some(tx)),
                    Some(Outcome::Cancelled(p)) => ("cancelled", Some(&p.offer.attempt)),
                    Some(Outcome::Accepted(p)) => ("accepted", Some(&p.offer.attempt)),
                    None => ("owned", None),
                }
            };
            result["remote"] = json!({
                "decision":decision,"tip":chain.tip(),"transfer_id":tx.map(|tx| &tx.id),
                "generation":tx.map_or(chain.anchor.generation, |tx| tx.generation),
                "owner":chain.pending.is_none().then_some(chain.anchor.owner)
            });
        }
        Ok(result)
    }

    fn view(&self, args: &args::SyncViewArgs) -> Result<Value, HiveError> {
        if !matches!(self.phase, Phase::Owned { .. }) {
            return Err(unverified());
        }
        let read = dolt::issue_revision(self.root()?, &self.pair.workspace_id, &args.issue)?;
        let snippet = view::render(
            &read,
            &args.timestamp,
            &args.progress,
            &args.result,
            &args.handoff,
            &args.verification,
        )?;
        let github = &self.pair.github;
        let (parent, markdown) = github.preview_readme(&snippet)?;
        let approval = self.readme_approval(&args.issue, &read.commit, &parent, &markdown)?;
        if let Some(token) = &args.approve {
            approve(&approval, token)?;
            let oid = github.publish_readme(&parent, &markdown)?;
            Ok(json!({"published":true,"commit":oid}))
        } else {
            Ok(
                json!({"published":false,"destination":github,"branch":"main","parent":parent,
                "readme":markdown,"approval":approval,"warning":"Published text remains in Git history."}),
            )
        }
    }
}

pub(crate) fn run(command: &SyncCommand, common: &CommonOptions) -> Result<Value, HiveError> {
    use SyncCommand::*;
    diagnostics::stage(Stage::Validation);
    if common.project.is_some() || (common.workspace.is_some() && !matches!(command, Enroll { .. }))
    {
        return Err(invalid(
            "Sync uses the entire workspace by enrolled UUID. Only initial source enrollment takes --workspace.",
        ));
    }
    match command {
        Enroll {
            workspace_id,
            enrollment,
        } => Journal::enroll(workspace_id, common.workspace.as_deref(), enrollment),
        Status {
            workspace_id,
            remote,
        } => {
            let (journal, prior) = Journal::load_observed(workspace_id)?;
            journal.status(remote.then_some(&prior))
        }
        CatchUp { workspace_id } => Journal::load(workspace_id)?.catch_up(),
        Preview {
            workspace_id,
            scope,
        } => Journal::load(workspace_id)?.offer(scope, None),
        Offer {
            workspace_id,
            scope,
            approve,
        } => Journal::load(workspace_id)?.offer(scope, Some(approve)),
        Receive {
            workspace_id,
            transfer_id,
            target,
        } => Journal::load(workspace_id)?.receive(transfer_id, target),
        Activate {
            workspace_id,
            target,
            approve,
        } => Journal::load(workspace_id)?.activate(target, approve),
        Cancel {
            workspace_id,
            transfer_id,
        } => Journal::load(workspace_id)?.cancel(transfer_id),
        View { workspace_id, view } => Journal::load(workspace_id)?.view(view),
    }
}
