//! 游标只让服务端续读同一账户、同一查询与同一修订，不承担授权。

use std::sync::OnceLock;

use assemble_protocol::agenda::{Query, Revision, SortKey, UnresolvedQuery};
use assemble_protocol::error::codes;
use axum::http::StatusCode;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

use crate::error::ApiError;

const DOMAIN: &[u8] = b"assemble-agenda-cursor-v1\0";
const MAX_CURSOR_BYTES: usize = 4096;

/// 密钥只在进程内。重启后旧游标明确失效，不回退无签名分页。
#[derive(Default)]
pub struct CursorKey(OnceLock<Result<[u8; 32], getrandom::Error>>);

impl std::fmt::Debug for CursorKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("CursorKey").finish_non_exhaustive()
    }
}

impl CursorKey {
    pub(super) fn ready(&self) -> Result<&[u8; 32], ApiError> {
        self.0
            .get_or_init(|| {
                let mut key = [0; 32];
                getrandom::fill(&mut key)?;
                Ok(key)
            })
            .as_ref()
            .map_err(|_| {
                ApiError::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    codes::UNAVAILABLE,
                    "agenda cursors are unavailable",
                )
            })
    }

    pub(super) fn encode(
        &self,
        account: &str,
        query: BoundQuery,
        revision: Revision,
        last: SortKey,
    ) -> Result<String, ApiError> {
        let payload = serde_json::to_vec(&Cursor {
            version: 1,
            account: account.into(),
            query,
            revision,
            last,
        })
        .map_err(|_| ApiError::internal("the agenda cursor could not be encoded"))?;
        let mut mac = self.mac()?;
        mac.update(&payload);
        Ok(format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(payload),
            URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())
        ))
    }

    pub(super) fn decode(
        &self,
        spelling: &str,
        account: &str,
        query: &BoundQuery,
        revision: Revision,
    ) -> Result<SortKey, ApiError> {
        if spelling.len() > MAX_CURSOR_BYTES {
            return Err(invalid());
        }
        let (payload, signature) = spelling.split_once('.').ok_or_else(invalid)?;
        let bytes = URL_SAFE_NO_PAD.decode(payload).map_err(|_| invalid())?;
        let signature = URL_SAFE_NO_PAD.decode(signature).map_err(|_| invalid())?;
        let mut mac = self.mac()?;
        mac.update(&bytes);
        mac.verify_slice(&signature).map_err(|_| invalid())?;
        let cursor: Cursor = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        if cursor.version != 1 || cursor.account != account || &cursor.query != query {
            return Err(invalid());
        }
        if cursor.revision != revision {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                codes::QUERY_STALE,
                "the planner changed; start the query again",
            ));
        }
        Ok(cursor.last)
    }

    fn mac(&self) -> Result<Hmac<Sha256>, ApiError> {
        let mut mac = Hmac::<Sha256>::new_from_slice(self.ready()?)
            .map_err(|_| ApiError::internal("the agenda cursor key is invalid"))?;
        mac.update(DOMAIN);
        Ok(mac)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "query", content = "input", rename_all = "camelCase")]
pub(super) enum BoundQuery {
    Window(Query),
    Unhandled(UnresolvedQuery),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    version: u8,
    account: String,
    query: BoundQuery,
    revision: Revision,
    last: SortKey,
}

pub(super) fn invalid() -> ApiError {
    ApiError::new(
        StatusCode::BAD_REQUEST,
        codes::INVALID_CURSOR,
        "the agenda cursor is invalid; start the query again",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use assemble_protocol::agenda::EntryKind;
    use assemble_protocol::primitives::Timestamp;

    fn fixed(value: u8) -> CursorKey {
        let key = CursorKey::default();
        key.0.set(Ok([value; 32])).unwrap();
        key
    }

    #[test]
    fn the_signature_binds_scope_query_revision_key_and_process_secret() {
        let from = Timestamp::from_millis(1_795_996_800_000).unwrap();
        let query = Query::new(
            from,
            Timestamp::from_millis(from.as_millis() + 86_400_000).unwrap(),
        );
        let binding = BoundQuery::Window(query.clone());
        let revision = Revision::new(7).unwrap();
        let last = SortKey {
            at: from,
            kind: EntryKind::Schedule,
            id: "s-one".into(),
        };
        let key = fixed(90);
        let token = key
            .encode("owner", binding.clone(), revision, last.clone())
            .unwrap();
        assert_eq!(
            key.decode(&token, "owner", &binding, revision).unwrap(),
            last
        );
        assert_eq!(
            key.decode(&token, "stranger", &binding, revision)
                .unwrap_err()
                .code,
            codes::INVALID_CURSOR
        );
        let mut changed = query;
        changed.page_size = 1;
        assert_eq!(
            key.decode(&token, "owner", &BoundQuery::Window(changed), revision)
                .unwrap_err()
                .code,
            codes::INVALID_CURSOR
        );
        assert_eq!(
            key.decode(&token, "owner", &binding, Revision::new(8).unwrap())
                .unwrap_err()
                .code,
            codes::QUERY_STALE
        );
        assert_eq!(
            fixed(91)
                .decode(&token, "owner", &binding, revision)
                .unwrap_err()
                .code,
            codes::INVALID_CURSOR
        );
        let mut tampered = token.into_bytes();
        tampered[2] = if tampered[2] == b'A' { b'B' } else { b'A' };
        assert_eq!(
            key.decode(
                std::str::from_utf8(&tampered).unwrap(),
                "owner",
                &binding,
                revision
            )
            .unwrap_err()
            .code,
            codes::INVALID_CURSOR
        );
        assert_eq!(
            key.decode(&"A".repeat(4097), "owner", &binding, revision)
                .unwrap_err()
                .code,
            codes::INVALID_CURSOR
        );
        assert_eq!(format!("{key:?}"), "CursorKey { .. }");
    }

    #[test]
    fn random_source_failure_is_sticky_and_never_uses_a_weak_key() {
        let key = CursorKey::default();
        key.0.set(Err(getrandom::Error::UNSUPPORTED)).unwrap();
        for _ in 0..2 {
            let error = key.ready().unwrap_err();
            assert_eq!(error.status, StatusCode::SERVICE_UNAVAILABLE);
            assert_eq!(error.code, codes::UNAVAILABLE);
            assert_eq!(error.message, "agenda cursors are unavailable");
        }
        assert_eq!(format!("{key:?}"), "CursorKey { .. }");
    }
}
