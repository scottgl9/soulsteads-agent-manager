//! Internal, opt-in test-only projection. No receipt issuance API, probe,
//! product credential, production route, service control, or database.

use crate::{
    messaging_artifact::{NativeProduct, Observation, Status},
    node::{Item, Kind, Presence, Service},
};
use uuid::Uuid;

// Trusted fixture clock in seconds; no runtime time source or persistence.
type Timestamp = u64;

#[derive(Clone, PartialEq, Eq)]
struct ArtifactIdentity {
    release: &'static str,
    archive_sha256: [u8; 32],
    binary_sha256: [u8; 32],
}

/// A trusted fixture supplies these independently approved bindings. Neither
/// the existing Item nor Status is enough to construct this identity.
#[derive(Clone, PartialEq, Eq)]
struct Binding {
    machine: String,
    resource: String,
    product: NativeProduct,
    instance: Uuid,
    policy_generation: [u8; 32],
    artifact: ArtifactIdentity,
}

impl Binding {
    fn approved_workboard_fixture(
        machine: &str,
        resource: &str,
        instance: Uuid,
        policy_generation: [u8; 32],
        archive_sha256: [u8; 32],
        binary_sha256: [u8; 32],
    ) -> Option<Self> {
        if !crate::node::valid(machine)
            || !crate::node::valid(resource)
            || instance.is_nil()
            || policy_generation == [0; 32]
            || archive_sha256 == [0; 32]
            || binary_sha256 == [0; 32]
        {
            return None;
        }
        Some(Self {
            machine: machine.into(),
            resource: resource.into(),
            product: NativeProduct::Workboard,
            instance,
            policy_generation,
            artifact: ArtifactIdentity {
                release: NativeProduct::Workboard.version(),
                archive_sha256,
                binary_sha256,
            },
        })
    }
}

struct Inventory<'a> {
    // The trusted fixture supplies machine, instance, policy and artifact
    // identity independently; never derive these from a display name or ID.
    binding: &'a Binding,
    observed_at: Timestamp,
    online: bool,
    item: Option<&'a Item>,
    install: Option<&'a Status>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReadOutcome {
    VerifiedRead,
    Denied,
    CheckFailed,
}

/// A separately verified Workboard authenticated project-read receipt, from
/// an explicitly trusted product-local verifier in a future design. Only
/// constructed by this test fixture; no real verification/admission is wired.
struct VerifiedReadReceipt {
    binding: Binding,
    generation: u64,
    checked_at: Timestamp,
    result: ReadOutcome,
}

#[derive(Clone, Copy)]
struct CheckWatermark {
    generation: u64,
    checked_at: Timestamp,
    result: ReadOutcome,
}

