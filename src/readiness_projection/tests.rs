use super::*;
use serde_json::json;

fn binding() -> Binding {
    Binding::approved_workboard_fixture(
        "machine-a",
        "board",
        Uuid::from_u128(1),
        [1; 32],
        [2; 32],
        [3; 32],
    )
    .unwrap()
}

fn item(marker: &str, listening: Option<bool>, service: Option<serde_json::Value>) -> Item {
    // Parse the actual existing Item/Service types, including their
    // denial of unknown fields; this is not a duplicate wire struct.
    serde_json::from_value(json!({
        "id":"board", "kind":"workboard", "presence":marker, "actions":[],
        "unit":service.as_ref().map(|_|"fixture-workboard.service"),
        "service":service, "listening":listening, "revision":"fixture-action-revision",
        "agents":["fixture-agent"]
    }))
    .unwrap()
}

fn service(running: bool) -> serde_json::Value {
    json!({
        "state":if running {"active"} else {"inactive"},
        "sub":if running {"running"} else {"dead"},
        "pid":if running {123} else {0},
        "restarts":0,
        "invocation":"a".repeat(32),
        "unit_file_state":null,
        "uptime_seconds":null
    })
}

fn status(binding: &Binding, outcome: Observation) -> Status {
    let archive = if matches!(
        outcome,
        Observation::ArchiveVerified | Observation::ReceiptMatches
    ) {
        Some(digest_hex(&binding.artifact.archive_sha256))
    } else {
        None
    };
    // Decode the actual five-field node status wire shape. Local-only
    // display hints remain private to the install-status implementation.
    serde_json::from_value(json!({
        "outcome": outcome,
        "release": binding.artifact.release,
        "archive_sha256": archive,
        "runtime_checked": false,
        "install_granted": false
    }))
    .unwrap()
}

#[test]
fn fixture_status_uses_strict_node_wire_without_local_display_hints() {
    let b = binding();
    let wire = serde_json::to_value(status(&b, Observation::ArchiveVerified)).unwrap();
    assert_eq!(
        wire,
        json!({
            "outcome": "archive_verified",
            "release": b.artifact.release,
            "archive_sha256": digest_hex(&b.artifact.archive_sha256),
            "runtime_checked": false,
            "install_granted": false
        })
    );
    for field in ["detail", "expected_asset", "min_glibc_minor"] {
        let mut extra = wire.clone();
        extra[field] = json!("fixture-only");
        assert!(serde_json::from_value::<Status>(extra).is_err());
    }
}

fn inventory<'a>(
    binding: &'a Binding,
    item: &'a Item,
    status: Option<&'a Status>,
) -> Inventory<'a> {
    Inventory {
        binding,
        observed_at: 100,
        online: true,
        item: Some(item),
        install: status,
    }
}
fn clock() -> Clock {
    Clock {
        now: 110,
        previous_observation: Some(100),
        previous_check: None,
        max_age: 30,
    }
}
fn receipt(binding: &Binding, checked_at: Timestamp, result: ReadOutcome) -> VerifiedReadReceipt {
    VerifiedReadReceipt {
        binding: binding.clone(),
        generation: checked_at,
        checked_at,
        result,
    }
}

#[test]
fn presence_install_process_and_tcp_are_independent_from_native_read() {
    let b = binding();
    let no_board = item("missing", Some(false), None);
    let p = project(&b, inventory(&b, &no_board, None), None, &clock());
    assert_eq!(p.marker, MarkerObservation::Missing);
    assert_eq!(p.readiness, Readiness::MissingMarker);
    assert_eq!(p.process, ProcessObservation::Unknown);
    let board = item("present", Some(false), None);
    let staged = status(&b, Observation::ArchiveVerified);
    let p = project(&b, inventory(&b, &board, Some(&staged)), None, &clock());
    assert_eq!(p.install, InstallObservation::ArchiveVerified);
    assert_eq!(p.readiness, Readiness::NotChecked);
    let installed = status(&b, Observation::ReceiptMatches);
    let p = project(&b, inventory(&b, &board, Some(&installed)), None, &clock());
    assert_eq!(p.install, InstallObservation::ReceiptMatches);
    assert_eq!(p.readiness, Readiness::NotChecked);
    let listening = item("present", Some(true), None);
    let p = project(
        &b,
        inventory(&b, &listening, Some(&installed)),
        None,
        &clock(),
    );
    assert_eq!(p.listening, Some(true));
    assert_eq!(p.process, ProcessObservation::Unknown);
    assert_eq!(p.readiness, Readiness::NotChecked);
    assert!(!installed.runtime_checked);
}

