mod capacity;

use std::path::Path;

use serde_json::{Value, json};

use super::args::Scope;
use super::control::{Decision, context};
use super::{
    Attempt, Chain, HiveError, Journal, Offer, Outcome, Phase, Published, Stage, approve, bytes,
    diagnostics, digest, invalid, nonce, package, transfer, unverified,
};
use crate::workspace::runtime::transfer::Pins;
use crate::{error::ErrorCode, workspace::restore};

fn after_publication(mut error: HiveError) -> HiveError {
    error.add_hint(
        "GitHub publication was confirmed. Check the local registration with sync status and the current history with sync status --remote for the same transfer.",
    );
    error
}

impl Journal {
    fn publish(&self, parent: &Chain, decision: Decision) -> Result<Chain, HiveError> {
        diagnostics::stage(Stage::Commit);
        let oid = self.publish_decision(parent, decision.clone())?;
        diagnostics::stage(Stage::Confirmation);

        // The byte-level CAS succeeded. A failed read or a moving tip now
        // leaves the handoff unresolved, not a proven lost publication race.
        let commits = self.pair.github.chain(&self.anchor.tip).map_err(|_| {
            after_publication(HiveError::new(
                ErrorCode::UnknownWriteOutcome,
                "Could not establish the current handoff outcome.",
            ))
        })?;
        let mut seen = false;
        let mut accepted = false;
        let current =
            Chain::verify_steps(&self.pair, &self.anchor, commits, |step, from, observed| {
                if step.tip() == oid {
                    if seen || from != parent.tip() || observed != &decision {
                        return Err(unverified());
                    }
                    seen = true;
                }
                if seen && from == oid && matches!(observed, Decision::Accept(_)) {
                    accepted = true;
                }
                Ok(())
            })
            .map_err(after_publication)?;
        if !seen {
            return Err(after_publication(unverified()));
        }
        if current.tip() != oid {
            let reason = if accepted {
                "The peer already accepted the confirmed offer. Keep the source blocked."
            } else {
                "A later decision prevents applying the confirmed publication locally."
            };
            return Err(after_publication(HiveError::new(
                ErrorCode::AuthorityUnverified,
                reason,
            )));
        }
        Ok(current)
    }

    pub(super) fn offer(&self, scope: &Scope, approved: Option<&str>) -> Result<Value, HiveError> {
        if !matches!(self.phase, Phase::Owned { .. }) || self.anchor.owner != self.device {
            return Err(unverified());
        }
        let evidence = &scope.stop_evidence;
        if evidence.trim().is_empty()
            || evidence.len() > 256
            || evidence.chars().any(char::is_control)
        {
            return Err(invalid(
                "Supply a short nonsecret reference to worker stop evidence.",
            ));
        }
        let include = scope.include_conversations;
        let pair = &self.pair;
        let sender = pair.key(self.device);
        let recipient = pair.key(self.device.peer());
        package::check_keys(sender, recipient)?;
        pair.github.preflight(&self.anchor.tip, &pair.seed)?;
        let root = self.root()?;
        let expected = self.encode()?;
        let probe = Attempt {
            id: pair.workspace_id.clone(),
            generation: self
                .anchor
                .generation
                .checked_add(1)
                .ok_or_else(unverified)?,
            stop_sha256: digest(evidence.as_bytes()),
            conversations: include,
        };
        let pins = transfer::preview(root, include, &expected, &self.outgoing(&probe)?)?;
        if pins.workspace_id != pair.workspace_id {
            return Err(unverified());
        }
        let approval = digest(&bytes(&("offer", self, &pins, evidence, include))?);
        let Some(token) = approved else {
            return Ok(json!({
                "scope":"All Projects, committed Dolt history including receipts, and committed Soul Git history.",
                "warning":"Review the entire history for sensitive content. Keep independent backups. Local settings, drafts, checkouts and omitted conversations stay behind.",
                "destination":pair.github, "recipient":recipient, "conversations_included":include,
                "snapshot":pins, "approval":approval,
            }));
        };
        approve(&approval, token)?;
        let tx = Attempt {
            id: nonce()?,
            ..probe
        };
        let frozen = self.next(Phase::Frozen(tx.clone()));
        let stage = tempfile::Builder::new()
            .prefix(".hive-sync-")
            .tempdir_in("/tmp")
            .map_err(|_| {
                HiveError::new(ErrorCode::IoError, "Could not stage a private handoff.")
            })?;
        let backup = stage.path().join("backup");
        pair.github.preflight(&self.anchor.tip, &pair.seed)?;
        diagnostics::stage(Stage::Write);
        let result = transfer::freeze(
            root,
            &expected,
            &frozen.encode()?,
            &backup,
            &pins,
            &self.outgoing(&tx)?,
        )?;
        let manifest = &result["manifest"];
        check_snapshot(manifest, &pins, include)?;
        let original = serde_json::to_vec_pretty(manifest).map_err(|_| unverified())?;
        if read_manifest(&backup)? != original {
            return Err(unverified());
        }
        let manifest_sha256 = digest(&original);
        let payload = package::seal(
            &backup,
            &context(pair, &self.anchor, &tx, &manifest_sha256)?,
            sender,
            recipient,
        )?;

        // An interrupted upload can leave an orphan. Never replace it or
        // publish its offer after a competing cancellation changed the journal.
        let uploading = frozen.advance(Phase::Uploading(tx.clone()))?;
        let asset_id = pair.github.upload(&tx.id, &payload)?;
        let offer = Offer {
            attempt: tx,
            manifest_sha256,
            asset_id,
            ciphertext_sha256: digest(&payload),
        };
        let sending = uploading.advance(Phase::Publishing(offer.clone()))?;
        let chain = Chain::new(self.anchor.clone());
        let published = self
            .publish(&chain, Decision::Offer(offer))?
            .pending
            .ok_or_else(|| after_publication(unverified()))?;
        sending
            .advance(Phase::Offered(published))
            .and_then(|next| next.status(None))
            .map_err(after_publication)
    }

