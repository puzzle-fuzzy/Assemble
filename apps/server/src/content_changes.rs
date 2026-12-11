//! 成功写请求返回前发布失效通知；鉴权和事务仍由业务处理器负责。
use crate::{auth, http::Shared};
use assemble_protocol::content::ContentResource;
use axum::{
    extract::{Request, State},
    http::Method,
    middleware::Next,
    response::Response,
};
use axum_extra::extract::CookieJar;

pub fn resource(method: &Method, path: &str) -> Option<ContentResource> {
    if matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS) {
        return None;
    }
    let under = |prefix: &str| {
        path == prefix
            || path
                .strip_prefix(prefix)
                .is_some_and(|tail| tail.starts_with('/'))
    };
    if path.ends_with("/heartbeat") || path.contains("/chunks/") || path.ends_with("/preview") {
        return None;
    }
    if under("/v1/memos") {
        return Some(ContentResource::Memos);
    }
    if under("/v1/shared-text") {
        return Some(ContentResource::SharedText);
    }
    if under("/v1/drive") {
        return Some(ContentResource::Drive);
    }
    if under("/v1/life") {
        return Some(ContentResource::Life);
    }
    if under("/v1/media") || under("/v1/admin/media") {
        return Some(
            if path.ends_with("/imports") || path.ends_with("/gallery/sync") {
                ContentResource::MediaJobs
            } else {
                ContentResource::Media
            },
        );
    }
    if under("/v1/admin/notifications") || under("/v1/system-notifications") {
        return Some(ContentResource::SystemNotifications);
    }
    if under("/v1/admin/sites") {
        return Some(ContentResource::Sites);
    }
    if under("/v1/admin") {
        return Some(ContentResource::Admin);
    }
    if path == "/web/logout" || path == "/web/login" || path == "/v1/auth/logout" {
        return Some(ContentResource::Session);
    }
    None
}

pub async fn observe(State(state): State<Shared>, request: Request, next: Next) -> Response {
    let resource = resource(request.method(), request.uri().path());
    let Some(resource) = resource else {
        return next.run(request).await;
    };
    let account = if matches!(
        resource,
        ContentResource::Memos
            | ContentResource::Drive
            | ContentResource::Life
            | ContentResource::SharedText
    ) {
        auth::identity(&state.pool, request.headers())
            .await
            .ok()
            .map(|identity| identity.account_id)
    } else if let Some(session) =
        auth::web_session(&state.pool, &CookieJar::from_headers(request.headers())).await
    {
        Some(session.account_id)
    } else {
        auth::identity(&state.pool, request.headers())
            .await
            .ok()
            .map(|identity| identity.account_id)
    };
    let response = next.run(request).await;
    if response.status().is_success()
        || (resource == ContentResource::Session && response.status().is_redirection())
    {
        if resource == ContentResource::Media {
            state.hub.media_changed();
        } else if resource == ContentResource::SystemNotifications {
            state.hub.system_notifications_changed();
        } else if let Some(account) = account {
            state.hub.content_changed(&account, resource);
        }
        state.hub.admin_changed();
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_mutations_in_named_business_routes_invalidate_data() {
        assert_eq!(
            resource(&Method::PUT, "/v1/memos/m1"),
            Some(ContentResource::Memos)
        );
        assert_eq!(
            resource(&Method::POST, "/v1/drive/uploads/u1/complete"),
            Some(ContentResource::Drive)
        );
        assert_eq!(resource(&Method::GET, "/v1/memos"), None);
        assert_eq!(resource(&Method::PUT, "/v1/memos-other/m1"), None);
        assert_eq!(resource(&Method::POST, "/v1/drive/trash/preview"), None);
        assert_eq!(
            resource(&Method::POST, "/v1/life/reviews/r1/heartbeat"),
            None
        );
        assert_eq!(
            resource(&Method::PUT, "/v1/drive/uploads/u1/chunks/0"),
            None
        );
    }
}
