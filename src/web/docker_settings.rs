use super::{App, Code, Json, State, VaultSession, native_owner};
use crate::{
    docker::settings::{Change, Policy, sockets},
    settings,
};
use axum::{Extension, extract::Path, http::HeaderMap};
use serde_json::{Value, json};

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    revision: String,
    change: Change,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Request {
    edit: Option<Edit>,
}

type Failure = (Code, Json<Value>);

fn problem(message: &str) -> Failure {
    (Code::BAD_REQUEST, Json(json!({"error":message})))
}

pub(super) async fn configure(
    State(app): State<App>,
    Extension(session): Extension<VaultSession>,
    headers: HeaderMap,
    Path(node): Path<String>,
    Json(Request { edit: input }): Json<Request>,
) -> Result<Json<Value>, Failure> {
    let owner = || {
        native_owner(&app, &headers).map_err(|code| (code, Json(json!({"error":"Sign in again."}))))
    };
    owner()?;
    let name = format!("node:{node}");
    let machine = app
        .fleet
        .machine
        .iter()
        .find(|m| m.id == node && m.local.is_some())
        .ok_or_else(|| problem("Choose a local machine."))?;
    let doc = settings::get(&app.paths, &name)
        .map_err(|_| problem("Cannot read the private node policy."))?;
    if machine.local.as_ref() != settings::target(&app.paths, &name).ok().as_ref() {
        return Err(problem("Reload the current local inventory first."));
    }
    let policy =
        toml::from_str::<Policy>(&doc.text).map_err(|_| problem("Check the local node policy."))?;
    if let Some(edit) = &input
        && edit.revision != doc.revision
    {
        return Err(problem("Policy changed. Reload Docker settings."));
    }
    let report = if input
        .as_ref()
        .is_none_or(|edit| edit.change.needs_inventory())
    {
        let _permit = app
            .container_readers
            .try_acquire()
            .map_err(|_| problem("Inventory is busy. Try again."))?;
        Some(machine.containers(&app.paths, app.access(session)).await)
    } else {
        None
    };
    owner()?;
    if let Some(edit) = input {
        let next = edit
            .change
            .apply(&doc.text, report.as_ref())
            .map_err(|e| problem(&e.to_string()))?;
        let origin =
            url::Url::parse(&app.origin).map_err(|_| problem("Invalid console origin."))?;
        settings::save_at(
            &app.paths,
            &name,
            &edit.revision,
            &next,
            &origin,
            machine.local.as_deref(),
        )
        .map_err(|e| problem(&e.to_string()))?;
        Ok(Json(json!({"saved":true})))
    } else {
        Ok(Json(
            json!({"revision":doc.revision, "sockets":sockets(), "docker":policy.docker, "report":report}),
        ))
    }
}