#[test]
fn denied_native_read_does_not_change_service_or_listener_or_install_receipt() {
    let b = binding();
    let board = item("present", Some(true), Some(service(true)));
    let mut installed = status(&b, Observation::ReceiptMatches);
    // Even an asserted runtime_checked flag is not a product-local read receipt.
    installed.runtime_checked = true;
    let no_read = project(&b, inventory(&b, &board, Some(&installed)), None, &clock());
    assert_eq!(no_read.readiness, Readiness::NotChecked);
    let denied = receipt(&b, 105, ReadOutcome::Denied);
    let good = receipt(&b, 107, ReadOutcome::VerifiedRead);
    let failure = receipt(&b, 106, ReadOutcome::CheckFailed);
    let p = project(
        &b,
        inventory(&b, &board, Some(&installed)),
        Some(&denied),
        &clock(),
    );
    let q = project(
        &b,
        inventory(&b, &board, Some(&installed)),
        Some(&good),
        &clock(),
    );
    let r = project(
        &b,
        inventory(&b, &board, Some(&installed)),
        Some(&failure),
        &clock(),
    );
    assert_eq!(p.readiness, Readiness::Denied);
    assert_eq!(q.readiness, Readiness::VerifiedRead);
    assert_eq!(r.readiness, Readiness::CheckFailed);
    assert_eq!(
        (p.checked_at, q.checked_at, r.checked_at),
        (Some(105), Some(107), Some(106))
    );
    for view in [p, q, r] {
        assert_eq!(view.process, ProcessObservation::Running);
        assert_eq!(view.listening, Some(true));
        assert_eq!(view.install, InstallObservation::ReceiptMatches);
        assert_eq!(view.observed_at, Some(100));
    }
    assert!(installed.runtime_checked);
    assert_eq!(board.revision, "fixture-action-revision");
    assert!(board.actions.is_empty());
}

#[test]
fn exact_binding_identity_is_required_and_foreign_receipt_metadata_is_hidden() {
    let b = binding();
    let board = item("present", Some(true), None);
    let mut mismatches = Vec::new();
    let mut foreign = b.clone();
    foreign.machine = "machine-b".into();
    mismatches.push(foreign);
    let mut foreign = b.clone();
    foreign.resource = "other-board".into();
    mismatches.push(foreign);
    let mut foreign = b.clone();
    foreign.product = NativeProduct::Router;
    mismatches.push(foreign);
    let mut foreign = b.clone();
    foreign.instance = Uuid::from_u128(2);
    mismatches.push(foreign);
    let mut foreign = b.clone();
    foreign.policy_generation = [4; 32];
    mismatches.push(foreign);
    let mut foreign = b.clone();
    foreign.artifact.archive_sha256 = [4; 32];
    mismatches.push(foreign);
    let mut foreign = b.clone();
    foreign.artifact.binary_sha256 = [4; 32];
    mismatches.push(foreign);
    let mut foreign = b.clone();
    foreign.artifact.release = "v0.6.0";
    mismatches.push(foreign);
    for foreign in mismatches {
        let bogus = receipt(&foreign, 105, ReadOutcome::VerifiedRead);
        let p = project(&b, inventory(&b, &board, None), Some(&bogus), &clock());
        assert_eq!(p.readiness, Readiness::Unknown);
        assert!(p.checked_at.is_none());
        let foreign_inventory = project(
            &b,
            inventory(&foreign, &board, None),
            Some(&bogus),
            &clock(),
        );
        assert_eq!(foreign_inventory, Projection::unknown());
    }
    let mut wrong_item = item("present", Some(true), None);
    wrong_item.id = "other-board".into();
    assert_eq!(
        project(&b, inventory(&b, &wrong_item, None), None, &clock()),
        Projection::unknown()
    );
}

