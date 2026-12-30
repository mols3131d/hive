//! Size probes use the real phase encodings, including the original root
//! spelling. Unknown UUIDs, digests and commit IDs have fixed encoded widths.
//! Only the next asset ID and later waiting generations need upper bounds.
use super::{Attempt, HiveError, Journal, Offer, Phase, transfer, unverified};
use crate::sync::{Anchor, Published, args::Device};

impl Journal {
    fn after_decision(
        &self,
        owner: Device,
        generation: u64,
        phase: Phase,
    ) -> Result<String, HiveError> {
        Self {
            anchor: Anchor {
                owner,
                generation,
                tip: self.pair.seed.clone(),
            },
            ..self.next(phase)
        }
        .encode()
    }

    fn owned_probe(&self) -> Phase {
        Phase::Owned {
            nonce: self.pair.workspace_id.clone(),
        }
    }

    fn waiting_probe(&self) -> Result<String, HiveError> {
        self.after_decision(self.device.peer(), u64::MAX, Phase::Waiting)
    }

    pub(super) fn outgoing(
        &self,
        attempt: &Attempt,
    ) -> Result<transfer::OutgoingJournals, HiveError> {
        let offer = Offer {
            attempt: attempt.clone(),
            manifest_sha256: "0".repeat(64),
            asset_id: u64::MAX,
            ciphertext_sha256: "0".repeat(64),
        };
        let published = Published {
            offer: offer.clone(),
            oid: self.pair.seed.clone(),
        };
        Ok(transfer::OutgoingJournals {
            frozen: self.next(Phase::Frozen(attempt.clone())).encode()?,
            uploading: self.next(Phase::Uploading(attempt.clone())).encode()?,
            publishing: self.next(Phase::Publishing(offer)).encode()?,
            offered: self.next(Phase::Offered(published)).encode()?,
            reopened: self.next(self.owned_probe()).encode()?,
            cancelled: self.after_decision(self.device, attempt.generation, self.owned_probe())?,
            waiting: self.waiting_probe()?,
        })
    }

    pub(super) fn incoming(&self) -> Result<transfer::IncomingJournals, HiveError> {
        let Phase::Received(pending) = &self.phase else {
            return Err(unverified());
        };
        let generation = self
            .anchor
            .generation
            .checked_add(1)
            .ok_or_else(unverified)?;
        if generation != pending.offer.attempt.generation {
            return Err(unverified());
        }
        Ok(transfer::IncomingJournals {
            received: self.encode()?,
            accepting: self.next(Phase::Accepting(pending.clone())).encode()?,
            activated: self.after_decision(self.device, generation, self.owned_probe())?,
            waiting: self.waiting_probe()?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn probes_keep_raw_roots_and_bound_asset_ids_and_later_generations() {
        let id = "01900000-0000-4000-8000-000000000008";
        let root = r#"/tmp/경로//./\"name"/"#;
        let journal: Journal = serde_json::from_value(json!({
            "pair": {
                "workspace_id":id, "seed":"a".repeat(40),
                "source_key":"A".repeat(40), "receiver_key":"B".repeat(40),
                "github":{"repo":"example/transfer","repo_id":101,"node_id":"R_example",
                    "account":"example","release_id":77,"control_branch":"hive-control"}
            },
            "device":"receiver", "root": root,
            "anchor":{"owner":"receiver","generation":9,"tip":"b".repeat(40)},
            "phase":{"owned":{"nonce":id}}
        }))
        .unwrap();
        let tx = Attempt {
            id: id.into(),
            generation: 10,
            stop_sha256: "a".repeat(64),
            conversations: false,
        };
        let read = |s: &str| serde_json::from_str::<Value>(s).unwrap();
        let out = journal.outgoing(&tx).unwrap();
        let offered = read(&out.offered);
        assert_eq!(offered["root"], root);
        assert_eq!(offered["phase"]["offered"]["offer"]["asset_id"], u64::MAX);
        assert_eq!(read(&out.reopened)["anchor"]["generation"], 9);
        assert_eq!(read(&out.cancelled)["anchor"]["generation"], 10);
        assert_eq!(read(&out.waiting)["anchor"]["generation"], u64::MAX);
        assert_eq!(read(&out.waiting)["anchor"]["owner"], "source");

        let mut pending: Published =
            serde_json::from_value(offered["phase"]["offered"].clone()).unwrap();
        pending.offer.asset_id = 7;
        let mut receiver = Journal {
            device: Device::Source,
            phase: Phase::Received(pending),
            ..journal
        };
        let incoming = receiver.incoming().unwrap();
        assert_eq!(
            read(&incoming.accepting)["phase"]["accepting"]["offer"]["asset_id"],
            7
        );
        assert_eq!(incoming.received.len() + 1, incoming.accepting.len());
        assert_eq!(read(&incoming.activated)["anchor"]["generation"], 10);
        assert_eq!(read(&incoming.activated)["anchor"]["owner"], "source");
        assert_eq!(read(&incoming.waiting)["anchor"]["owner"], "receiver");
        receiver.anchor.generation = u64::MAX;
        assert!(receiver.incoming().is_err());
    }
}
