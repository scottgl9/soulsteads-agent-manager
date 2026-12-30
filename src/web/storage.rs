//! HTTP handlers for node disk usage and volume history.
use super::{App, VaultSession, storage_error, vault_ssh_error};
use crate::{
    disk::{MachineReport, Sample},
    vault::SshRefusal,
};
use anyhow::Result;
use axum::{
    Extension, Json,
    extract::State,
    http::StatusCode as Code,
    response::{IntoResponse, Response},
};

pub(super) async fn overview(State(app): State<App>) -> Result<Json<Vec<MachineReport>>, Code> {
    let mut store = app.storage.lock().map_err(storage_error)?;
    app.fleet
        .machine
        .iter()
        .map(|machine| store.report(machine))
        .collect::<Result<_>>()
        .map(Json)
        .map_err(storage_error)
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct StorageCheck {}

pub(super) async fn check(
    State(app): State<App>,
    Extension(session): Extension<VaultSession>,
    axum::extract::Path(node): axum::extract::Path<String>,
    Json(StorageCheck {}): Json<StorageCheck>,
) -> Result<Json<MachineReport>, Response> {
    let (index, machine) = app
        .fleet
        .machine
        .iter()
        .enumerate()
        .find(|(_, machine)| machine.id == node)
        .ok_or_else(|| Code::NOT_FOUND.into_response())?;
    let access = app.access(session);
    machine.admit_effect(access).map_err(storage_vault_denial)?;
    let _machine = app.storage_nodes[index]
        .try_acquire()
        .map_err(|_| Code::TOO_MANY_REQUESTS.into_response())?;
    let _permit = app
        .storage_checks
        .try_acquire()
        .map_err(|_| Code::TOO_MANY_REQUESTS.into_response())?;
    let reply = match machine.storage(&app.paths, access).await {
        Ok(reply) => Some(reply),
        Err(error) => {
            if let Some(refusal) = error.downcast_ref::<SshRefusal>() {
                return Err(storage_vault_denial(*refusal));
            }
            None
        }
    };
    let unavailable = || Code::INTERNAL_SERVER_ERROR.into_response();
    let mut store = app.storage.lock().map_err(|_| unavailable())?;
    store
        .record(&node, reply, &app.fleet)
        .map_err(|_| unavailable())?;
    Ok(Json(store.report(machine).map_err(|_| unavailable())?))
}

fn storage_vault_denial(refusal: SshRefusal) -> Response {
    let mut response = vault_ssh_error(refusal).into_response();
    response.headers_mut().insert(
        "x-manager-vault-ssh",
        axum::http::HeaderValue::from_static("unavailable"),
    );
    response
}

pub(super) async fn history(
    State(app): State<App>,
    axum::extract::Path((node, volume)): axum::extract::Path<(String, String)>,
) -> Result<Json<Vec<Sample>>, Code> {
    if !app.fleet.machine.iter().any(|machine| machine.id == node) || !crate::node::valid(&volume) {
        return Err(Code::NOT_FOUND);
    }
    app.storage
        .lock()
        .map_err(storage_error)?
        .history(&node, &volume)
        .map_err(storage_error)?
        .map(Json)
        .ok_or(Code::NOT_FOUND)
}
