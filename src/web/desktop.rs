//! Native windows use the same revocable owner sessions as browser tabs.
//! Only the loopback desktop transport keeps the proof in an HttpOnly cookie.
use super::{App, Code, Response, owner};
use crate::desktop_session::{self, DesktopRequest};
use axum::http::{HeaderMap, HeaderValue, header::SET_COOKIE};

pub(super) fn request<'a>(
    app: &App,
    headers: &'a HeaderMap,
    method: &str,
) -> Result<Option<DesktopRequest<'a>>, Code> {
    if !headers.contains_key("x-soulsteads-desktop") {
        return Ok(None);
    }
    if !app.direct_console {
        return Err(Code::FORBIDDEN);
    }
    desktop_session::for_request(
        "manager",
        app.local_port,
        method,
        headers.iter().map(|(k, v)| (k.as_str(), v.as_bytes())),
    )
    .map(Some)
    .ok_or(Code::FORBIDDEN)
}

pub(super) fn credential(
    headers: &HeaderMap,
    desktop: Option<&DesktopRequest<'_>>,
) -> Option<owner::Session> {
    let authorization = headers.get("authorization")?.to_str().ok()?;
    let (transport, token) = match desktop {
        Some(request) => (
            owner::Transport::Desktop,
            request.bound(authorization.strip_prefix("DesktopSession ")?)?,
        ),
        None => (
            owner::Transport::Browser,
            authorization.strip_prefix("Bearer ").filter(|token| {
                token.starts_with(owner::SESSION_PREFIX)
                    && token.len() == owner::SESSION_PREFIX.len() + 64
            })?,
        ),
    };
    Some(owner::Session {
        token: token.to_owned(),
        transport,
    })
}

pub(super) fn with_cookie(mut response: Response, cookie: String) -> Result<Response, Code> {
    let mut value = HeaderValue::from_str(&cookie).map_err(|_| Code::INTERNAL_SERVER_ERROR)?;
    value.set_sensitive(true);
    response.headers_mut().insert(SET_COOKIE, value);
    Ok(response)
}