    pub(super) fn receive(
        &self,
        id: &str,
        target: &Path,
        include: bool,
    ) -> Result<Value, HiveError> {
        if !target.is_absolute()
            || matches!(
                self.phase,
                Phase::Owned { .. } | Phase::Frozen(_) | Phase::Uploading(_)
            )
        {
            return Err(invalid(
                "Receive only on the blocked peer, using a fresh absolute target.",
            ));
        }
        restore::check_handoff_target(&self.pair.workspace_id, target)?;
        let chain = self.chain()?;
        let pending = chain.pending.ok_or_else(unverified)?;
        let offer = &pending.offer;
        let tx = &offer.attempt;
        if chain.anchor.owner == self.device
            || tx.id != id
            || tx.conversations != include
            || matches!(&self.phase, Phase::Received(p) | Phase::Accepting(p) if p == &pending)
        {
            return Err(unverified());
        }
        let pair = &self.pair;
        let payload = pair.github.download(offer.asset_id)?;
        if digest(&payload) != offer.ciphertext_sha256 {
            return Err(unverified());
        }
        let backup = package::open(
            &payload,
            &context(pair, &chain.anchor, tx, &offer.manifest_sha256)?,
            pair.key(self.device.peer()),
            pair.key(self.device),
        )?;
        let raw = read_manifest(backup.path())?;
        if digest(&raw) != offer.manifest_sha256 {
            return Err(unverified());
        }
        let manifest: Value = serde_json::from_slice(&raw).map_err(|_| unverified())?;
        if manifest["workspace_id"] != pair.workspace_id
            || manifest["conversations_included"] != include
        {
            return Err(unverified());
        }
        diagnostics::stage(Stage::Write);
        let next = Self {
            anchor: chain.anchor,
            root: Some(target.to_owned()),
            phase: Phase::Received(pending.clone()),
            ..self.clone()
        };
        let restored = restore::handoff(
            backup.path(),
            target,
            include,
            transfer::Receive {
                expected: self.encode()?,
                access: self.phase.required_access(),
                journals: next.incoming()?,
            },
        )?;
        check_snapshot(&manifest, transfer::restored(&restored)?, include)?;
        // A racing cancellation can leave an inactive restore. Never accept
        // its replacement at this root, even when the revisions match.
        let current = self.chain()?;
        if current.anchor != next.anchor || current.pending.as_ref() != Some(&pending) {
            return Err(unverified());
        }
        transfer::incoming(&restored, &next.encode()?)?;
        next.status(None)
    }

