//! 服务端配置：环境变量和受保护密钥文件引用。
//!
//! 没有配置文件。数据目录与对外地址必须显式给出——猜错任何一个的后果
//! （数据写到别处、Cookie 发错域）都比启动失败更糟。

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use assemble_protocol::origin::ServerOrigin;
use assemble_store::secret::SecretString;

/// 数据目录必须显式指定。
pub const DATA_DIR: &str = "ASSEMBLE_DATA_DIR";
/// 浏览器访问服务端用的地址。决定 Cookie 的属性、Origin 校验和授权跳转。
pub const PUBLIC_ORIGIN: &str = "ASSEMBLE_PUBLIC_ORIGIN";
/// 监听地址。默认只监听本机，由反向代理转发进来。
pub const ADDR: &str = "ASSEMBLE_ADDR";
/// 旧部署变量名，兼容忽略；不再按账户限制容量。
pub const DRIVE_QUOTA_BYTES: &str = "ASSEMBLE_DRIVE_QUOTA_BYTES";
/// 旧部署变量名，兼容忽略；全站容量来自真实磁盘。
pub const STORAGE_BUDGET_BYTES: &str = "ASSEMBLE_STORAGE_BUDGET_BYTES";
pub const STORAGE_WARN_PERCENT: &str = "ASSEMBLE_STORAGE_WARN_PERCENT";
/// 反向代理写进来源地址的那个请求头（例如 `X-Real-IP`）。配置之后，按来源设的限额才生效。
pub const CLIENT_IP_HEADER: &str = "ASSEMBLE_CLIENT_IP_HEADER";
/// 未送达的发送保留多少小时。
pub const SEND_TTL_HOURS: &str = "ASSEMBLE_SEND_TTL_HOURS";
/// 发送记录保留多少天。
pub const SEND_HISTORY_DAYS: &str = "ASSEMBLE_SEND_HISTORY_DAYS";
/// 网页登录状态保留多少小时。
pub const WEB_SESSION_HOURS: &str = "ASSEMBLE_WEB_SESSION_HOURS";
/// 只为已经验证的指定邮箱授予管理权限；不影响公开注册。
pub const SUPER_ADMIN_EMAIL: &str = "ASSEMBLE_SUPER_ADMIN_EMAIL";
/// 与服务端同源发布的管理端构建目录，不包含任何账户数据。
pub const ADMIN_ASSETS_DIR: &str = "ASSEMBLE_ADMIN_ASSETS_DIR";
pub const MEDIA_WEB_ASSETS_DIR: &str = "ASSEMBLE_MEDIA_WEB_ASSETS_DIR";
pub const RELEASES_WEB_ASSETS_DIR: &str = "ASSEMBLE_RELEASES_WEB_ASSETS_DIR";
pub const QUICK_WEB_ASSETS_DIR: &str = "ASSEMBLE_QUICK_WEB_ASSETS_DIR";
pub const QUICK_STUN_URLS: &str = "ASSEMBLE_QUICK_STUN_URLS";
const SITES_ORIGIN: &str = "ASSEMBLE_SITES_ORIGIN";
const SITES_ADDR: &str = "ASSEMBLE_SITES_ADDR";
const SITES_OPERATOR: &str = "ASSEMBLE_SITES_OPERATOR_DEVICE";
pub const DEFAULT_ADDR: &str = "127.0.0.1:8787";
pub const DEFAULT_DRIVE_QUOTA_BYTES: u64 = 0;
pub const DEFAULT_STORAGE_BUDGET_BYTES: u64 = 0;
pub const DEFAULT_SEND_TTL: Duration = Duration::from_hours(24);
pub const DEFAULT_SEND_HISTORY: Duration = Duration::from_hours(24 * 30);
pub const DEFAULT_WEB_SESSION_TTL: Duration = Duration::from_hours(12);

/// 小时数的上限：一年。填错单位（比如把秒数当小时填）时不至于把东西留一辈子。
const MAX_HOURS: u64 = 365 * 24;
/// 天数的上限：十年。
const MAX_DAYS: u64 = 3650;

