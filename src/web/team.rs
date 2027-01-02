//! Team sessions can enter only this API. They never become owner or Vault sessions.
use super::{App, Code, native_owner, owner};
use crate::identity::factors::{Manage, Verify};
use crate::identity::products::{Authorization, Exchange, TokenRequest};
use crate::{
    identity::{Binding, Change, Principal, Role, Service},
    journal::Intent,
    node::{self, Action, Outcome},
};
use axum::{
    Json, Router,
    extract::State,
    http::HeaderMap,
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;
use uuid::Uuid;

async fn page(State(app): State<App>) -> Html<String> {
    let google = if app.team.as_ref().is_some_and(Service::google_enabled) {
        r#"<p class="signin-help"><a id="google" href="/auth/google/start">Sign in with Google</a></p>"#
    } else {
        ""
    };
    let passkeys = if app.factors.supported() { "yes" } else { "no" };
    Html(
        include_str!("../../web/team.html")
            .replace("<!-- google -->", google)
            .replace("PASSKEY_SUPPORT", passkeys),
    )
}

pub(super) fn routes() -> Router<super::Server> {
    Router::new()
        .route("/team", get(page))
        .route(
            "/team.js",
            get(|| async {
                (
                    [("content-type", "text/javascript; charset=utf-8")],
                    include_str!("../../web/team.js"),
                )
            }),
        )
        .route("/auth/google/start", get(google_start))
        .route(crate::identity::google::CALLBACK, get(google_callback))
        .route("/api/identity/workload", post(workload))
        .route("/api/identity/token", post(exchange))
        .route("/api/identity/introspect", post(introspect))
        .route("/api/identity/revoke", post(revoke))
        .route("/api/team/login", post(login))
        .route(
            "/api/team/verify",
            post(verify).layer(axum::extract::DefaultBodyLimit::max(32 * 1024)),
        )
        .route(
            "/api/team",
            post(request).layer(axum::extract::DefaultBodyLimit::max(32 * 1024)),
        )
        .route("/api/team-access", get(access).post(change))
}

fn service(app: &App) -> Result<&Service, Code> {
    if !matches!(owner::setup(app.paths.state()), Ok(owner::Setup::Account)) {
        return Err(Code::SERVICE_UNAVAILABLE);
    }
    app.team.as_ref().ok_or(Code::NOT_FOUND)
}

fn admin<'a>(app: &'a App, headers: &HeaderMap) -> Result<&'a Service, Code> {
    let token = native_owner(app, headers)?;
    if !super::session_active(app, &token, owner::Setup::Account) {
        return Err(Code::UNAUTHORIZED);
    }
    service(app)
}

async fn access(State(app): State<App>, headers: HeaderMap) -> Result<Json<Value>, Code> {
    let result = admin(&app, &headers)?
        .list(&app.fleet)
        .await
        .map_err(Code::from)?;
    admin(&app, &headers)?;
    Ok(Json(result))
}
async fn change(
    State(app): State<App>,
    headers: HeaderMap,
    Json(change): Json<Change>,
) -> Result<Json<Value>, Code> {
    if matches!(
        change,
        Change::MapGroup { .. }
            | Change::UnmapGroup { .. }
            | Change::RegisterWorkload { .. }
            | Change::RevokeWorkload { .. }
            | Change::SyncGroups
            | Change::SetProductRole { .. }
            | Change::Grant {
                product_role: Some(_),
                ..
            }
    ) {
        super::recent_owner(&app, &headers)?;
    }
    admin(&app, &headers)?
        .change(&app.fleet, change, "manager-owner")
        .await
        .map(Json)
        .map_err(Code::from)
}
// Backchannel endpoints never accept a browser session or a Manager key.
async fn workload(
    State(app): State<App>,
    axum::Form(input): axum::Form<crate::identity::authorization::WorkloadRequest>,
) -> Result<Json<Value>, Code> {
    service(&app)?
        .workload(input)
        .await
        .map(Json)
        .map_err(Code::from)
}
async fn exchange(
    State(app): State<App>,
    axum::Form(input): axum::Form<Exchange>,
) -> Result<Json<Value>, Code> {
    service(&app)?
        .exchange(input)
        .await
        .map(Json)
        .map_err(Code::from)
}
async fn introspect(
    State(app): State<App>,
    axum::Form(input): axum::Form<TokenRequest>,
) -> Result<Json<Value>, Code> {
    service(&app)?
        .resolve(input, false)
        .await
        .map(Json)
        .map_err(Code::from)
}
async fn revoke(
    State(app): State<App>,
    axum::Form(input): axum::Form<TokenRequest>,
) -> Result<Json<Value>, Code> {
    service(&app)?
        .resolve(input, true)
        .await
        .map(Json)
        .map_err(Code::from)
}
const COOKIE: &str = "__Host-soulsteads-manager-team";
fn with_cookie(response: Response, token: &str) -> Result<Response, Code> {
    let age = if token.is_empty() { 0 } else { 3600 };
    super::desktop::with_cookie(
        response,
        format!("{COOKIE}={token}; Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age={age}"),
    )
}
async fn login(
    State(app): State<App>,
    Json(login): Json<super::OwnerLogin>,
) -> Result<Response, Code> {
    let session = service(&app)?
        .login(&app.factors, login.username, login.password)
        .await
        .map_err(Code::from)?;
    login_reply(&app, session)
}