    pub(super) fn activate(&self, target: &Path, token: &str) -> Result<Value, HiveError> {
        let (Phase::Received(p) | Phase::Accepting(p)) = &self.phase else {
            return Err(unverified());
        };
        if target.as_os_str() != self.root()?.as_os_str() || self.anchor.owner == self.device {
            return Err(unverified());
        }
        approve(&self.activation_approval(p)?, token)?;
        let chain = self.chain()?;
        if !self.phase.can_activate(&chain) {
            return Err(unverified());
        }
        let result = if chain.pending.as_ref() == Some(p) {
            let intent = self.advance(Phase::Accepting(p.clone()))?;
            let accepted = self.publish(&chain, Decision::Accept(p.offer.attempt.id.clone()))?;
            intent.apply_acceptance(target, p, accepted)
        } else {
            // The recorded intent already won. Grant compares this exact
            // accepting journal under lock without rewriting it first.
            diagnostics::stage(Stage::Confirmation);
            self.apply_acceptance(target, p, chain)
        };
        result.map_err(after_publication)
    }

    fn apply_acceptance(
        &self,
        target: &Path,
        p: &Published,
        chain: Chain,
    ) -> Result<Value, HiveError> {
        if chain.pending.is_some()
            || chain.anchor.owner != self.device
            || !matches!(&chain.outcome, Some(Outcome::Accepted(accepted)) if accepted == p)
        {
            return Err(unverified());
        }
        let next = Self {
            anchor: chain.anchor,
            phase: Phase::Owned { nonce: nonce()? },
            ..self.clone()
        };
        transfer::activate(target, &self.encode()?, &next.encode()?)?;
        next.status(None)
    }

    pub(super) fn cancel(&self, id: &str) -> Result<Value, HiveError> {
        let tx = match &self.phase {
            Phase::Frozen(tx) | Phase::Uploading(tx) => tx,
            Phase::Publishing(o) => &o.attempt,
            Phase::Offered(p) => &p.offer.attempt,
            _ => return Err(unverified()),
        };
        if id != tx.id || self.anchor.owner != self.device {
            return Err(unverified());
        }
        diagnostics::stage(Stage::Recovery);
        let mut next = self.next(Phase::Owned { nonce: nonce()? });
        // Frozen has no path to the network except a successful journal CAS.
        // From Uploading onwards, consume the generation on the control branch.
        if matches!(self.phase, Phase::Frozen(_)) {
            return self.reopen(&next);
        }
        let mut chain = self.chain()?;
        let matches_offer = |p: &Published| match &self.phase {
            Phase::Publishing(offer) => offer == &p.offer,
            Phase::Offered(local) => local == p,
            _ => false,
        };
        let decision = match &chain.pending {
            Some(p) if matches_offer(p) => Some(Decision::Cancel(id.to_owned())),
            None if chain.anchor == self.anchor && !matches!(self.phase, Phase::Offered(_)) => {
                Some(Decision::Abort(tx.clone()))
            }
            _ => None,
        };
        if let Some(decision) = decision {
            self.advance(self.phase.clone())?;
            chain = self.publish(&chain, decision)?;
        }
        let won = match &chain.outcome {
            Some(Outcome::Aborted(aborted)) => {
                aborted == tx && !matches!(self.phase, Phase::Offered(_))
            }
            Some(Outcome::Cancelled(p)) => matches_offer(p),
            _ => false,
        };
        if !won || chain.pending.is_some() || chain.anchor.owner != self.device {
            return Err(unverified());
        }
        next.anchor = chain.anchor;
        self.reopen(&next).map_err(after_publication)
    }

    fn reopen(&self, next: &Self) -> Result<Value, HiveError> {
        transfer::reopen(self.root()?, &self.encode()?, &next.encode()?)?;
        next.status(None)
    }
}

fn read_manifest(backup: &Path) -> Result<Vec<u8>, HiveError> {
    use std::ffi::OsStr;
    crate::config_file::ScopedDirectory::open_absolute(backup)?
        .read_bounded(
            &[OsStr::new("manifest.json")],
            crate::workspace::backup::MAX_MANIFEST_BYTES,
        )?
        .ok_or_else(unverified)
}

fn check_snapshot(manifest: &Value, pins: &Pins, include: bool) -> Result<(), HiveError> {
    let conversations = if include {
        Some(digest(&bytes(&manifest["conversations"])?))
    } else {
        None
    };
    if manifest["workspace_id"] != pins.workspace_id
        || manifest["dolt_commit"] != pins.dolt_commit
        || manifest["asset_git_commit"] != pins.asset_git_commit
        || manifest["policy_revision"] != pins.policy_revision
        || manifest["conversations_included"] != include
        || conversations != pins.conversations_sha256
    {
        return Err(unverified());
    }
    Ok(())
}
