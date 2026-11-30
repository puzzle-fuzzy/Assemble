-- 版本文件先落盘，数据库事务才登记可访问的版本或切换正式指针。
CREATE TABLE static_sites (
    id TEXT PRIMARY KEY,
    slug TEXT NOT NULL UNIQUE,
    revision INTEGER NOT NULL DEFAULT 1 CHECK(revision > 0),
    live_version_id TEXT,
    created_at INTEGER NOT NULL,
    FOREIGN KEY (id,live_version_id) REFERENCES static_site_versions(site_id,id)
) STRICT;

CREATE TABLE static_site_versions (
    id TEXT PRIMARY KEY,
    site_id TEXT NOT NULL REFERENCES static_sites(id),
    preview_key TEXT NOT NULL UNIQUE,
    created_at INTEGER NOT NULL,
    size INTEGER NOT NULL CHECK(size > 0),
    file_count INTEGER NOT NULL CHECK(file_count > 0),
    spa INTEGER NOT NULL CHECK(spa IN (0,1)),
    inspection TEXT NOT NULL DEFAULT '{}' CHECK(json_valid(inspection)),
    first_published_at INTEGER,
    UNIQUE (site_id,id)
) STRICT;

CREATE INDEX static_site_versions_timeline ON static_site_versions(site_id,created_at DESC,id);
