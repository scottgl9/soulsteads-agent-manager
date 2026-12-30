use super::*;
use crate::skillstore_backup::Profile;

fn claim(ticket: Uuid) -> BackupClaim {
    BackupClaim {
        ticket,
        node: "node".into(),
        target: Target {
            profile: Profile {
                root: "user".into(),
                profile: "atlas".into(),
            },
            destination: "archive".into(),
        },
        transport: "a".repeat(64),
        transport_kind: "local".into(),
        revision: Revision {
            binding: "b".repeat(64),
            source: "c".repeat(64),
            scope: "d".repeat(64),
            namespace: Some("a".repeat(64)),
        },
    }
}

fn candidate(id: char, name: &str, byte: char) -> Candidate {
    Candidate {
        candidate_id: id.to_string().repeat(64),
        name: name.into(),
        digest: format!("sha256:{}", byte.to_string().repeat(64)),
    }
}

fn absent(item: Candidate) -> ItemResult {
    let mut item = ItemResult::with_status(item, Status::Unconfirmed);
    item.head_revision = Some(0);
    item
}

#[test]
fn same_skillstore_namespace_cannot_start_twice_under_different_routes() {
    let root = tempfile::tempdir().unwrap();
    let journal = Journal::open(root.path()).unwrap();
    let original = claim(Uuid::new_v4());
    let mut alias = claim(Uuid::new_v4());
    alias.node = "other-node".into();
    alias.target.profile.profile = "other-profile".into();
    alias.target.destination = "alias".into();
    alias.revision.binding = "e".repeat(64);
    alias.revision.source = "f".repeat(64);
    alias.revision.scope = "0".repeat(64);
    let selected = [candidate('1', "fixture-skill", 'a')];
    assert!(
        journal
            .begin_backup(&original, Uuid::new_v4(), &selected)
            .unwrap()
    );
    assert!(
        !journal
            .begin_backup(&alias, Uuid::new_v4(), &selected)
            .unwrap()
    );
    journal
        .finish_backup(original.ticket, original.ticket, AttemptResult::Unknown)
        .unwrap();
    drop(journal);

    let journal = Journal::open(root.path()).unwrap();
    assert!(
        !journal
            .begin_backup(&alias, Uuid::new_v4(), &selected)
            .unwrap()
    );
    assert!(journal.backup_snapshot(alias.ticket).unwrap().is_none());
    let exact = journal.backup_snapshot(original.ticket).unwrap().unwrap();
    assert_eq!(exact.claim.target, original.target);
    assert_eq!(exact.claim.revision, original.revision);
    assert!(exact.unresolved().next().is_some());
}

#[test]
fn a_reused_route_for_another_namespace_does_not_inherit_old_contention() {
    let root = tempfile::tempdir().unwrap();
    let journal = Journal::open(root.path()).unwrap();
    let original = claim(Uuid::new_v4());
    let mut rebound = claim(Uuid::new_v4());
    rebound.revision.binding = "e".repeat(64);
    rebound.revision.scope = "f".repeat(64);
    rebound.revision.namespace = Some("0".repeat(64));
    let selected = [candidate('1', "fixture-skill", 'a')];
    assert!(
        journal
            .begin_backup(&original, Uuid::new_v4(), &selected)
            .unwrap()
    );
    journal
        .finish_backup(original.ticket, original.ticket, AttemptResult::Unknown)
        .unwrap();
    assert!(
        journal
            .begin_backup(&rebound, Uuid::new_v4(), &selected)
            .unwrap()
    );
    let retained = journal.backup_snapshot(original.ticket).unwrap().unwrap();
    assert_eq!(retained.claim.revision, original.revision);
    assert!(retained.unresolved().next().is_some());
    let fresh = journal.backup_snapshot(rebound.ticket).unwrap().unwrap();
    assert_eq!(fresh.claim.revision, rebound.revision);
    assert!(fresh.pending());
}