fn login_reply(app: &App, session: Value) -> Result<Response, Code> {
    if app.direct_console || session.get("session").is_none() {
        return Ok(Json(session).into_response());
    }
    with_cookie(
        Json(json!({"ok":true})).into_response(),
        session["session"]
            .as_str()
            .ok_or(Code::INTERNAL_SERVER_ERROR)?,
    )
}
const GOOGLE_FACTOR: &str = "__Host-soulsteads-factor";

async fn verify(
    State(app): State<App>,
    headers: HeaderMap,
    Json(proof): Json<Verify>,
) -> Result<Response, Code> {
    let service = service(&app)?;
    if matches!(proof, Verify::Google) {
        if app.direct_console || !service.google_enabled() {
            return Err(Code::NOT_FOUND);
        }
        let mut ids = headers
            .get_all("cookie")
            .iter()
            .filter_map(|h| h.to_str().ok())
            .flat_map(|s| s.split(';'))
            .filter_map(|v| v.trim().split_once('='))
            .filter_map(|(k, v)| (k == GOOGLE_FACTOR).then_some(v));
        // The team page also checks for a continuation on ordinary visits.
        let Some(value) = ids.next() else {
            return Ok(Json(Value::Null).into_response());
        };
        let id = Uuid::parse_str(value).map_err(|_| Code::UNAUTHORIZED)?;
        if ids.next().is_some() {
            return Err(Code::UNAUTHORIZED);
        }
        let options = app.factors.resume_google(id).map_err(Code::from)?;
        return super::desktop::with_cookie(
            Json(options).into_response(),
            format!("{GOOGLE_FACTOR}=; Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age=0"),
        );
    }
    let result = service
        .verify_factor(&app.factors, proof)
        .await
        .map_err(Code::from)?;
    login_reply(&app, result)
}
fn credential(app: &App, headers: &HeaderMap) -> Result<String, Code> {
    let token = if app.direct_console {
        headers
            .get("authorization")
            .and_then(|h| h.to_str().ok())
            .and_then(|h| h.strip_prefix("Bearer "))
    } else {
        if headers.contains_key("authorization") {
            return Err(Code::UNAUTHORIZED);
        }
        let mut tokens = headers
            .get_all("cookie")
            .iter()
            .filter_map(|h| h.to_str().ok())
            .flat_map(|h| h.split(';'))
            .filter_map(|part| part.trim().split_once('='))
            .filter_map(|(key, value)| (key == COOKIE).then_some(value));
        let first = tokens.next();
        if tokens.next().is_some() {
            return Err(Code::UNAUTHORIZED);
        }
        first
    };
    token
        .filter(|t| {
            t.strip_prefix("team.")
                .is_some_and(crate::transport::valid_revision)
        })
        .map(str::to_owned)
        .ok_or(Code::UNAUTHORIZED)
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Session,
    Factors {
        action: Manage,
    },
    Authorize {
        binding: Uuid,
        request: Authorization,
    },
    Logout,
    Inspect {
        binding: Uuid,
    },
    History {
        binding: Uuid,
    },
    Control {
        binding: Uuid,
        revision: String,
        action: Action,
        ticket: Uuid,
    },
}

async fn request(
    State(app): State<App>,
    headers: HeaderMap,
    Json(input): Json<Request>,
) -> Response {
    let clear = !app.direct_console
        && matches!(
            input,
            Request::Logout
                | Request::Factors {
                    action: Manage::Confirm { .. } | Manage::Remove { .. }
                }
        );
    match handle(app, headers, input).await {
        Ok(reply) if clear => with_cookie(Json(reply).into_response(), "").into_response(),
        Ok(reply) => Json(reply).into_response(),
        Err(code) => code.into_response(),
    }
}