#[test]
fn stale_future_and_rollback_clock_evidence_cannot_be_ready() {
    let b = binding();
    let board = item("present", Some(true), None);
    let old = receipt(&b, 60, ReadOutcome::VerifiedRead);
    let p = project(&b, inventory(&b, &board, None), Some(&old), &clock());
    assert_eq!(p.readiness, Readiness::Stale);
    assert_eq!(p.checked_at, Some(60));
    let future = receipt(&b, 111, ReadOutcome::VerifiedRead);
    let p = project(&b, inventory(&b, &board, None), Some(&future), &clock());
    assert_eq!(p.readiness, Readiness::Unknown);
    assert!(p.checked_at.is_none());
    let good = receipt(&b, 105, ReadOutcome::VerifiedRead);
    let mut inv = inventory(&b, &board, None);
    inv.observed_at = 60;
    let p = project(&b, inv, Some(&good), &clock());
    assert_eq!(p.readiness, Readiness::Stale);
    assert_eq!(p.marker, MarkerObservation::Unknown);
    assert!(p.listening.is_none());
    let mut inv = inventory(&b, &board, None);
    inv.observed_at = 111;
    assert_eq!(
        project(&b, inv, Some(&good), &clock()),
        Projection::unknown()
    );
    let rollback = Clock {
        now: 110,
        previous_observation: Some(120),
        previous_check: None,
        max_age: 30,
    };
    assert_eq!(
        project(&b, inventory(&b, &board, None), Some(&good), &rollback),
        Projection::unknown()
    );
    // A within-age old observation must not overwrite a newer one.
    let later_inventory = Clock {
        now: 110,
        previous_observation: Some(103),
        previous_check: None,
        max_age: 30,
    };
    let p = project(
        &b,
        inventory(&b, &board, None),
        Some(&good),
        &later_inventory,
    );
    assert_eq!(p.readiness, Readiness::Stale);
    assert_eq!(p.marker, MarkerObservation::Unknown);
    // A delayed successful receipt must not resurrect readiness after a newer check.
    let later_check = Clock {
        now: 110,
        previous_observation: Some(100),
        previous_check: Some(CheckWatermark {
            generation: 107,
            checked_at: 107,
            result: ReadOutcome::Denied,
        }),
        max_age: 30,
    };
    let p = project(&b, inventory(&b, &board, None), Some(&good), &later_check);
    assert_eq!(p.readiness, Readiness::Stale);
    assert_eq!(p.checked_at, Some(105));
    let denied = receipt(&b, 107, ReadOutcome::Denied);
    assert_eq!(
        project(&b, inventory(&b, &board, None), Some(&denied), &later_check).readiness,
        Readiness::Denied
    );
    // Even a timestamp tie cannot replay an older or conflicting outcome.
    let mut same_tick = receipt(&b, 107, ReadOutcome::VerifiedRead);
    same_tick.generation = 106;
    assert_eq!(
        project(
            &b,
            inventory(&b, &board, None),
            Some(&same_tick),
            &later_check
        )
        .readiness,
        Readiness::Stale
    );
    same_tick.generation = 107;
    let p = project(
        &b,
        inventory(&b, &board, None),
        Some(&same_tick),
        &later_check,
    );
    assert_eq!(p.readiness, Readiness::Unknown);
    assert!(p.checked_at.is_none());
    same_tick.generation = 0;
    assert_eq!(
        project(&b, inventory(&b, &board, None), Some(&same_tick), &clock()).readiness,
        Readiness::Unknown
    );
    let rollback_check = Clock {
        now: 110,
        previous_observation: Some(100),
        previous_check: Some(CheckWatermark {
            generation: 120,
            checked_at: 120,
            result: ReadOutcome::Denied,
        }),
        max_age: 30,
    };
    assert_eq!(
        project(
            &b,
            inventory(&b, &board, None),
            Some(&good),
            &rollback_check
        ),
        Projection::unknown()
    );
    let invalid = Clock {
        now: 110,
        previous_observation: None,
        previous_check: None,
        max_age: 0,
    };
    assert_eq!(
        project(&b, inventory(&b, &board, None), Some(&good), &invalid),
        Projection::unknown()
    );
}

#[test]
fn current_offline_missing_or_stopped_observation_cannot_be_overridden_by_old_read() {
    let b = binding();
    let board = item("present", Some(true), None);
    let good = receipt(&b, 105, ReadOutcome::VerifiedRead);
    let mut inv = inventory(&b, &board, None);
    inv.online = false;
    assert_eq!(
        project(&b, inv, Some(&good), &clock()),
        Projection::unknown()
    );
    let missing = item("missing", Some(true), None);
    assert_eq!(
        project(&b, inventory(&b, &missing, None), Some(&good), &clock()).readiness,
        Readiness::MissingMarker
    );
    let no_listener = item("present", Some(false), None);
    let p = project(&b, inventory(&b, &no_listener, None), Some(&good), &clock());
    assert_eq!(p.readiness, Readiness::Unknown);
    assert_eq!(p.listening, Some(false));
    let stopped = item("present", Some(true), Some(service(false)));
    let p = project(&b, inventory(&b, &stopped, None), Some(&good), &clock());
    assert_eq!(p.readiness, Readiness::Unknown);
    assert_eq!(p.process, ProcessObservation::Stopped);
}

#[test]
fn install_binding_mismatch_fails_closed_but_standalone_verified_read_needs_no_install_grant() {
    let b = binding();
    let board = item("present", Some(true), None);
    let good = receipt(&b, 105, ReadOutcome::VerifiedRead);
    let mut wrong = status(&b, Observation::ReceiptMatches);
    wrong.archive_sha256 = Some("a".repeat(64));
    assert_eq!(
        project(
            &b,
            inventory(&b, &board, Some(&wrong)),
            Some(&good),
            &clock()
        ),
        Projection::unknown()
    );
    wrong.archive_sha256 = None;
    assert_eq!(
        project(
            &b,
            inventory(&b, &board, Some(&wrong)),
            Some(&good),
            &clock()
        ),
        Projection::unknown()
    );
    wrong.release = "v0.6.0".into();
    assert_eq!(
        project(
            &b,
            inventory(&b, &board, Some(&wrong)),
            Some(&good),
            &clock()
        ),
        Projection::unknown()
    );
    let standalone = status(&b, Observation::NotEnrolled);
    let p = project(
        &b,
        inventory(&b, &board, Some(&standalone)),
        Some(&good),
        &clock(),
    );
    assert_eq!(p.readiness, Readiness::VerifiedRead);
    assert_eq!(p.install, InstallObservation::NotEnrolled);
    assert!(!standalone.install_granted);
    assert!(!standalone.runtime_checked);
}