#[test]
fn legacy_namespace_is_recorded_only_after_exact_readback() {
    let root = tempfile::tempdir().unwrap();
    let journal = Journal::open(root.path()).unwrap();
    let original = claim(Uuid::new_v4());
    let selected = [candidate('1', "fixture-skill", 'a')];
    assert!(
        journal
            .begin_backup(&original, Uuid::new_v4(), &selected)
            .unwrap()
    );
    journal
        .finish_backup(original.ticket, original.ticket, AttemptResult::Unknown)
        .unwrap();
    journal
        .db
        .execute_batch(
            "DROP INDEX backup_namespace; ALTER TABLE backup_operation DROP COLUMN namespace;",
        )
        .unwrap();
    drop(journal);

    let journal = Journal::open(root.path()).unwrap();
    let legacy = journal.backup_snapshot(original.ticket).unwrap().unwrap();
    assert!(legacy.claim.revision.namespace.is_none());
    let mut distinct = claim(Uuid::new_v4());
    distinct.target.destination = "another-destination".into();
    distinct.revision.namespace = Some("0".repeat(64));
    let unknown = [ItemResult::with_status(
        selected[0].clone(),
        Status::Unconfirmed,
    )];
    assert!(
        !journal
            .begin_backup(&distinct, Uuid::new_v4(), &selected)
            .unwrap()
    );
    let mut wrong = original.revision.clone();
    wrong.binding = "0".repeat(64);
    assert!(journal.check_backup(&legacy, &wrong, &unknown).is_err());
    let still_legacy = journal.backup_snapshot(original.ticket).unwrap().unwrap();
    assert!(still_legacy.claim.revision.namespace.is_none());
    assert_eq!(still_legacy.readback_generation, legacy.readback_generation);

    journal
        .check_backup(&legacy, &original.revision, &unknown)
        .unwrap();
    let bound = journal.backup_snapshot(original.ticket).unwrap().unwrap();
    assert_eq!(bound.claim.revision, original.revision);
    assert!(bound.unresolved().next().is_some());
    assert!(
        journal
            .begin_backup(&distinct, Uuid::new_v4(), &selected)
            .unwrap()
    );
    let mut alias = claim(Uuid::new_v4());
    alias.target.destination = "alias".into();
    assert!(
        !journal
            .begin_backup(&alias, Uuid::new_v4(), &selected)
            .unwrap()
    );
}

#[test]
fn legacy_aliases_can_reapprove_disjoint_absent_skills_one_at_a_time() {
    let root = tempfile::tempdir().unwrap();
    let first = claim(Uuid::new_v4());
    let mut alias = claim(Uuid::new_v4());
    alias.target.destination = "alias".into();
    alias.revision.binding = "e".repeat(64);
    let first_selection = [candidate('1', "first-skill", 'a')];
    let alias_selection = [candidate('2', "alias-skill", 'b')];
    let journal = Journal::open(root.path()).unwrap();
    let mut fixture_alias = alias.clone();
    fixture_alias.revision.namespace = Some("0".repeat(64));
    // As in the old release, both label-disjoint receipts already exist.
    assert!(
        journal
            .begin_backup(&first, Uuid::new_v4(), &first_selection)
            .unwrap()
    );
    assert!(
        journal
            .begin_backup(&fixture_alias, Uuid::new_v4(), &alias_selection)
            .unwrap()
    );
    journal
        .db
        .execute_batch(
            "DROP INDEX backup_namespace; ALTER TABLE backup_operation DROP COLUMN namespace;",
        )
        .unwrap();
    drop(journal);

    let journal = Journal::open(root.path()).unwrap();
    let recover = |claim: &BackupClaim, selected: &Candidate| {
        let receipt = journal.backup_snapshot(claim.ticket).unwrap().unwrap();
        assert!(receipt.claim.revision.namespace.is_none());
        journal
            .check_backup(&receipt, &claim.revision, &[absent(selected.clone())])
            .unwrap();
        let ready = journal.backup_snapshot(claim.ticket).unwrap().unwrap();
        assert!(ready.can_review_again());
        ready
    };
    let first_ready = recover(&first, &first_selection[0]);
    let alias_ready = recover(&alias, &alias_selection[0]);

    let mut wrong_binding = alias.clone();
    wrong_binding.ticket = Uuid::new_v4();
    let overlapping = [candidate('3', "first-skill", 'c')];
    assert!(
        !journal
            .begin_backup(&wrong_binding, Uuid::new_v4(), &overlapping)
            .unwrap()
    );
    assert!(
        journal
            .backup_snapshot(wrong_binding.ticket)
            .unwrap()
            .is_none()
    );

    let attempt = Uuid::new_v4();
    assert!(
        journal
            .reapprove_backup(
                &first_ready,
                &first.revision,
                Uuid::new_v4(),
                attempt,
                &first_selection
            )
            .unwrap()
    );
    let same_alias = |receipt: &Snapshot| {
        journal
            .reapprove_backup(
                receipt,
                &alias.revision,
                Uuid::new_v4(),
                Uuid::new_v4(),
                &alias_selection,
            )
            .unwrap()
    };
    assert!(
        !same_alias(&alias_ready),
        "pending work still blocks across labels"
    );
    let mut saved = ItemResult::with_status(first_selection[0].clone(), Status::Saved);
    saved.initial_revision = Some(1);
    saved.head_revision = Some(1);
    journal
        .finish_backup(first.ticket, attempt, AttemptResult::Known(vec![saved]))
        .unwrap();
    assert!(same_alias(&alias_ready));
}