#[derive(Debug, Clone)]
pub struct Config {
    pub addr: SocketAddr,
    pub data_dir: PathBuf,
    pub public_origin: ServerOrigin,
    pub sites: Option<crate::sites::Config>,
    pub drive_quota_bytes: u64,
    pub storage_budget_bytes: u64,
    pub storage_warn_percent: u8,
    #[cfg(test)]
    pub(crate) disk_available_for_test: Option<u64>,
    pub send_ttl: Duration,
    pub send_history: Duration,
    pub web_session_ttl: Duration,
    pub smtp: Option<crate::mail::SmtpConfig>,
    pub github: Option<crate::github::GithubConfig>,
    pub super_admin_email: Option<String>,
    pub admin_assets_dir: PathBuf,
    pub media: crate::media::MediaConfig,
    pub dht: crate::dht::config::Config,
    pub media_web_assets_dir: PathBuf,
    pub releases_web_assets_dir: PathBuf,
    pub quick_web_assets_dir: PathBuf,
    pub downloads_web_assets_dir: PathBuf,
    pub quick_stun_urls: Vec<String>,
    /// 只有说明了"哪个请求头可信"，服务端才按它区分请求的来源；见 [`crate::source`]。
    pub client_ip_header: Option<axum::http::HeaderName>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ConfigError {
    /// 必填的环境变量没有给。
    Missing { variable: &'static str },
    /// 给了，但看不懂或不合理。
    Invalid {
        variable: &'static str,
        reason: String,
    },
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing { variable } => write!(f, "{variable} is required"),
            Self::Invalid { variable, reason } => {
                write!(f, "{variable} is invalid: {reason}")
            }
        }
    }
}

impl std::error::Error for ConfigError {}

