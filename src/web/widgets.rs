//! Optional, owner-local widget adapter. The browser cannot select a socket,
//! URL, command, HTTP method or credential. See docs/widgets.md.
use super::{App, Code, State};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    os::unix::fs::{FileTypeExt, MetadataExt},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
    sync::Semaphore,
};

const MAX_RESPONSE: u64 = 3 * 1024 * 1024;
static CAPACITY: Semaphore = Semaphore::const_new(12);

#[derive(Deserialize, Serialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
pub(super) enum Query {
    Manifest,
    Read {
        source: String,
        binding: String,
    },
    Frame {
        source: String,
        binding: String,
    },
    Recent {
        source: String,
        binding: String,
    },
    Search {
        source: String,
        binding: String,
        text: String,
    },
    Inspect {
        source: String,
        binding: String,
        run: String,
    },
    Send {
        source: String,
        binding: String,
        revision: u64,
        conversation: Option<uuid::Uuid>,
        text: String,
    },
}

pub(super) async fn exchange(
    State(app): State<App>,
    headers: axum::http::HeaderMap,
    Json(query): Json<Query>,
) -> Result<Json<Value>, Code> {
    super::native_owner(&app, &headers)?;
    let _permit = CAPACITY
        .try_acquire()
        .map_err(|_| Code::TOO_MANY_REQUESTS)?;
    let root = app.paths.state();
    crate::owner::private_root(root).map_err(|_| Code::FORBIDDEN)?;
    let path = root.join("widgets.sock");
    let meta = path
        .symlink_metadata()
        .map_err(|_| Code::SERVICE_UNAVAILABLE)?;
    if !meta.file_type().is_socket()
        || meta.uid() != crate::policy_edit::owner_uid()
        || meta.mode() & 0o077 != 0
    {
        return Err(Code::FORBIDDEN);
    }
    let request = serde_json::to_vec(&query).map_err(|_| Code::BAD_REQUEST)?;
    let reply = tokio::time::timeout(Duration::from_secs(10), async {
        let mut stream = UnixStream::connect(path).await?;
        stream.write_all(&request).await?;
        stream.shutdown().await?;
        let mut bytes = Vec::new();
        stream
            .take(MAX_RESPONSE + 1)
            .read_to_end(&mut bytes)
            .await?;
        Ok::<_, std::io::Error>(bytes)
    })
    .await
    .map_err(|_| Code::GATEWAY_TIMEOUT)?
    .map_err(|_| Code::BAD_GATEWAY)?;
    if reply.len() as u64 > MAX_RESPONSE {
        return Err(Code::BAD_GATEWAY);
    }
    let data: Value = serde_json::from_slice(&reply).map_err(|_| Code::BAD_GATEWAY)?;
    if data["version"] != 1 {
        return Err(Code::BAD_GATEWAY);
    }
    super::native_owner(&app, &headers)?;
    Ok(Json(data))
}
