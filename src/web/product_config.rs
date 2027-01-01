use super::*;
use crate::{
    node::product_config::{Operation, Outcome},
    product_settings::{Change, Product},
};
use std::time::{Duration, Instant};

pub(super) struct Pending {
    owner: String,
    node: String,
    product: Product,
    vault: Option<uuid::Uuid>,
    expires: Instant,
    review: String,
    changes: Vec<Change>,
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Preview {
    revision: String,
    changes: Vec<Change>,
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Ticket {
    ticket: uuid::Uuid,
}
fn machine<'a>(app: &'a App, node: &str) -> Result<&'a Machine, Code> {
    app.fleet
        .machine
        .iter()
        .find(|m| m.id == node)
        .ok_or(Code::NOT_FOUND)
}
const SELF_NODE: &str = "@manager";
pub(super) fn vault_binding(
    app: &App,
    node: &str,
    product: Product,
    session: VaultSession,
) -> Result<Option<uuid::Uuid>, Code> {
    if node == SELF_NODE {
        if product != Product::Manager {
            return Err(Code::NOT_FOUND);
        }
        Ok(None)
    } else {
        if !crate::product_config::supported(product) {
            return Err(Code::NOT_FOUND);
        }
        Ok(machine(app, node)?.vault_ssh.as_ref().and(session.0))
    }
}
pub(super) fn audit_node(node: &str) -> &str {
    if node == SELF_NODE {
        "manager-self"
    } else {
        node
    }
}
pub(super) async fn operation(
    app: &App,
    node: &str,
    product: Product,
    session: VaultSession,
    request: Operation,
) -> Result<Outcome, Code> {
    vault_binding(app, node, product, session)?;
    if node == SELF_NODE {
        let root = app.paths.state().to_owned();
        tokio::task::spawn_blocking(move || crate::manager_preferences::run(&root, request))
            .await
            .map_err(storage_error)?
            .map_err(|_| Code::CONFLICT)
    } else {
        machine(app, node)?
            .product_config(&app.paths, app.access(session), product, request)
            .await
            .map_err(node_error)
    }
}
async fn catalog(
    State(app): State<App>,
    headers: axum::http::HeaderMap,
) -> Result<Json<Value>, Code> {
    native_owner(&app, &headers)?;
    Ok(Json(
        json!({"products":["messaging", "router", "harness", "computer", "forge", "gateway", "home", "workboard", "skillstore", "acp", "manager"], "machines": app.fleet.machine.iter().map(|m| &m.id).collect::<Vec<_>>()}),
    ))
}
async fn inspect(
    State(app): State<App>,
    Extension(session): Extension<VaultSession>,
    headers: axum::http::HeaderMap,
    axum::extract::Path((node, product)): axum::extract::Path<(String, Product)>,
) -> Result<Json<Outcome>, Code> {
    native_owner(&app, &headers)?;
    let _permit = app
        .install_readers
        .clone()
        .try_acquire_owned()
        .map_err(|_| Code::TOO_MANY_REQUESTS)?;
    let result = operation(&app, &node, product, session, Operation::Inspect).await?;
    native_owner(&app, &headers)?;
    Ok(Json(result))
}
async fn preview(
    State(app): State<App>,
    Extension(session): Extension<VaultSession>,
    headers: axum::http::HeaderMap,
    axum::extract::Path((node, product)): axum::extract::Path<(String, Product)>,
    Json(input): Json<Preview>,
) -> Result<Json<Value>, Code> {
    let token = native_owner(&app, &headers)?;
    let _permit = app
        .install_readers
        .clone()
        .try_acquire_owned()
        .map_err(|_| Code::TOO_MANY_REQUESTS)?;
    let vault = vault_binding(&app, &node, product, session)?;
    let result = operation(
        &app,
        &node,
        product,
        session,
        Operation::Preview {
            revision: input.revision,
            changes: input.changes.clone(),
        },
    )
    .await?;
    let Outcome::Previewed {
        review, snapshot, ..
    } = result
    else {
        return Err(Code::BAD_GATEWAY);
    };
    native_owner(&app, &headers)?;
    let now = Instant::now();
    let mut pending = app.product_reviews.lock().map_err(storage_error)?;
    pending.retain(|_, p| p.expires > now);
    if pending.len() >= 32 {
        return Err(Code::TOO_MANY_REQUESTS);
    }
    let ticket = uuid::Uuid::new_v4();
    pending.insert(
        ticket,
        Pending {
            owner: native_owner_hash(&token),
            node,
            product,
            vault,
            expires: now + Duration::from_secs(300),
            review,
            changes: input.changes,
        },
    );
    Ok(Json(json!({"ticket":ticket,"snapshot":snapshot})))
}
async fn cancel(
    State(app): State<App>,
    headers: axum::http::HeaderMap,
    axum::extract::Path((node, product)): axum::extract::Path<(String, Product)>,
    Json(input): Json<Ticket>,
) -> Result<Json<Value>, Code> {
    let owner = native_owner_hash(&native_owner(&app, &headers)?);
    let mut pending = app.product_reviews.lock().map_err(storage_error)?;
    let p = pending.get(&input.ticket).ok_or(Code::CONFLICT)?;
    if p.owner != owner || p.node != node || p.product != product {
        return Err(Code::CONFLICT);
    }
    pending.remove(&input.ticket);
    Ok(Json(json!({"outcome":"canceled"})))
}
async fn apply(
    State(app): State<App>,
    Extension(session): Extension<VaultSession>,
    headers: axum::http::HeaderMap,
    axum::extract::Path((node, product)): axum::extract::Path<(String, Product)>,
    Json(input): Json<Ticket>,
) -> Result<Json<Value>, Code> {
    let token = native_owner(&app, &headers)?;
    let vault = vault_binding(&app, &node, product, session)?;
    let permit = app
        .install_readers
        .clone()
        .try_acquire_owned()
        .map_err(|_| Code::TOO_MANY_REQUESTS)?;
    let p = {
        let mut pending = app.product_reviews.lock().map_err(storage_error)?;
        pending.retain(|_, p| p.expires > Instant::now());
        let p = pending.get(&input.ticket).ok_or(Code::CONFLICT)?;
        if p.owner != native_owner_hash(&token)
            || p.node != node
            || p.product != product
            || p.vault != vault
        {
            return Err(Code::CONFLICT);
        }
        pending.remove(&input.ticket).ok_or(Code::CONFLICT)?
    };
    crate::product_config_audit::record(
        app.paths.state(),
        input.ticket,
        audit_node(&node),
        product,
        &p.review,
        "browser",
        "requested",
    )
    .map_err(storage_error)?;
    let result = tokio::spawn(async move {
        let _permit = permit;
        let active = owner::setup(app.paths.state())
            .is_ok_and(|mode| session_active(&app, &token, mode))
            && Instant::now() < p.expires;
        let success = if active {
            matches!(
                operation(
                    &app,
                    &node,
                    product,
                    session,
                    Operation::Apply {
                        review: p.review.clone(),
                        changes: p.changes
                    }
                )
                .await,
                Ok(Outcome::Applied { .. })
            )
        } else {
            false
        };
        let outcome = if success { "applied" } else { "unconfirmed" };
        if crate::product_config_audit::record(
            app.paths.state(),
            input.ticket,
            audit_node(&node),
            product,
            &p.review,
            "browser",
            outcome,
        )
        .is_err()
        {
            "unconfirmed"
        } else {
            outcome
        }
    })
    .await
    .map_err(storage_error)?;
    Ok(Json(json!({"outcome":result})))
}
async fn audit(
    State(app): State<App>,
    headers: axum::http::HeaderMap,
) -> Result<Json<Vec<crate::product_config_audit::Entry>>, Code> {
    native_owner(&app, &headers)?;
    crate::product_config_audit::read(app.paths.state())
        .map(Json)
        .map_err(storage_error)
}
pub(super) fn routes() -> Router<super::Server> {
    Router::new()
        .route("/api/product-config/catalog", get(catalog))
        .route("/api/product-config/audit", get(audit))
        .route("/api/product-config/{node}/{product}", get(inspect))
        .route(
            "/api/product-config/{node}/{product}/preview",
            post(preview),
        )
        .route("/api/product-config/{node}/{product}/apply", post(apply))
        .route("/api/product-config/{node}/{product}/cancel", post(cancel))
        .layer(DefaultBodyLimit::max(16 * 1024))
}