struct Clock {
    now: Timestamp,
    // Per exact binding, trusted latest observation/check watermarks.
    previous_observation: Option<Timestamp>,
    previous_check: Option<CheckWatermark>,
    max_age: Timestamp,
}
impl Clock {
    fn valid(&self) -> bool {
        self.max_age != 0
            && self
                .previous_observation
                .is_none_or(|previous| previous <= self.now)
            && self
                .previous_check
                .is_none_or(|previous| previous.generation != 0 && previous.checked_at <= self.now)
    }
    fn age(&self, timestamp: Timestamp) -> Option<Timestamp> {
        self.now.checked_sub(timestamp)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MarkerObservation {
    Present,
    Missing,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProcessObservation {
    Running,
    Stopped,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InstallObservation {
    NotObserved,
    NotEnrolled,
    ArchiveRejected,
    ArchiveVerified,
    ReceiptMatches,
    ExistingUnverified,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Readiness {
    // This is a missing *registered marker*, not a proof the product is absent.
    MissingMarker,
    NotChecked,
    VerifiedRead,
    Denied,
    CheckFailed,
    Unknown,
    Stale,
}

#[derive(Debug, PartialEq, Eq)]
struct Projection {
    observed_at: Option<Timestamp>,
    marker: MarkerObservation,
    process: ProcessObservation,
    listening: Option<bool>,
    install: InstallObservation,
    readiness: Readiness,
    checked_at: Option<Timestamp>,
}
impl Projection {
    fn unknown() -> Self {
        Self {
            observed_at: None,
            marker: MarkerObservation::Unknown,
            process: ProcessObservation::Unknown,
            listening: None,
            install: InstallObservation::Unknown,
            readiness: Readiness::Unknown,
            checked_at: None,
        }
    }
}

fn digest_hex(value: &[u8; 32]) -> String {
    value.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn install_observation(binding: &Binding, status: Option<&Status>) -> Option<InstallObservation> {
    let Some(status) = status else {
        return Some(InstallObservation::NotObserved);
    };
    if status.release != binding.artifact.release {
        return None;
    }
    let expected = digest_hex(&binding.artifact.archive_sha256);
    if status
        .archive_sha256
        .as_ref()
        .is_some_and(|value| value != &expected)
        || matches!(
            status.outcome,
            Observation::ArchiveVerified | Observation::ReceiptMatches
        ) && status.archive_sha256.as_deref() != Some(expected.as_str())
    {
        return None;
    }
    // runtime_checked and install_granted are intentionally not authority
    // for this separate read projection and are never written.
    Some(match status.outcome {
        Observation::NotEnrolled => InstallObservation::NotEnrolled,
        Observation::Unavailable => InstallObservation::Unknown,
        Observation::ArchiveRejected => InstallObservation::ArchiveRejected,
        Observation::ArchiveVerified => InstallObservation::ArchiveVerified,
        Observation::ReceiptMatches => InstallObservation::ReceiptMatches,
        Observation::ExistingUnverified => InstallObservation::ExistingUnverified,
    })
}

fn process_observation(service: Option<&Service>) -> ProcessObservation {
    match service {
        Some(s)
            if s.state == "active"
                && s.sub == "running"
                && s.pid > 0
                && s.invocation.len() == 32 =>
        {
            ProcessObservation::Running
        }
        Some(s) if matches!(s.state.as_str(), "inactive" | "failed") && s.pid == 0 => {
            ProcessObservation::Stopped
        }
        // No enrolled unit, unknown supervisor state, or ambiguous response
        // is not "stopped", and TCP never fills this field.
        _ => ProcessObservation::Unknown,
    }
}

fn project(
    approved: &Binding,
    inventory: Inventory<'_>,
    receipt: Option<&VerifiedReadReceipt>,
    clock: &Clock,
) -> Projection {
    let mut output = Projection::unknown();
    if approved.product != NativeProduct::Workboard
        || approved != inventory.binding
        || !clock.valid()
        || !inventory.online
    {
        return output;
    }
    let Some(item) = inventory.item else {
        return output;
    };
    if item.id != approved.resource || item.kind != Kind::Workboard {
        return output;
    }
    let Some(age) = clock.age(inventory.observed_at) else {
        return output;
    };
    let Some(install) = install_observation(approved, inventory.install) else {
        return output;
    };
    output.observed_at = Some(inventory.observed_at);
    if age > clock.max_age
        || clock
            .previous_observation
            .is_some_and(|latest| inventory.observed_at < latest)
    {
        // Never present last-known inventory as current facts.
        output.readiness = Readiness::Stale;
        return output;
    }
    output.marker = match item.presence {
        Presence::Present => MarkerObservation::Present,
        Presence::Missing => MarkerObservation::Missing,
        _ => MarkerObservation::Unknown,
    };
    output.process = process_observation(item.service.as_ref());
    output.listening = item.listening;
    output.install = install;

    // Do not reveal the timestamp or outcome of a foreign receipt.
    if receipt.is_some_and(|r| {
        &r.binding != approved
            || r.generation == 0
            || clock.age(r.checked_at).is_none()
            || clock.previous_check.is_some_and(|latest| {
                r.generation == latest.generation
                    && (r.checked_at != latest.checked_at || r.result != latest.result)
            })
    }) {
        return output;
    }
    if output.marker == MarkerObservation::Missing {
        output.readiness = Readiness::MissingMarker;
        return output;
    }
    if output.marker == MarkerObservation::Unknown {
        return output;
    }
    let Some(receipt) = receipt else {
        output.readiness = Readiness::NotChecked;
        return output;
    };
    output.checked_at = Some(receipt.checked_at);
    let Some(age) = clock.age(receipt.checked_at) else {
        return output;
    };
    if age > clock.max_age
        || clock.previous_check.is_some_and(|latest| {
            receipt.generation < latest.generation || receipt.checked_at < latest.checked_at
        })
    {
        output.readiness = Readiness::Stale;
        return output;
    }
    // A fresh receipt does not override a now-unreachable transport or a
    // known stopped enrolled process; keep that evidence timestamp only.
    if output.listening == Some(false) || output.process == ProcessObservation::Stopped {
        return output;
    }
    output.readiness = match receipt.result {
        ReadOutcome::VerifiedRead => Readiness::VerifiedRead,
        ReadOutcome::Denied => Readiness::Denied,
        ReadOutcome::CheckFailed => Readiness::CheckFailed,
    };
    output
}

#[cfg(test)]
mod tests;