fn grant(principal: &Principal, id: Uuid) -> Result<&Binding, Code> {
    let expected = id.to_string();
    principal
        .bindings
        .iter()
        .find(|g| g.id == expected && g.account == principal.id)
        .ok_or(Code::NOT_FOUND)
}
async fn current(service: &Service, token: &str, id: Uuid, expected: &Binding) -> Result<(), Code> {
    let principal = service.session(token).await.map_err(Code::from)?;
    if grant(&principal, id)? != expected {
        return Err(Code::UNAUTHORIZED);
    }
    Ok(())
}

async fn handle(app: App, headers: HeaderMap, input: Request) -> Result<Value, Code> {
    let service = service(&app)?;
    let token = credential(&app, &headers)?;
    if matches!(input, Request::Logout) {
        service.logout(&token).await.map_err(Code::from)?;
        return Ok(json!({"ok":true}));
    }
    let principal = service.session(&token).await.map_err(Code::from)?;
    if let Request::Factors { action } = input {
        return service
            .manage_factor(&app.factors, &token, action)
            .await
            .map_err(Code::from);
    }
    let id = match &input {
        Request::Session => {
            let assignments = principal
                .bindings
                .iter()
                .map(|g| {
                    json!({"id":g.id,"scope":g.scope,"team":g.team,"role":g.role,
                    "product_role":g.product_role,"from_group":g.directory_rule.is_some(),
                    "role_mfa":g.role_mfa,"origin":service.application_origin(g)})
                })
                .collect::<Vec<_>>();
            return Ok(json!({"username":principal.username,"assignments":assignments}));
        }
        Request::Inspect { binding }
        | Request::History { binding }
        | Request::Control { binding, .. } => *binding,
        Request::Authorize { binding, .. } => *binding,
        Request::Logout | Request::Factors { .. } => unreachable!(),
    };
    let Ok(g) = grant(&principal, id) else {
        service
            .refused(&principal.id, "unassigned_resource")
            .await
            .map_err(Code::from)?;
        return Err(Code::NOT_FOUND);
    };
    if let Request::Authorize { request, .. } = input {
        return service
            .authorize(&token, g, request)
            .await
            .map_err(Code::from);
    }
    // Decide before opening a policy, probing a resource or consulting the journal.
    let permitted = match &input {
        Request::Inspect { .. } => matches!(g.role, Role::Viewer | Role::Auditor | Role::Operator),
        Request::History { .. } => g.role == Role::Auditor,
        Request::Control { action, .. } => {
            g.role == Role::Operator
                && matches!(action, Action::Start | Action::Stop | Action::Restart)
        }
        Request::Session
        | Request::Factors { .. }
        | Request::Logout
        | Request::Authorize { .. } => false,
    };
    if !permitted {
        service
            .refused(&principal.id, "role_denied")
            .await
            .map_err(Code::from)?;
        return Err(Code::FORBIDDEN);
    }
    let target = node::team::select(&app.fleet, &g.scope, false).map_err(|_| Code::NOT_FOUND)?;
    if target.target.policy != g.policy {
        return Err(Code::NOT_FOUND);
    }
    match input {
        Request::History { .. } => {
            let events = app
                .journal
                .lock()
                .map_err(super::storage_error)?
                .team_history(service.audience(), g)
                .map_err(super::storage_error)?;
            Ok(json!({"events":events}))
        }
        Request::Inspect { .. } => {
            let _permit = app
                .readers
                .try_acquire()
                .map_err(|_| Code::TOO_MANY_REQUESTS)?;
            let item = target.inspect().await;
            current(service, &token, id, g).await?;
            target.current().map_err(|_| Code::NOT_FOUND)?;
            let mut result = json!({"kind":item.kind,"presence":item.presence,"listening":item.listening,
                "service":item.service.as_ref().map(|s|&s.state)});
            if g.role == Role::Operator && target.target.control {
                result["actions"] = json!(
                    item.actions
                        .iter()
                        .filter(|a| **a != Action::Check)
                        .collect::<Vec<_>>()
                );
                result["revision"] = json!(item.revision);
            }
            Ok(result)
        }
        Request::Control {
            action,
            revision,
            ticket,
            ..
        } => {
            if !target.target.control || !crate::transport::valid_revision(&revision) {
                return Err(Code::FORBIDDEN);
            }
            let (node, resource) = g.scope.split_once('/').ok_or(Code::NOT_FOUND)?;
            let intent = Intent {
                node: node.into(),
                id: resource.into(),
                action,
                revision,
                ticket,
            };
            if !app
                .journal
                .lock()
                .map_err(super::storage_error)?
                .begin_team(&intent, service.audience(), g)
                .map_err(super::storage_error)?
            {
                return Err(Code::CONFLICT);
            }
            // The journal owns the ticket after admission, even if the client disconnects.
            tokio::spawn(async move {
                let g = grant(&principal, id)?;
                let outcome = dispatch(&app, &token, id, g, &intent).await;
                app.journal
                    .lock()
                    .map_err(super::storage_error)?
                    .finish(ticket, &json!(outcome))
                    .map_err(super::storage_error)?;
                Ok(json!({"ticket":ticket,"outcome":outcome}))
            })
            .await
            .map_err(super::storage_error)?
        }
        _ => unreachable!(),
    }
}

