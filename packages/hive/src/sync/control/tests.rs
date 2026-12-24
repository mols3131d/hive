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
