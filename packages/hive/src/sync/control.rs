//! The last verified owner is a local trust anchor. Replay only signed,
//! single-parent edges after it. A release asset alone never changes the owner.
use serde::{Deserialize, Serialize};

use super::github::Commit;
use super::{HiveError, args::Device, bytes, digest, github::Github, package, unverified};
use crate::dolt::is_uuid;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Pair {
    pub workspace_id: String,
    pub github: Github,
    pub source_key: String,
    pub receiver_key: String,
    pub seed: String,
}

impl Pair {
    pub fn key(&self, device: Device) -> &str {
        match device {
            Device::Source => &self.source_key,
            Device::Receiver => &self.receiver_key,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Anchor {
    pub owner: Device,
    pub generation: u64,
    pub tip: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Attempt {
    pub id: String,
    pub generation: u64,
    pub stop_sha256: String,
    pub conversations: bool,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Offer {
    pub attempt: Attempt,
    pub manifest_sha256: String,
    pub asset_id: u64,
    pub ciphertext_sha256: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Published {
    pub offer: Offer,
    pub oid: String,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Decision {
    Offer(Offer),
    Abort(Attempt),
    Accept(String),
    Cancel(String),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Signed {
    decision: Decision,
    signature: String,
}

pub(super) enum Outcome {
    Aborted(Attempt),
    Cancelled(Published),
    Accepted(Published),
}

pub(super) struct Chain {
    pub anchor: Anchor,
    pub pending: Option<Published>,
    pub outcome: Option<Outcome>,
}

impl Chain {
    pub fn read(pair: &Pair, anchor: &Anchor) -> Result<Self, HiveError> {
        Self::verify(pair, anchor, pair.github.chain(&anchor.tip)?, |_, _| Ok(()))
    }

    pub fn checkpoint(
        pair: &Pair,
        anchor: &Anchor,
        check: impl FnMut(&Anchor, &Outcome) -> Result<(), HiveError>,
    ) -> Result<Anchor, HiveError> {
        let prefix = pair.github.checkpoint_prefix(&anchor.tip)?;
        let chain = Self::verify(pair, anchor, prefix, check)?;
        // A page can end with an offer. Leave that edge for the next read.
        if chain.anchor.generation == anchor.generation {
            return Err(unverified());
        }
        Ok(chain.anchor)
    }

    fn verify(
        pair: &Pair,
        anchor: &Anchor,
        commits: Vec<Commit>,
        mut check: impl FnMut(&Anchor, &Outcome) -> Result<(), HiveError>,
    ) -> Result<Self, HiveError> {
        let mut chain = Self::new(anchor.clone());
        for commit in commits {
            let signed: Signed = serde_json::from_slice(&commit.body).map_err(|_| unverified())?;
            let key = pair.key(chain.signer(&signed.decision));
            if commit.parent != chain.tip() {
                return Err(unverified());
            }
            package::verify(
                &chain.message(pair, &signed.decision)?,
                &signed.signature,
                key,
            )?;
            chain.apply(signed.decision, commit.oid)?;
            if chain.pending.is_none() {
                check(
                    &chain.anchor,
                    chain.outcome.as_ref().ok_or_else(unverified)?,
                )?;
            }
        }
        Ok(chain)
    }

    pub fn new(anchor: Anchor) -> Self {
        Self {
            anchor,
            pending: None,
            outcome: None,
        }
    }

    pub fn tip(&self) -> &str {
        self.pending.as_ref().map_or(&self.anchor.tip, |p| &p.oid)
    }

    fn signer(&self, decision: &Decision) -> Device {
        if matches!(decision, Decision::Accept(_)) {
            self.anchor.owner.peer()
        } else {
            self.anchor.owner
        }
    }

    fn message(&self, pair: &Pair, decision: &Decision) -> Result<Vec<u8>, HiveError> {
        // Include private enrollment, exact parent, prior owner and all offer
        // metadata in the signature without writing private fields to Git.
        bytes(&(
            "hive-control-v1",
            pair,
            &self.anchor,
            &self.pending,
            decision,
        ))
    }

    pub fn send(&self, pair: &Pair, local: Device, decision: Decision) -> Result<(), HiveError> {
        if self.signer(&decision) != local {
            return Err(unverified());
        }
        let signature = package::sign(&self.message(pair, &decision)?, pair.key(local))?;
        let body = bytes(&Signed {
            decision,
            signature,
        })?;
        pair.github.publish(self.tip(), &body)?;
        Ok(())
    }

    fn apply(&mut self, decision: Decision, oid: String) -> Result<(), HiveError> {
        let generation = self
            .anchor
            .generation
            .checked_add(1)
            .ok_or_else(unverified)?;
        let valid = |tx: &Attempt| {
            tx.generation == generation && is_uuid(&tx.id) && is_digest(&tx.stop_sha256)
        };
        let outcome = match (self.pending.take(), decision) {
            (None, Decision::Offer(offer))
                if valid(&offer.attempt)
                    && is_digest(&offer.manifest_sha256)
                    && is_digest(&offer.ciphertext_sha256)
                    && offer.asset_id != 0 =>
            {
                self.pending = Some(Published { offer, oid });
                return Ok(());
            }
            (None, Decision::Abort(tx)) if valid(&tx) => Outcome::Aborted(tx),
            (Some(p), Decision::Cancel(id)) if p.offer.attempt.id == id => Outcome::Cancelled(p),
            (Some(p), Decision::Accept(id)) if p.offer.attempt.id == id => {
                self.anchor.owner = self.anchor.owner.peer();
                Outcome::Accepted(p)
            }
            _ => return Err(unverified()),
        };
        self.outcome = Some(outcome);
        self.anchor.generation = generation;
        self.anchor.tip = oid;
        Ok(())
    }
}

fn is_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|v| v.is_ascii_hexdigit() && !v.is_ascii_uppercase())
}

pub(super) fn context(
    pair: &Pair,
    anchor: &Anchor,
    tx: &Attempt,
    manifest: &str,
) -> Result<Vec<u8>, HiveError> {
    bytes(&(
        "hive-backup-v1",
        digest(&bytes(pair)?),
        anchor,
        tx,
        manifest,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start() -> Chain {
        Chain::new(Anchor {
            owner: Device::Source,
            generation: 0,
            tip: "a".repeat(40),
        })
    }

    fn offer() -> Offer {
        Offer {
            attempt: Attempt {
                id: "01900000-0000-4000-8000-000000000008".to_owned(),
                generation: 1,
                stop_sha256: "a".repeat(64),
                conversations: false,
            },
            manifest_sha256: "b".repeat(64),
            asset_id: 1,
            ciphertext_sha256: "c".repeat(64),
        }
    }

    #[test]
    fn abort_consumes_the_generation_even_for_an_unchanged_snapshot() {
        let mut chain = start();
        let delayed = offer();
        chain
            .apply(Decision::Abort(delayed.attempt.clone()), "b".repeat(40))
            .unwrap();
        assert_eq!(chain.anchor.generation, 1);
        assert_eq!(chain.anchor.owner, Device::Source);
        assert!(
            chain
                .apply(Decision::Offer(delayed), "c".repeat(40))
                .is_err()
        );
    }

    #[test]
    fn only_the_peer_can_accept_and_only_one_decision_can_win() {
        for accept_first in [false, true] {
            let mut chain = start();
            let id = offer().attempt.id;
            chain
                .apply(Decision::Offer(offer()), "b".repeat(40))
                .unwrap();
            let accept = Decision::Accept(id.clone());
            let cancel = Decision::Cancel(id);
            assert_eq!(chain.signer(&accept), Device::Receiver);
            assert_eq!(chain.signer(&cancel), Device::Source);
            let (first, second, owner) = if accept_first {
                (accept, cancel, Device::Receiver)
            } else {
                (cancel, accept, Device::Source)
            };
            chain.apply(first, "c".repeat(40)).unwrap();
            assert_eq!(chain.anchor.owner, owner);
            assert_eq!(chain.anchor.generation, 1);
            assert!(chain.apply(second, "d".repeat(40)).is_err());
        }
    }

    #[test]
    fn only_an_accepting_receiver_can_resume_the_exact_acceptance() {
        use super::super::Phase;

        let mut chain = start();
        chain
            .apply(Decision::Offer(offer()), "b".repeat(40))
            .unwrap();
        let p = chain.pending.clone().unwrap();
        let received = Phase::Received(p.clone());
        let accepting = Phase::Accepting(p.clone());
        let different = Phase::Accepting(Published {
            oid: "c".repeat(40),
            ..p
        });
        assert!(received.can_activate(&chain));
        assert!(accepting.can_activate(&chain));
        assert!(!different.can_activate(&chain));
        chain
            .apply(Decision::Accept(offer().attempt.id), "d".repeat(40))
            .unwrap();
        assert!(!received.can_activate(&chain));
        assert!(accepting.can_activate(&chain));
        assert!(!different.can_activate(&chain));
    }

    #[test]
    fn checkpoints_cannot_consume_local_acceptance_or_a_different_offer() {
        use super::super::Phase;

        let p = Published {
            offer: offer(),
            oid: "b".repeat(40),
        };
        let other = Published {
            oid: "c".repeat(40),
            ..p.clone()
        };
        let accepted = Outcome::Accepted(p.clone());
        let cancelled = Outcome::Cancelled(p.clone());
        for local in [Phase::Received(p.clone()), Phase::Accepting(p.clone())] {
            assert!(!local.can_retire(&accepted));
            assert!(!local.can_retire(&Outcome::Cancelled(other.clone())));
            assert!(local.can_retire(&cancelled));
        }
        assert!(!Phase::Waiting.can_retire(&accepted));
        assert!(!Phase::Offered(other).can_retire(&accepted));
        assert!(!Phase::Offered(p.clone()).can_retire(&cancelled));
        assert!(Phase::Offered(p).can_retire(&accepted));
    }

    #[test]
    fn signed_control_binds_private_pair_and_exact_offer_parent() {
        let mut pair = Pair {
            workspace_id: "01900000-0000-7000-8000-000000000001".to_owned(),
            github: Github {
                repo: "example/transfer".to_owned(),
                repo_id: 101,
                node_id: "R_example".to_owned(),
                account: "example".to_owned(),
                release_id: 77,
                control_branch: "hive-control".to_owned(),
            },
            source_key: "1".repeat(40),
            receiver_key: "2".repeat(40),
            seed: "a".repeat(40),
        };
        let mut chain = start();
        chain
            .apply(Decision::Offer(offer()), "b".repeat(40))
            .unwrap();
        let accept = Decision::Accept(offer().attempt.id);
        let original = chain.message(&pair, &accept).unwrap();
        // Existing signatures and encrypted backups depend on these exact v1
        // bytes, including field order in the private destination and offer.
        assert_eq!(
            digest(&original),
            "2d065fe19fb68abc9216ef6c149c58c8b3c96276ac4235550605dcfedd4de129"
        );
        let offered = offer();
        let backup = context(
            &pair,
            &chain.anchor,
            &offered.attempt,
            &offered.manifest_sha256,
        )
        .unwrap();
        assert_eq!(
            digest(&backup),
            "33bc8b03d6bfd3f8b0b6789348afb372548d1daaed852beac242627c3b010ae9"
        );

        let changed = |p: &Pair, c: &Chain| assert_ne!(original, c.message(p, &accept).unwrap());
        pair.github.control_branch.push_str("-other");
        changed(&pair, &chain);
        pair.github.control_branch = "hive-control".to_owned();
        pair.receiver_key = "3".repeat(40);
        changed(&pair, &chain);
        pair.receiver_key = "2".repeat(40);
        chain.pending.as_mut().unwrap().oid = "d".repeat(40);
        changed(&pair, &chain);
    }
}