async fn dispatch(app: &App, token: &str, id: Uuid, g: &Binding, intent: &Intent) -> Outcome {
    let Ok(service) = service(app) else {
        return Outcome::Refused;
    };
    let Ok(resource) = node::team::select(&app.fleet, &g.scope, true) else {
        return Outcome::Refused;
    };
    if resource.target.policy != g.policy || g.role != Role::Operator {
        return Outcome::Refused;
    }
    let item = resource.inspect().await;
    if !matches!(
        tokio::time::timeout(Duration::from_secs(8), current(service, token, id, g)).await,
        Ok(Ok(()))
    ) {
        return Outcome::Refused;
    }
    resource
        .control(&item, intent.action, &intent.revision)
        .await
}

const GOOGLE_FLOW: &str = "__Host-soulsteads-google";

async fn google_start(State(app): State<App>, uri: axum::http::Uri) -> Result<Response, Code> {
    let service = service(&app)?;
    if !service.google_enabled() || app.direct_console {
        return Err(Code::NOT_FOUND);
    }
    let (id, url) = service
        .start_google(&app.origin, uri.query())
        .map_err(Code::from)?;
    super::desktop::with_cookie(
        axum::response::Redirect::to(&url).into_response(),
        format!("{GOOGLE_FLOW}={id}; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age=300"),
    )
}

async fn google_callback(
    State(app): State<App>,
    headers: HeaderMap,
    uri: axum::http::Uri,
) -> Result<Response, Code> {
    let service = service(&app)?;
    if !service.google_enabled() || app.direct_console {
        return Err(Code::NOT_FOUND);
    }
    let mut ids = headers
        .get_all("cookie")
        .iter()
        .filter_map(|h| h.to_str().ok())
        .flat_map(|s| s.split(';'))
        .filter_map(|p| p.trim().split_once('='))
        .filter_map(|(k, v)| (k == GOOGLE_FLOW).then_some(v));
    let id = ids
        .next()
        .filter(|id| crate::transport::valid_revision(id))
        .ok_or(Code::UNAUTHORIZED)?;
    if ids.next().is_some() {
        return Err(Code::UNAUTHORIZED);
    }
    let (destination, token) = match service
        .finish_google(&app.factors, &app.origin, id, uri.query().unwrap_or(""))
        .await
    {
        Ok(value) => value,
        Err(e) => return Ok((
            Code::from(e),
            "Google sign-in could not be completed. Check your team assignment and return to /team.",
        ).into_response()),
    };
    let redirect = axum::response::Redirect::to(&destination).into_response();
    let mut response = if let Some(id) = token["challenge"].as_str() {
        let mut res = with_cookie(redirect, "")?;
        let mut cookie = axum::http::HeaderValue::from_str(&format!(
            "{GOOGLE_FACTOR}={id}; Path=/; Secure; HttpOnly; SameSite=Strict; Max-Age=120"
        ))
        .map_err(|_| Code::INTERNAL_SERVER_ERROR)?;
        cookie.set_sensitive(true);
        res.headers_mut().append("set-cookie", cookie);
        res
    } else {
        with_cookie(
            redirect,
            token["session"]
                .as_str()
                .ok_or(Code::INTERNAL_SERVER_ERROR)?,
        )?
    };
    response.headers_mut().append(
        "set-cookie",
        axum::http::HeaderValue::from_static(
            "__Host-soulsteads-google=; Path=/; Secure; HttpOnly; SameSite=Lax; Max-Age=0",
        ),
    );
    Ok(response)
}
