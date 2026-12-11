//! 变更通知只说明哪类资料失效，不携带私人正文、路径、凭据或可被覆盖的名单。
use serde::{Deserialize, Serialize};

pub const CHANGES_PATH: &str = "/v1/changes";
pub const CONTENT_EVENTS_HEADER: &str = "x-assemble-content-events";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ContentResource {
    Drive,
    Memos,
    Media,
    MediaJobs,
    SharedText,
    Planner,
    Life,
    SystemNotifications,
    Sites,
    Admin,
    Devices,
    Session,
}

impl ContentResource {
    pub const ALL: [Self; 12] = [
        Self::Drive,
        Self::Memos,
        Self::Media,
        Self::MediaJobs,
        Self::SharedText,
        Self::Planner,
        Self::Life,
        Self::SystemNotifications,
        Self::Sites,
        Self::Admin,
        Self::Devices,
        Self::Session,
    ];
}
