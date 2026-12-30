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

fn pair() -> Pair {
    Pair {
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
    }
}

#[test]
fn v1_control_and_backup_keep_the_original_serialized_pair() {
    let pair = pair();
    let mut chain = start();
    let offer = offer();
    let backup = context(&pair, &chain.anchor, &offer.attempt, &offer.manifest_sha256).unwrap();
    let accept = Decision::Accept(offer.attempt.id.clone());
    chain.apply(Decision::Offer(offer), "b".repeat(40)).unwrap();
    // Fingerprints of the synthetic v1 inputs before separating transport.
    assert_eq!(
        digest(&backup),
        "33bc8b03d6bfd3f8b0b6789348afb372548d1daaed852beac242627c3b010ae9"
    );
    assert_eq!(
        digest(&chain.message(&pair, &accept).unwrap()),
        "2d065fe19fb68abc9216ef6c149c58c8b3c96276ac4235550605dcfedd4de129"
    );
}

#[test]
fn signed_control_binds_private_pair_and_exact_offer_parent() {
    let mut pair = pair();
    let mut chain = start();
    chain
        .apply(Decision::Offer(offer()), "b".repeat(40))
        .unwrap();
    let accept = Decision::Accept(offer().attempt.id);
    let original = chain.message(&pair, &accept).unwrap();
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

#[test]
fn replay_checks_parents_signers_and_completed_generations() {
    let Some([source_key, receiver_key, unrelated_key]) = package::isolated_keys() else {
        return;
    };
    let pair = Pair {
        source_key,
        receiver_key,
        ..pair()
    };
    let signed = |chain: &Chain, device, decision, oid| {
        let (parent, body) = chain.signed_decision(&pair, device, decision).unwrap();
        Commit {
            oid,
            parent: parent.to_owned(),
            body,
        }
    };
    let initial = start();
    let offered = signed(
        &initial,
        Device::Source,
        Decision::Offer(offer()),
        "b".repeat(40),
    );
    assert_eq!(offered.parent, pair.seed);
    let pending = Chain::verify(&pair, &initial.anchor, vec![offered.clone()], |_, _| {
        panic!("a pending offer cannot advance a checkpoint")
    })
    .unwrap();
    let accept = || Decision::Accept(offer().attempt.id);
    assert!(
        pending
            .signed_decision(&pair, Device::Source, accept())
            .is_err()
    );
    let accepted = signed(&pending, Device::Receiver, accept(), "c".repeat(40));
    assert_eq!(accepted.parent, offered.oid);
    let replay = |second| {
        Chain::verify(
            &pair,
            &initial.anchor,
            vec![offered.clone(), second],
            |_, _| Ok(()),
        )
    };
    let mut wrong_parent = accepted.clone();
    wrong_parent.parent = pair.seed.clone();
    assert!(replay(wrong_parent).is_err());

    let mut wrong_signer = accepted.clone();
    let message = pending.message(&pair, &accept()).unwrap();
    wrong_signer.body = bytes(&Signed {
        decision: accept(),
        signature: package::sign(&message, &unrelated_key).unwrap(),
    })
    .unwrap();
    assert!(replay(wrong_signer).is_err());

    let completed = replay(accepted.clone()).unwrap();
    assert_eq!(completed.anchor.owner, Device::Receiver);
    let mut next = offer();
    next.attempt.id = "01900000-0000-4000-8000-000000000009".to_owned();
    next.attempt.generation = 2;
    let last = signed(
        &completed,
        Device::Receiver,
        Decision::Offer(next),
        "d".repeat(40),
    );
    let mut checkpoints = Vec::new();
    let chain = Chain::verify(
        &pair,
        &initial.anchor,
        vec![offered.clone(), accepted.clone(), last],
        |anchor, outcome| {
            assert!(matches!(outcome, Outcome::Accepted(p) if p.oid == offered.oid));
            checkpoints.push((anchor.generation, anchor.tip.clone()));
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(chain.anchor.tip, accepted.oid);
    assert_eq!(checkpoints, [(1, accepted.oid)]);
    assert_eq!(chain.tip(), "d".repeat(40));
}

#[test]
fn checkpoint_keeps_the_offer_at_the_page_boundary_for_the_next_read() {
    use crate::sync::{Journal, Phase, transfer};
    use serde_json::json;
    use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf};

    let Some([source_key, receiver_key, _]) = package::isolated_keys_with(|home, child| {
        let gh = home.join("gh");
        fs::write(&gh, include_bytes!("../github/fake_gh.py")).unwrap();
        fs::set_permissions(gh, fs::Permissions::from_mode(0o700)).unwrap();
        child.env("HOME", home).env("FAKE_GH_DIR", home).env(
            "PATH",
            std::env::join_paths([home, std::path::Path::new("/usr/bin")]).unwrap(),
        );
    }) else {
        return;
    };
    let host = PathBuf::from(std::env::var_os("FAKE_GH_DIR").unwrap());
    let pair = Pair {
        source_key,
        receiver_key,
        ..pair()
    };
    let receiver = Journal {
        pair: pair.clone(),
        device: Device::Receiver,
        root: None,
        anchor: start().anchor,
        phase: Phase::Waiting,
    };
    transfer::reserve(&pair.workspace_id, &receiver.encode().unwrap()).unwrap();

    // Each abort consumes a generation. Only the first 63 generations
    // are complete on page one, even though it contains 64 valid commits.
    let mut chain = start();
    let mut commits = json!({});
    let mut last = offer();
    last.attempt.generation = 64;
    last.attempt.id = "01900000-0000-4000-8000-000000000064".to_owned();
    for n in 1..=65 {
        let decision = match n {
            64 => Decision::Offer(last.clone()),
            65 => Decision::Cancel(last.attempt.id.clone()),
            _ => Decision::Abort(Attempt {
                id: format!("01900000-0000-4000-8000-{n:012}"),
                generation: n,
                ..offer().attempt
            }),
        };
        let oid = format!("{n:040x}");
        let (parent, body) = chain
            .signed_decision(&pair, Device::Source, decision.clone())
            .unwrap();
        commits[&oid] = json!([
            parent,
            "hive-control.json",
            String::from_utf8(body).unwrap()
        ]);
        chain.apply(decision, oid).unwrap();
    }
    let state = json!({"tips":{"hive-control":chain.tip()}, "commits":commits,"assets":[]});
    fs::write(host.join("state"), bytes(&state).unwrap()).unwrap();
    assert!(receiver.chain().is_err());
    let page = receiver.catch_up().unwrap();
    assert_eq!(page["generation"], 63);
    assert_eq!(page["phase"], "waiting");
    assert_eq!(page["active"], false);
    let reloaded = Journal::load(&pair.workspace_id).unwrap();
    assert_eq!(reloaded.anchor.tip, format!("{:040x}", 63));
    let current = reloaded.chain().unwrap();
    assert!(matches!(current.outcome,Some(Outcome::Cancelled(p)) if p.offer == last));
    assert_eq!(current.anchor.generation, 64);
    assert_eq!(current.anchor.owner, Device::Source);
}

#[test]
fn prior_private_transfer_cannot_be_approved_for_activation() {
    use crate::sync::{Journal, Phase};
    let mut published = Published {
        offer: offer(),
        oid: "b".repeat(40),
    };
    published.offer.attempt.conversations = true;
    let journal = Journal {
        pair: pair(),
        anchor: start().anchor,
        device: Device::Receiver,
        root: Some("/synthetic/incoming".into()),
        phase: Phase::Received(published.clone()),
    };
    assert!(journal.activation_approval(&published).is_err());
    let frozen = Journal {
        device: Device::Source,
        phase: Phase::Frozen(published.offer.attempt),
        ..journal
    };
    let status = frozen.status(None).unwrap();
    assert_eq!(status["next"], crate::sync::RETIRED_TRANSFER);
    assert!(status.get("approval").is_none());
}

// Digests from b98b100, including the outer registration and the exact approval inputs.
#[test]
fn v3_registrations_and_approvals_match_existing_installations() {
    use crate::sync::{Journal, Phase, transfer};
    let pair = pair();
    let pins = transfer::Pins {
        workspace_id: pair.workspace_id.clone(),
        policy_revision: "b".repeat(40),
        dolt_commit: "a".repeat(32),
        asset_git_commit: "d".repeat(40),
        projects: vec![],
        conversations_sha256: None,
    };
    let published = Published {
        offer: offer(),
        oid: "b".repeat(40),
    };
    let root = "/synthetic/루트";
    let mut registrations = Vec::new();
    for phase in [
        Phase::Owned {
            nonce: "01900000-0000-4000-8000-000000000010".into(),
        },
        Phase::Waiting,
        Phase::Frozen(offer().attempt),
        Phase::Uploading(offer().attempt),
        Phase::Publishing(offer()),
        Phase::Offered(published.clone()),
        Phase::Received(published.clone()),
        Phase::Accepting(published.clone()),
    ] {
        let device = match phase {
            Phase::Waiting | Phase::Received(_) | Phase::Accepting(_) => Device::Receiver,
            _ => Device::Source,
        };
        let journal = Journal {
            pair: pair.clone(),
            anchor: start().anchor,
            device,
            root: (!matches!(phase, Phase::Waiting)).then(|| root.into()),
            phase,
        };
        registrations.extend(transfer::registration_fixture(
            &pins,
            root,
            &journal.encode().unwrap(),
            journal.phase.required_access(),
        ));
        match journal.phase {
            Phase::Owned { .. } => {
                assert_eq!(
                    journal.offer_approval(&pins, "synthetic-stop").unwrap(),
                    "5ab648c94937b093ad80f39049faa5f76ee2e8baca67b8d002f0c37301072701"
                );
                assert_eq!(
                    journal
                        .readme_approval("#1", &pins.dolt_commit, &pair.seed, "sample")
                        .unwrap(),
                    "8383feccac7186b2a22ae9694b1b505bf5a265dfd4fe74ac409555dd3da74251"
                );
            }
            Phase::Received(_) | Phase::Accepting(_) => assert_eq!(
                journal.activation_approval(&published).unwrap(),
                "eafad42e0ae9ff79f8761f82163c9b24f34db96bccfc175b7e639934350785a8"
            ),
            _ => {}
        }
    }
    assert_eq!(
        digest(&registrations),
        "ba4963bd0d619b3e5785b0259cf7fe9ef540a689421c67dc60c4bd1d3313794a"
    );
}
