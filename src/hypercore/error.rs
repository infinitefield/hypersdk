//! Error types returned by HyperCore operations.

use std::fmt;
#[cfg(feature = "http")]
use std::time::Duration;

#[cfg(feature = "http")]
use chrono::{DateTime, TimeDelta, Utc};

/// Exchange rejection or unexpected application response on a `200 OK` reply.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct ApiError(pub String);

/// Non-2xx HTTP response from a HyperCore endpoint.
#[cfg(feature = "http")]
#[derive(Debug, Clone)]
pub struct HttpError {
    /// Endpoint label (for example `"candle_snapshot"` or `"spotMeta"`), or `None` for `/exchange`.
    pub label: Option<String>,
    /// HTTP status code.
    pub status: reqwest::StatusCode,
    /// Response headers.
    pub headers: reqwest::header::HeaderMap,
    /// Response body.
    pub body: String,
    /// Delay parsed from the `Retry-After` header when present and valid.
    pub retry_after: Option<Duration>,
}

#[derive(Debug, Clone)]
pub struct ActionError<T> {
    pub(crate) ids: Vec<T>,
    pub(crate) err: String,
}

#[cfg(feature = "http")]
impl HttpError {
    /// Returns `true` when `status` is `429 Too Many Requests`.
    pub fn is_rate_limited(&self) -> bool {
        self.status == reqwest::StatusCode::TOO_MANY_REQUESTS
    }
}

#[cfg(feature = "http")]
impl fmt::Display for HttpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(label) = &self.label {
            write!(f, "[{label}] ")?;
        }
        write!(f, "HTTP {} body={}", self.status, self.body)
    }
}

#[cfg(feature = "http")]
impl std::error::Error for HttpError {}

impl<T> ActionError<T> {
    pub fn new(ids: Vec<T>, err: String) -> Self {
        Self { ids, err }
    }

    pub fn message(&self) -> &str {
        &self.err
    }

    pub fn ids(&self) -> &[T] {
        &self.ids
    }

    pub fn into_ids(self) -> Vec<T> {
        self.ids
    }
}

impl<T> fmt::Display for ActionError<T>
where
    T: fmt::Debug,
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}, ids: {:?}", self.err, self.ids)
    }
}

impl<T> std::error::Error for ActionError<T> where T: fmt::Display + fmt::Debug {}

#[cfg(feature = "http")]
pub(crate) fn parse_retry_after(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    parse_retry_after_at(headers, Utc::now())
}

#[cfg(feature = "http")]
fn parse_retry_after_at(
    headers: &reqwest::header::HeaderMap,
    now: DateTime<Utc>,
) -> Option<Duration> {
    let raw = headers
        .get(reqwest::header::RETRY_AFTER)?
        .to_str()
        .ok()?
        .trim();
    if let Ok(seconds) = raw.parse::<u64>() {
        return Some(Duration::from_secs(seconds));
    }
    let target = DateTime::parse_from_rfc2822(raw).ok()?.with_timezone(&Utc);
    let delta = target.signed_duration_since(now);
    if delta <= TimeDelta::zero() {
        Some(Duration::ZERO)
    } else {
        delta.to_std().ok()
    }
}

#[cfg(all(test, feature = "http"))]
mod tests {
    use chrono::TimeZone;
    use reqwest::{
        StatusCode,
        header::{HeaderMap, HeaderValue, RETRY_AFTER},
    };

    use super::*;

    fn headers_with_retry_after(value: &'static str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(RETRY_AFTER, HeaderValue::from_static(value));
        headers
    }

    #[test]
    fn retry_after_parses_delay_seconds_and_http_dates() {
        let now = Utc.with_ymd_and_hms(2026, 12, 30, 17, 0, 0).unwrap();

        assert_eq!(parse_retry_after_at(&HeaderMap::new(), now), None);
        assert_eq!(
            parse_retry_after_at(&headers_with_retry_after("15"), now),
            Some(Duration::from_secs(15))
        );
        assert_eq!(
            parse_retry_after_at(&headers_with_retry_after("0"), now),
            Some(Duration::ZERO)
        );
        assert_eq!(
            parse_retry_after_at(
                &headers_with_retry_after("Wed, 30 Dec 2026 17:01:30 GMT"),
                now
            ),
            Some(Duration::from_secs(90))
        );
        assert_eq!(
            parse_retry_after_at(
                &headers_with_retry_after("Wed, 30 Dec 2026 16:59:00 GMT"),
                now
            ),
            Some(Duration::ZERO)
        );
        assert_eq!(
            parse_retry_after_at(&headers_with_retry_after("not-a-delay"), now),
            None
        );
    }

    #[test]
    fn http_error_preserves_display_format_and_rate_limit_check() {
        let rate_limited = HttpError {
            label: Some("candle_snapshot".into()),
            status: StatusCode::TOO_MANY_REQUESTS,
            headers: HeaderMap::new(),
            body: "slow down".into(),
            retry_after: Some(Duration::from_secs(5)),
        };
        assert!(rate_limited.is_rate_limited());
        assert_eq!(
            rate_limited.to_string(),
            "[candle_snapshot] HTTP 429 Too Many Requests body=slow down"
        );

        let server_err = HttpError {
            label: None,
            status: StatusCode::INTERNAL_SERVER_ERROR,
            headers: HeaderMap::new(),
            body: "boom".into(),
            retry_after: None,
        };
        assert!(!server_err.is_rate_limited());
        assert_eq!(
            server_err.to_string(),
            "HTTP 500 Internal Server Error body=boom"
        );
    }
}
