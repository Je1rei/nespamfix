//! WinHTTP transport for a verified GitHub release asset. Redirects are
//! handled here so that a signed CDN link cannot escape the allowed hosts.
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use url::Url;

pub(super) struct Transfer<'a> {
    pub(super) progress: &'a mut dyn FnMut(u64),
    pub(super) redirect: Option<String>,
    pub(super) error: Option<u32>,
    start: Instant,
}
impl Transfer<'_> {
    pub(super) fn expired(&self) -> bool {
        self.start.elapsed() > Duration::from_secs(90)
    }
}
fn allowed(u: &Url, first: bool) -> bool {
    if u.scheme() != "https"
        || !u.username().is_empty()
        || u.password().is_some()
        || u.fragment().is_some()
        || u.port().is_some()
    {
        return false;
    }
    match u.host_str() {
        Some("github.com") => {
            let parts = u.path().split('/').collect::<Vec<_>>();
            parts.len() == 7
                && parts[3..5] == ["releases", "download"]
                && parts[1..].iter().all(|p| !p.is_empty())
                && u.query().is_none()
        }
        Some(
            "release-assets.githubusercontent.com"
            | "objects.githubusercontent.com"
            | "github-releases.githubusercontent.com",
        ) => !first,
        _ => false,
    }
}
pub(crate) fn get(
    url: &str,
    limit: u64,
    stop: &AtomicBool,
    mut progress: impl FnMut(u64),
) -> Result<Vec<u8>, String> {
    let bad = "Недопустимый адрес загрузки GitHub";
    let mut next = Url::parse(url).map_err(|_| bad)?;
    let mut state = Transfer {
        progress: &mut progress,
        redirect: None,
        error: None,
        start: Instant::now(),
    };
    for hop in 0..=4 {
        if stop.load(Ordering::Acquire) {
            return Err(crate::updates::CANCEL.into());
        }
        if state.expired() {
            return Err("WinHTTP · время загрузки истекло".into());
        }
        if !allowed(&next, hop == 0) {
            return Err(bad.into());
        }
        let mut bytes = Vec::new();
        let host = next.host_str().ok_or(bad)?;
        let mut dns = false;
        let code = super::https_request(
            host,
            &next[url::Position::BeforePath..],
            None,
            &mut dns,
            Some((&mut bytes, stop, limit, false)),
            Some(&mut state),
        );
        if stop.load(Ordering::Acquire) {
            return Err(crate::updates::CANCEL.into());
        }
        match code {
            Some(200) => return Ok(bytes),
            Some(301 | 302 | 303 | 307 | 308) => {
                next = next
                    .join(&state.redirect.take().ok_or(bad)?)
                    .map_err(|_| bad)?;
            }
            Some(code) => return Err(format!("WinHTTP · HTTP {code}")),
            None if dns => return Err("WinHTTP · ошибка DNS".into()),
            None => {
                return Err(match state.error {
                    Some(code) => format!("WinHTTP · ошибка {code}"),
                    None => "WinHTTP · файл не получен полностью".into(),
                });
            }
        }
    }
    Err("WinHTTP · слишком много перенаправлений".into())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restrict_asset_redirects_and_cancellation() {
        let url = "https://github.com/owner/repo/releases/download/v1/test.zip";
        assert!(allowed(&Url::parse(url).unwrap(), true));
        let cdn =
            Url::parse("https://release-assets.githubusercontent.com/asset?sig=dummy").unwrap();
        assert!(allowed(&cdn, false) && !allowed(&cdn, true));
        for url in [
            "https://github.com/owner/repo/issues",
            "http://release-assets.githubusercontent.com/file",
            "https://objects.githubusercontent.com.example.org/download",
            "https://a@objects.githubusercontent.com/download",
            "https://objects.githubusercontent.com:8443/path",
            "https://localhost/release",
        ] {
            assert!(!allowed(&Url::parse(url).unwrap(), false));
        }
        assert_eq!(
            get(url, 1, &AtomicBool::new(true), |_| panic!()).unwrap_err(),
            crate::updates::CANCEL
        );
    }
}