#[test]
fn overlapping_legacy_alias_retry_requires_sibling_readback() {
    check_legacy_overlap(false, false);
}

#[test]
fn overlapping_unbound_legacy_alias_is_not_assumed_to_be_a_different_namespace() {
    check_legacy_overlap(true, false);
}

#[test]
fn changed_package_can_supersede_only_its_original_binding_with_two_alias_receipts() {
    check_legacy_overlap(false, true);
}

fn check_legacy_overlap(peer_unbound: bool, replace: bool) {
    let root = tempfile::tempdir().unwrap();
    let journal = Journal::open(root.path()).unwrap();
    let first = claim(Uuid::new_v4());
    let mut alias = claim(Uuid::new_v4());
    alias.target.destination = "alias".into();
    alias.revision.binding = "e".repeat(64);
    let left = [candidate('1', "shared-skill", 'a')];
    alias.revision.scope = "f".repeat(64);
    let right = [candidate('2', "shared-skill", 'a')];
    let mut fixture_alias = alias.clone();
    fixture_alias.revision.namespace = Some("0".repeat(64));
    assert!(journal.begin_backup(&first, Uuid::new_v4(), &left).unwrap());
    assert!(
        journal
            .begin_backup(&fixture_alias, Uuid::new_v4(), &right)
            .unwrap()
    );
    journal
        .db
        .execute("UPDATE backup_operation SET namespace=NULL", [])
        .unwrap();
    drop(journal);

    let journal = Journal::open(root.path()).unwrap();
    let snapshot = |claim: &BackupClaim| journal.backup_snapshot(claim.ticket).unwrap().unwrap();
    journal
        .check_backup(
            &snapshot(&first),
            &first.revision,
            &[absent(left[0].clone())],
        )
        .unwrap();
    journal
        .check_backup(
            &snapshot(&alias),
            &alias.revision,
            &[absent(right[0].clone())],
        )
        .unwrap();
    if peer_unbound {
        // Equivalent to a verified-absent row retained from before the
        // upgrade; preview under the exact binding can supply its new key.
        journal
            .db
            .execute(
                "UPDATE backup_operation SET namespace=NULL WHERE ticket=?",
                [alias.ticket.to_string()],
            )
            .unwrap();
    }
    let (first_ready, alias_ready) = (snapshot(&first), snapshot(&alias));
    assert!(first_ready.can_review_again() && alias_ready.can_review_again());
    let mut replacement = first.clone();
    replacement.ticket = Uuid::new_v4();
    let changed = [candidate('3', "shared-skill", 'c')];
    let mut external = replacement.clone();
    external.revision.binding = "0".repeat(64);
    assert!(
        !journal
            .begin_backup(&external, Uuid::new_v4(), &changed)
            .unwrap()
    );
    if peer_unbound {
        assert!(
            !journal
                .begin_backup(&replacement, Uuid::new_v4(), &changed)
                .unwrap()
        );
    }
    let (active, attempt, saved_item, sibling_status) = if replace {
        assert!(
            journal
                .begin_backup(&replacement, Uuid::new_v4(), &changed)
                .unwrap()
        );
        let archive = snapshot(&first);
        assert_eq!(
            archive.superseded[&left[0].candidate_id],
            replacement.ticket
        );
        assert_eq!(archive.items[0].head_revision, Some(0));
        assert_eq!(archive.claim.revision, first.revision);
        (
            replacement.ticket,
            replacement.ticket,
            &changed[0],
            Status::Conflict,
        )
    } else {
        let attempt = Uuid::new_v4();
        assert!(
            journal
                .reapprove_backup(
                    &first_ready,
                    &first.revision,
                    Uuid::new_v4(),
                    attempt,
                    &left,
                )
                .unwrap()
        );
        (first.ticket, attempt, &left[0], Status::Confirmed)
    };
    let retry_alias = || {
        journal
            .reapprove_backup(
                &alias_ready,
                &alias.revision,
                Uuid::new_v4(),
                Uuid::new_v4(),
                &right,
            )
            .unwrap()
    };
    assert!(!retry_alias());
    let sibling = snapshot(&alias);
    assert_eq!(sibling.claim.revision, alias_ready.claim.revision);
    assert!(sibling.claim.revision.matches_verified(&alias.revision));
    assert_eq!(sibling.claim.revision.namespace.is_none(), peer_unbound);
    assert!(sibling.superseded.is_empty() && !sibling.can_review_again());
    assert_eq!(sibling.unresolved().count(), 1);
    assert!(sibling.readback_generation > alias_ready.readback_generation);

    let mut saved = ItemResult::with_status(saved_item.clone(), Status::Saved);
    saved.initial_revision = Some(1);
    saved.head_revision = Some(1);
    journal
        .finish_backup(active, attempt, AttemptResult::Known(vec![saved]))
        .unwrap();
    assert!(
        !retry_alias(),
        "a stale review cannot dispatch after its sibling settles"
    );
    journal
        .check_backup(&sibling, &alias.revision, &[absent(right[0].clone())])
        .unwrap();
    let unresolved = snapshot(&alias);
    assert!(
        !unresolved.can_review_again(),
        "an absence check begun while the peer was pending cannot admit another retry"
    );
    let mut confirmed = ItemResult::with_status(right[0].clone(), sibling_status);
    confirmed.initial_revision = Some(1);
    confirmed.head_revision = Some(1);
    journal
        .check_backup(&unresolved, &alias.revision, &[confirmed])
        .unwrap();
    let terminal = snapshot(&alias);
    assert_eq!(terminal.items[0].status, sibling_status);
    assert_eq!(terminal.last_attempt, alias.ticket);
    assert!(terminal.superseded.is_empty() && !terminal.can_review_again());
}

