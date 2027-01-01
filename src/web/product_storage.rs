use super::*;
use crate::{
    config_reviews::{LIFETIME, ReviewError},
    config_store::{Intent, Plan, Store},
    node::product_config::{Operation, Outcome},
    product_settings::{Product, Snapshot},
};
use std::time::{Duration, Instant};

pub(super) struct Pending {
    node: String,
    product: Product,
    vault: Option<uuid::Uuid>,
    expires: Instant,
    revision: String,
    intent: Intent,
    plan: Plan,
    host_review: Option<String>,
}

fn review_error(error: ReviewError) -> Code {
    match error {
        ReviewError::Busy => Code::TOO_MANY_REQUESTS,
        ReviewError::Expired => Code::CONFLICT,
        ReviewError::Unavailable => Code::SERVICE_UNAVAILABLE,
    }
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Ticket {
    ticket: uuid::Uuid,
}
fn store(app: &App, node: &str, product: Product) -> Result<Store, Code> {
    Store::new(
        app.paths.state(),
        product,
        if node == "@manager" { "local" } else { node },
    )
    .map_err(|_| Code::CONFLICT)
}
async fn inspect(
    app: &App,
    node: &str,
    product: Product,
    session: VaultSession,
) -> Result<(String, Snapshot, bool), Code> {
    match product_config::operation(app, node, product, session, Operation::Inspect).await? {
        Outcome::Inspected {
            revision,
            snapshot,
            editable,
        } => Ok((revision, snapshot, editable)),
        _ => Err(Code::BAD_GATEWAY),
    }
}
async fn status(
    State(app): State<App>,
    Extension(session): Extension<VaultSession>,
    headers: axum::http::HeaderMap,
    axum::extract::Path((node, product)): axum::extract::Path<(String, Product)>,
) -> Result<Json<crate::config_store::Status>, Code> {
    native_owner(&app, &headers)?;
    let _permit = app
        .install_readers
        .clone()
        .try_acquire_owned()
        .map_err(|_| Code::TOO_MANY_REQUESTS)?;
    let (_, snapshot, _) = inspect(&app, &node, product, session).await?;
    let status = store(&app, &node, product)?
        .status(&snapshot)
        .await
        .map_err(|_| Code::CONFLICT)?;
    native_owner(&app, &headers)?;
    Ok(Json(status))
}
async fn preview(
    State(app): State<App>,
    Extension(session): Extension<VaultSession>,
    headers: axum::http::HeaderMap,
    axum::extract::Path((node, product)): axum::extract::Path<(String, Product)>,
    Json(intent): Json<Intent>,
) -> Result<Json<Value>, Code> {
    let token = native_owner(&app, &headers)?;
    let vault = product_config::vault_binding(&app, &node, product, session)?;
    let _permit = app
        .install_readers
        .clone()
        .try_acquire_owned()
        .map_err(|_| Code::TOO_MANY_REQUESTS)?;
    let (revision, snapshot, editable) = inspect(&app, &node, product, session).await?;
    let plan = tokio::time::timeout(
        Duration::from_secs(30),
        store(&app, &node, product)?.preview(&snapshot, &intent),
    )
    .await
    .map_err(|_| Code::GATEWAY_TIMEOUT)?
    .map_err(|_| Code::CONFLICT)?;
    let host_review = if plan.changes.is_empty() {
        None
    } else {
        if !editable {
            return Err(Code::FORBIDDEN);
        }
        match product_config::operation(
            &app,
            &node,
            product,
            session,
            Operation::Preview {
                revision: revision.clone(),
                changes: plan.changes.clone(),
            },
        )
        .await?
        {
            Outcome::Previewed { review, .. } => Some(review),
            _ => return Err(Code::BAD_GATEWAY),
        }
    };
    native_owner(&app, &headers)?;
    let owner = native_owner_hash(&token);
    let public = plan.browser_review();
    let ticket = app
        .storage_reviews
        .issue(
            owner.clone(),
            Pending {
                node,
                product,
                vault,
                expires: Instant::now() + LIFETIME,
                revision,
                intent,
                plan,
                host_review,
            },
        )
        .map_err(review_error)?;
    // Logout or Vault closure may race an expensive connection check.
    if native_owner(&app, &headers).is_err()
        || vault.is_some_and(|id| !app.vault.session_active(id))
    {
        let _ = app.storage_reviews.take(&owner, ticket);
        return Err(Code::UNAUTHORIZED);
    }
    Ok(Json(json!({"plan":public,"ticket":ticket})))
}
async fn cancel(
    State(app): State<App>,
    headers: axum::http::HeaderMap,
    axum::extract::Path((node, product)): axum::extract::Path<(String, Product)>,
    Json(input): Json<Ticket>,
) -> Result<Json<Value>, Code> {
    let owner = native_owner_hash(&native_owner(&app, &headers)?);
    app.storage_reviews
        .take_if(&owner, input.ticket, |p| {
            p.node == node && p.product == product
        })
        .map_err(review_error)?;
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
    let vault = product_config::vault_binding(&app, &node, product, session)?;
    let permit = app
        .install_readers
        .clone()
        .try_acquire_owned()
        .map_err(|_| Code::TOO_MANY_REQUESTS)?;
    let p = app
        .storage_reviews
        .take_if(&native_owner_hash(&token), input.ticket, |p| {
            p.node == node && p.product == product && p.vault == vault
        })
        .map_err(review_error)?;
    crate::product_config_audit::record(
        app.paths.state(),
        input.ticket,
        product_config::audit_node(&node),
        product,
        &p.plan.confirmation,
        "browser",
        "requested",
    )
    .map_err(storage_error)?;
    let result = tokio::spawn(async move {
        let _permit = permit;
        let audit_revision = p.plan.confirmation.clone();
        let result = async {
            ensure!(owner::setup(app.paths.state()).is_ok_and(|mode| session_active(&app, &token, mode)) && Instant::now() < p.expires && p.vault.is_none_or(|id| app.vault.session_active(id)), "session ended");
            let (revision, snapshot, _) = inspect(&app, &node, product, session).await.map_err(|_| anyhow::anyhow!("inspect failed"))?;
            ensure!(revision == p.revision, "settings changed");
            let store = store(&app, &node, product).map_err(|_| anyhow::anyhow!("storage unavailable"))?;
            let committed = tokio::time::timeout(Duration::from_secs(30), store.commit(&snapshot, &p.intent, &p.plan.confirmation)).await??;
            ensure!(committed == p.plan, "storage review changed");
            let expected_revision = if let Some(review) = p.host_review {
                ensure!(owner::setup(app.paths.state()).is_ok_and(|mode| session_active(&app, &token, mode)) && Instant::now() < p.expires && p.vault.is_none_or(|id| app.vault.session_active(id)), "session ended after storage commit");
                match product_config::operation(&app, &node, product, session, Operation::Apply { review, changes: p.plan.changes }).await {
                    Ok(Outcome::Applied { revision, .. }) => revision,
                    _ => anyhow::bail!("host update unconfirmed"),
                }
            } else { revision };
            let (observed_revision, next, _) = inspect(&app, &node, product, session).await.map_err(|_| anyhow::anyhow!("settings readback failed"))?;
            ensure!(observed_revision == expected_revision, "settings changed after storage commit");
            Ok::<_, anyhow::Error>(store.status(&next).await?)
        }.await;
        let outcome = if result.is_ok() { "applied" } else { "unconfirmed" };
        let recorded = crate::product_config_audit::record(app.paths.state(), input.ticket, product_config::audit_node(&node), product, &audit_revision, "browser", outcome).is_ok();
        match (result, recorded) { (Ok(status), true) => json!({"outcome":"applied", "status":status}), _ => json!({"outcome":"unconfirmed", "message":"Storage or host settings may have changed. Inspect both copies and review again before retrying."}) }
    }).await.map_err(storage_error)?;
    Ok(Json(result))
}
pub(super) fn routes() -> Router<super::Server> {
    Router::new()
        .route("/api/product-config/{node}/{product}/storage", get(status))
        .route(
            "/api/product-config/{node}/{product}/storage/preview",
            post(preview),
        )
        .route(
            "/api/product-config/{node}/{product}/storage/apply",
            post(apply),
        )
        .route(
            "/api/product-config/{node}/{product}/storage/cancel",
            post(cancel),
        )
        .layer(DefaultBodyLimit::max(128 * 1024))
}