/// 密钥可以引用受保护文件；错误不回显值或文件路径。
pub(crate) fn secret(
    get: &impl Fn(&'static str) -> Option<String>,
    variable: &'static str,
    file_variable: &'static str,
) -> Result<Option<SecretString>, ConfigError> {
    match (get(variable), get(file_variable)) {
        (None, None) => Ok(None),
        (Some(_), Some(_)) => Err(ConfigError::Invalid {
            variable,
            reason: "密钥值与文件引用不能同时配置".to_owned(),
        }),
        (value, path) => {
            let value = if let Some(path) = path {
                let invalid = || ConfigError::Invalid {
                    variable: file_variable,
                    reason: "密钥文件不可读、为空或过大".to_owned(),
                };
                let file = std::fs::File::open(path).map_err(|_| invalid())?;
                if !file.metadata().map_err(|_| invalid())?.is_file() {
                    return Err(invalid());
                }
                let mut value = String::new();
                std::io::Read::read_to_string(&mut std::io::Read::take(file, 4097), &mut value)
                    .map_err(|_| invalid())?;
                if value.trim().is_empty() || value.len() > 4096 {
                    return Err(invalid());
                }
                value.trim_end_matches(['\r', '\n']).to_owned()
            } else {
                value.expect("one source exists")
            };
            if value.trim().is_empty() {
                return Err(ConfigError::Missing { variable });
            }
            Ok(Some(SecretString::new(value)))
        }
    }
}

impl Config {
    /// 从进程环境变量读取。
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(|name| {
            std::env::var(name)
                .ok()
                .filter(|value| !value.trim().is_empty())
        })
    }

    /// 从任意来源读取配置。环境变量为空串等同于没设。
    pub fn from_lookup(get: impl Fn(&'static str) -> Option<String>) -> Result<Self, ConfigError> {
        let addr = optional(ADDR, get(ADDR), |value| {
            value
                .parse::<SocketAddr>()
                .map_err(|_| "要写成 地址:端口，例如 127.0.0.1:8787".to_owned())
        })?
        .unwrap_or_else(|| DEFAULT_ADDR.parse().expect("the default address is valid"));
        let data_dir = PathBuf::from(required(&get, DATA_DIR)?);
        let public_origin = optional(PUBLIC_ORIGIN, get(PUBLIC_ORIGIN), |value| {
            ServerOrigin::parse(value).map_err(|_| {
                "必须是 HTTPS 地址（本机开发可以用 http://127.0.0.1:端口），不带路径、查询和用户信息"
                    .to_owned()
            })
        })?
        .ok_or(ConfigError::Missing {
            variable: PUBLIC_ORIGIN,
        })?;
        let sites = site_config(&get, &public_origin)?;
        // 旧部署变量兼容保留，但不再解析为容量政策；准入只看物理磁盘。
        let drive_quota_bytes = 0;
        let storage_budget_bytes = 0;
        let send_ttl =
            optional(SEND_TTL_HOURS, get(SEND_TTL_HOURS), hours)?.unwrap_or(DEFAULT_SEND_TTL);
        let send_history = optional(SEND_HISTORY_DAYS, get(SEND_HISTORY_DAYS), |value| {
            whole(1, MAX_DAYS)(value).map(|days| Duration::from_secs(days * 24 * 60 * 60))
        })?
        .unwrap_or(DEFAULT_SEND_HISTORY);
        let web_session_ttl = optional(WEB_SESSION_HOURS, get(WEB_SESSION_HOURS), hours)?
            .unwrap_or(DEFAULT_WEB_SESSION_TTL);

        Ok(Self {
            addr,
            data_dir,
            public_origin,
            sites,
            drive_quota_bytes,
            storage_budget_bytes,
            #[cfg(test)]
            disk_available_for_test: None,
            storage_warn_percent: optional(
                STORAGE_WARN_PERCENT,
                get(STORAGE_WARN_PERCENT),
                |value| {
                    whole(1, 100)(value).and_then(|number| {
                        u8::try_from(number).map_err(|_| "必须在 1 到 100 之间".to_owned())
                    })
                },
            )?
            .unwrap_or(80),
            send_ttl,
            send_history,
            web_session_ttl,
            smtp: crate::mail::SmtpConfig::from_lookup(&get)?,
            github: crate::github::GithubConfig::from_lookup(&get)?,
            media: crate::media::MediaConfig::from_lookup(&get)?,
            dht: crate::dht::config::Config::from_lookup(&get)?,
            super_admin_email: optional(SUPER_ADMIN_EMAIL, get(SUPER_ADMIN_EMAIL), |value| {
                crate::email_identity::normalize_email(value)
                    .map_err(|_| "必须是合法邮箱".to_owned())
            })?,
            admin_assets_dir: get(ADMIN_ASSETS_DIR)
                .filter(|value| !value.trim().is_empty())
                .map_or_else(|| PathBuf::from("apps/admin/dist"), PathBuf::from),
            media_web_assets_dir: get(MEDIA_WEB_ASSETS_DIR)
                .filter(|value| !value.trim().is_empty())
                .map_or_else(|| PathBuf::from("apps/media-web/dist"), PathBuf::from),
            releases_web_assets_dir: get(RELEASES_WEB_ASSETS_DIR)
                .filter(|value| !value.trim().is_empty())
                .map_or_else(|| PathBuf::from("apps/releases-web/dist"), PathBuf::from),
            downloads_web_assets_dir: get("ASSEMBLE_DOWNLOADS_WEB_ASSETS_DIR")
                .map_or_else(|| PathBuf::from("apps/downloads-web/dist"), PathBuf::from),
            quick_web_assets_dir: get(QUICK_WEB_ASSETS_DIR)
                .filter(|value| !value.trim().is_empty())
                .map_or_else(
                    || PathBuf::from("apps/quick-transfer-web/dist"),
                    PathBuf::from,
                ),
            quick_stun_urls: quick_stun_urls(get(QUICK_STUN_URLS))?,
            client_ip_header: optional(CLIENT_IP_HEADER, get(CLIENT_IP_HEADER), |value| {
                <axum::http::HeaderName as std::str::FromStr>::from_str(value)
                    .map_err(|_| "要是一个请求头的名字，例如 X-Real-IP".to_owned())
            })?,
        })
    }

    /// 本地开发与测试用的配置：只监听回环地址的随机端口，其余取默认值。
    pub fn development(data_dir: impl Into<PathBuf>) -> Self {
        Self {
            addr: "127.0.0.1:0".parse().expect("a loopback address parses"),
            data_dir: data_dir.into(),
            public_origin: ServerOrigin::development(),
            sites: None,
            drive_quota_bytes: DEFAULT_DRIVE_QUOTA_BYTES,
            storage_budget_bytes: DEFAULT_STORAGE_BUDGET_BYTES,
            #[cfg(test)]
            disk_available_for_test: None,
            storage_warn_percent: 80,
            send_ttl: DEFAULT_SEND_TTL,
            send_history: DEFAULT_SEND_HISTORY,
            web_session_ttl: DEFAULT_WEB_SESSION_TTL,
            smtp: None,
            github: None,
            media: crate::media::MediaConfig::default(),
            dht: crate::dht::config::Config::default(),
            super_admin_email: None,
            admin_assets_dir: PathBuf::from("apps/admin/dist"),
            media_web_assets_dir: PathBuf::from("apps/media-web/dist"),
            releases_web_assets_dir: PathBuf::from("apps/releases-web/dist"),
            quick_web_assets_dir: PathBuf::from("apps/quick-transfer-web/dist"),
            downloads_web_assets_dir: PathBuf::from("apps/downloads-web/dist"),
            quick_stun_urls: vec!["stun:stun.cloudflare.com:3478".to_owned()],
            client_ip_header: None,
        }
    }

    /// 把对外地址换成指定的来源。测试里端口要到监听之后才知道。
    #[must_use]
    pub fn with_public_origin(mut self, origin: ServerOrigin) -> Self {
        self.public_origin = origin;
        self
    }
}

fn quick_stun_urls(value: Option<String>) -> Result<Vec<String>, ConfigError> {
    let Some(value) = value else {
        return Ok(vec!["stun:stun.cloudflare.com:3478".to_owned()]);
    };
    if value.trim() == "off" {
        return Ok(Vec::new());
    }
    let urls: Vec<_> = value.split(',').map(str::trim).map(str::to_owned).collect();
    if urls.is_empty()
        || urls.len() > 4
        || urls.iter().any(|url| {
            !(url.starts_with("stun:") || url.starts_with("stuns:"))
                || url.len() > 256
                || url.contains(['@', '/', '?', '#'])
                || url.bytes().any(|byte| !byte.is_ascii_graphic())
                || url.split_once(':').is_none_or(|(_, host)| host.is_empty())
        })
    {
        return Err(ConfigError::Invalid {
            variable: QUICK_STUN_URLS,
            reason: "仅接受至多四个不含凭据的 STUN 地址，或 off".to_owned(),
        });
    }
    Ok(urls)
}

fn site_config(
    get: &impl Fn(&'static str) -> Option<String>,
    public_origin: &ServerOrigin,
) -> Result<Option<crate::sites::Config>, ConfigError> {
    let sites_origin = optional(SITES_ORIGIN, get(SITES_ORIGIN), |value| {
        ServerOrigin::parse(value)
            .map_err(|_| "必须是独立的 HTTPS 来源，开发时可用回环 HTTP".to_owned())
    })?;
    let sites_addr = optional(SITES_ADDR, get(SITES_ADDR), |value| {
        value
            .parse::<SocketAddr>()
            .map_err(|_| "必须是监听地址，例如 127.0.0.1:8788".to_owned())
    })?;
    let operator_device = optional(SITES_OPERATOR, get(SITES_OPERATOR), |value| {
        if assemble_protocol::primitives::is_valid_id(value) {
            Ok(value.to_owned())
        } else {
            Err("必须是已登记的设备 ID".to_owned())
        }
    })?;
    if (sites_addr.is_some() || operator_device.is_some()) && sites_origin.is_none() {
        return Err(ConfigError::Missing {
            variable: SITES_ORIGIN,
        });
    }
    let mut sites = sites_origin
        .map(|origin| {
            crate::sites::Config::new(
                sites_addr
                    .unwrap_or_else(|| "127.0.0.1:8788".parse().expect("valid loopback address")),
                origin,
                public_origin,
            )
            .map_err(|reason| ConfigError::Invalid {
                variable: SITES_ORIGIN,
                reason,
            })
        })
        .transpose()?;
    if let Some(sites) = &mut sites {
        sites.operator_device = operator_device;
    }
    Ok(sites)
}

fn required(
    get: &impl Fn(&'static str) -> Option<String>,
    variable: &'static str,
) -> Result<String, ConfigError> {
    get(variable)
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .ok_or(ConfigError::Missing { variable })
}

/// 解析一个可选的环境变量：没设就是 `None`，设了就必须合法。
fn optional<T>(
    variable: &'static str,
    raw: Option<String>,
    interpret: impl Fn(&str) -> Result<T, String>,
) -> Result<Option<T>, ConfigError> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(None);
    }
    interpret(raw)
        .map(Some)
        .map_err(|reason| ConfigError::Invalid { variable, reason })
}

/// 一个落在区间内的整数。说明会原样出现在命令行上，所以用中文；不回显填进去的值。
fn whole(min: u64, max: u64) -> impl Fn(&str) -> Result<u64, String> {
    move |value| {
        value
            .parse::<u64>()
            .ok()
            .filter(|number| (min..=max).contains(number))
            .ok_or_else(|| format!("需要是 {min} 到 {max} 之间的整数"))
    }
}

fn hours(value: &str) -> Result<Duration, String> {
    whole(1, MAX_HOURS)(value).map(|count| Duration::from_secs(count * 60 * 60))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_stun_configuration_never_accepts_turn_credentials() {
        assert_eq!(
            quick_stun_urls(None).unwrap(),
            ["stun:stun.cloudflare.com:3478"]
        );
        assert!(quick_stun_urls(Some("off".to_owned())).unwrap().is_empty());
        assert_eq!(
            quick_stun_urls(Some(
                "stun:one.example:3478, stuns:two.example:5349".to_owned()
            ))
            .unwrap()
            .len(),
            2
        );
        for invalid in [
            "",
            "stun:",
            "turn:server.example",
            "stun:user:private@server.example",
            "https://server.example",
            "stun:server.example?credential=private",
            "stun:server.example/path",
            "stun:server example",
        ] {
            let error = quick_stun_urls(Some(invalid.to_owned()))
                .unwrap_err()
                .to_string();
            assert!(error.starts_with("ASSEMBLE_QUICK_STUN_URLS is invalid"));
            assert!(!error.contains("private"));
        }
        assert!(quick_stun_urls(Some(["stun:example"; 5].join(","))).is_err());
    }

    #[test]
    fn secret_files_are_read_only_by_rust_and_diagnostics_never_echo_them() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("password");
        std::fs::write(&path, "test-private-value\n").unwrap();
        let get = |key| (key == "SMTP_PASS_FILE").then(|| path.to_string_lossy().into_owned());
        let value = secret(&get, "SMTP_PASS", "SMTP_PASS_FILE")
            .unwrap()
            .unwrap();
        assert_eq!(value.expose(), "test-private-value");
        assert!(!format!("{value:?}").contains("test-private-value"));
        let get = |key| match key {
            "SMTP_PASS_FILE" => Some(path.to_string_lossy().into_owned()),
            "SMTP_PASS" => Some("test-private-value".to_owned()),
            _ => None,
        };
        let error = secret(&get, "SMTP_PASS", "SMTP_PASS_FILE")
            .unwrap_err()
            .to_string();
        assert!(!error.contains("test-private-value"));
        assert!(!error.contains(path.to_string_lossy().as_ref()));
        std::fs::write(&path, "x".repeat(4097)).unwrap();
        let get = |key| (key == "SMTP_PASS_FILE").then(|| path.to_string_lossy().into_owned());
        assert!(secret(&get, "SMTP_PASS", "SMTP_PASS_FILE").is_err());
    }

    fn lookup<'a>(
        values: &'a [(&'static str, &'a str)],
    ) -> impl Fn(&'static str) -> Option<String> + 'a {
        move |name| {
            values
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_owned())
        }
    }

    const MINIMAL: [(&str, &str); 2] = [
        (DATA_DIR, "/var/lib/assemble"),
        (PUBLIC_ORIGIN, "https://assemble.example"),
    ];

    #[test]
    fn the_two_required_variables_must_be_given() {
        let config = Config::from_lookup(lookup(&MINIMAL)).unwrap();
        assert_eq!(config.data_dir, PathBuf::from("/var/lib/assemble"));
        assert_eq!(config.public_origin.as_str(), "https://assemble.example");
        assert_eq!(config.addr.to_string(), DEFAULT_ADDR);
        assert_eq!(config.drive_quota_bytes, DEFAULT_DRIVE_QUOTA_BYTES);
        assert_eq!(config.storage_warn_percent, 80);
        assert_eq!(config.send_ttl, DEFAULT_SEND_TTL);
        assert_eq!(config.send_history, DEFAULT_SEND_HISTORY);
        assert_eq!(config.web_session_ttl, DEFAULT_WEB_SESSION_TTL);
        assert!(config.smtp.is_none());
        assert!(config.github.is_none());
        assert!(config.super_admin_email.is_none());
        assert_eq!(DEFAULT_DRIVE_QUOTA_BYTES, 0);

        assert_eq!(
            Config::from_lookup(|_| None).unwrap_err(),
            ConfigError::Missing { variable: DATA_DIR }
        );
        // 空串等同于没设。
        assert_eq!(
            Config::from_lookup(lookup(&[(DATA_DIR, "  "), (PUBLIC_ORIGIN, "")])).unwrap_err(),
            ConfigError::Missing { variable: DATA_DIR }
        );
        assert_eq!(
            Config::from_lookup(lookup(&[(DATA_DIR, "/data")])).unwrap_err(),
            ConfigError::Missing {
                variable: PUBLIC_ORIGIN
            }
        );
    }

    #[test]
    fn optional_variables_take_their_defaults_and_must_be_valid_when_given() {
        let config = Config::from_lookup(lookup(&[
            (DATA_DIR, "/data"),
            (PUBLIC_ORIGIN, "http://127.0.0.1:8787"),
            (ADDR, "0.0.0.0:9000"),
            (DRIVE_QUOTA_BYTES, "1000"),
            (STORAGE_WARN_PERCENT, "85"),
            (SEND_TTL_HOURS, "6"),
            (SEND_HISTORY_DAYS, "7"),
            (WEB_SESSION_HOURS, "1"),
            (SUPER_ADMIN_EMAIL, " Admin@Example.Test "),
        ]))
        .unwrap();
        assert_eq!(config.addr.to_string(), "0.0.0.0:9000");
        assert_eq!(config.drive_quota_bytes, 0);
        assert_eq!(config.storage_warn_percent, 85);
        assert_eq!(config.send_ttl, Duration::from_secs(6 * 60 * 60));
        assert_eq!(config.send_history, Duration::from_secs(7 * 24 * 60 * 60));
        assert_eq!(config.web_session_ttl, Duration::from_secs(60 * 60));
        assert_eq!(
            config.super_admin_email.as_deref(),
            Some("admin@example.test")
        );

        let too_many_hours = MAX_HOURS.saturating_add(1).to_string();
        for (variable, value) in [
            (ADDR, "localhost:8787"),
            (PUBLIC_ORIGIN, "http://assemble.example"),
            (PUBLIC_ORIGIN, "https://user:pass@assemble.example"),
            (STORAGE_WARN_PERCENT, "0"),
            (STORAGE_WARN_PERCENT, "101"),
            (STORAGE_WARN_PERCENT, "NaN"),
            (SEND_TTL_HOURS, "0"),
            (SEND_TTL_HOURS, "-1"),
            (SEND_TTL_HOURS, too_many_hours.as_str()),
            (SEND_HISTORY_DAYS, "forever"),
            (WEB_SESSION_HOURS, "1.5"),
            (SUPER_ADMIN_EMAIL, "invalid-email"),
        ] {
            // 同名变量以排在前面的为准，所以把不合法的值放在最前。
            let get = |name: &'static str| {
                if name == variable {
                    return Some(value.to_owned());
                }
                lookup(&MINIMAL)(name)
            };
            let error = Config::from_lookup(get).unwrap_err();
            assert!(
                matches!(
                    &error,
                    ConfigError::Invalid {
                        variable: found,
                        ..
                    } if *found == variable
                ),
                "{variable}={value} -> {error:?}"
            );
        }
    }

    #[test]
    fn the_error_names_the_variable_without_echoing_its_value() {
        let error = Config::from_lookup(lookup(&[
            (DATA_DIR, "/data"),
            (PUBLIC_ORIGIN, "http://secret-host.example"),
        ]))
        .unwrap_err();
        let text = error.to_string();
        assert!(
            text.starts_with("ASSEMBLE_PUBLIC_ORIGIN is invalid"),
            "{text}"
        );
        assert!(!text.contains("secret-host"));
        assert_eq!(
            ConfigError::Missing { variable: DATA_DIR }.to_string(),
            "ASSEMBLE_DATA_DIR is required"
        );
    }
}