#[test]
fn archived_absence_survives_interruption_before_the_replacement_dispatch() {
    let root = tempfile::tempdir().unwrap();
    let original = claim(Uuid::new_v4());
    let replacement = claim(Uuid::new_v4());
    let unchanged = candidate('1', "unchanged", 'a');
    let previous = candidate('2', "replacement", 'b');
    let changed = candidate('2', "replacement", 'c');
    let original_review = Uuid::new_v4();
    let replacement_review = Uuid::new_v4();
    let journal = Journal::open(root.path()).unwrap();
    assert!(
        journal
            .begin_backup(
                &original,
                original_review,
                &[unchanged.clone(), previous.clone()]
            )
            .unwrap()
    );
    journal
        .finish_backup(original.ticket, original.ticket, AttemptResult::Unknown)
        .unwrap();
    let unknown = journal.backup_snapshot(original.ticket).unwrap().unwrap();
    assert!(
        !journal
            .begin_backup(
                &replacement,
                replacement_review,
                std::slice::from_ref(&changed)
            )
            .unwrap()
    );
    journal
        .check_backup(
            &unknown,
            &original.revision,
            &[absent(unchanged.clone()), absent(previous.clone())],
        )
        .unwrap();
    let old_check = journal.backup_snapshot(original.ticket).unwrap().unwrap();
    assert!(
        journal
            .begin_backup(
                &replacement,
                replacement_review,
                std::slice::from_ref(&changed)
            )
            .unwrap()
    );
    drop(journal);

    let journal = Journal::open(root.path()).unwrap();
    let recovered = journal
        .backup_snapshot(replacement.ticket)
        .unwrap()
        .unwrap();
    assert_eq!(recovered.items[0].status, Status::Unconfirmed);
    assert!(!recovered.can_review_again());
    let archive = journal.backup_snapshot(original.ticket).unwrap().unwrap();
    assert_eq!(
        archive.superseded[&previous.candidate_id],
        replacement.ticket
    );
    assert_eq!(archive.items[1].candidate(), previous);
    assert_eq!(archive.items[1].head_revision, Some(0));
    assert_eq!(
        archive
            .verified_absent()
            .map(ItemResult::candidate)
            .collect::<Vec<_>>(),
        std::slice::from_ref(&unchanged)
    );
    assert!(
        !journal
            .reapprove_backup(
                &archive,
                &original.revision,
                Uuid::new_v4(),
                Uuid::new_v4(),
                std::slice::from_ref(&unchanged)
            )
            .unwrap()
    );
    assert!(
        !journal
            .begin_backup(&replacement, Uuid::new_v4(), std::slice::from_ref(&changed))
            .unwrap()
    );
    journal
        .check_backup(
            &old_check,
            &original.revision,
            &[absent(unchanged), absent(previous)],
        )
        .unwrap();
    assert_eq!(
        journal
            .backup_snapshot(original.ticket)
            .unwrap()
            .unwrap()
            .superseded,
        archive.superseded
    );
}
