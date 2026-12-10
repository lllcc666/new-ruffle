use ruffle_core::context::UpdateContext;
use ruffle_core::external::{ExternalInterfaceProvider, Value as ExternalValue};
use url::Url;

/// Dummy desktop ExternalInterface provider: reports available, echoes
/// the embedding page URL for location.href queries, and returns
/// Undefined (with a warning naming the method) for everything else.
pub struct DesktopExternalInterfaceProvider {
    pub page_url: Option<Url>,
    pub object_id: Option<String>,
    pub logged_object_id: std::sync::atomic::AtomicBool,
    pub user_agent: String,
    pub referer: Option<Url>,
    pub title: Option<String>,
    pub default_empty: bool,
}

fn http_log_enabled() -> bool {
    match std::env::var("RUFFLE_LOG_HTTP") {
        Ok(value) => {
            let value = value.trim();
            value.eq_ignore_ascii_case("1") || value.eq_ignore_ascii_case("true")
        }
        Err(_) => false,
    }
}

fn sanitize_method_for_log(name: &str) -> &str {
    name.split('?').next().unwrap_or("")
}

/// Strip a trailing semicolon and Flash-style function wrapper from a
/// browser expression: `function [name](...) { return <expr>; }` (named
/// or anonymous) unwraps to `<expr>`, which is then trimmed again and
/// stripped of any `.toString` / `.toString()` postfix.
fn normalize_browser_expression(expr: &str) -> String {
    let mut current = expr.trim().to_string();
    for _ in 0..2 {
        let trimmed = current.trim().trim_end_matches(';').trim();
        let unwrapped = (|| {
            let rest = trimmed.strip_prefix("function")?;
            let open = rest.find('{')?;
            let after_open = &rest[open + 1..];
            let ret_at = (0..after_open.len().saturating_sub(6)).find(|&i| {
                after_open[i..].starts_with("return")
                    && (i == 0
                        || after_open.as_bytes()[i - 1].is_ascii_whitespace()
                        || after_open.as_bytes()[i - 1] == b'{')
                    && after_open
                        .as_bytes()
                        .get(i + 6)
                        .is_some_and(|b| b.is_ascii_whitespace())
            })?;
            let inner = &after_open[ret_at + 6..];
            Some(inner.trim().trim_end_matches('}').trim().trim_end_matches(';').trim().to_string())
        })();
        match unwrapped {
            Some(inner) => current = inner,
            None => {
                current = trimmed.to_string();
                break;
            }
        }
    }
    loop {
        let trimmed = current.trim().trim_end_matches(';').trim();
        if let Some(stripped) = trimmed.strip_suffix(".toString()") {
            current = stripped.to_string();
        } else if let Some(stripped) = trimmed.strip_suffix(".toString") {
            current = stripped.to_string();
        } else {
            current = trimmed.to_string();
            break;
        }
    }
    current
}

fn platform_string() -> &'static str {
    if cfg!(windows) {
        "Win32"
    } else if cfg!(target_os = "macos") {
        "MacIntel"
    } else {
        "Linux x86_64"
    }
}

impl DesktopExternalInterfaceProvider {
    /// Evaluate a standard read-only browser expression against the
    /// provider's configured page context. Returns None for anything
    /// outside the supported expression table.
    fn evaluate_browser_expression(&self, expr: &str) -> Option<String> {
        let normalized = normalize_browser_expression(expr);
        match normalized.as_str() {
            "navigator.userAgent" | "window.navigator.userAgent" => {
                Some(self.user_agent.clone())
            }
            "navigator.appName" | "window.navigator.appName" => Some("Netscape".to_string()),
            "navigator.appVersion" | "window.navigator.appVersion" => Some(
                self.user_agent
                    .strip_prefix("Mozilla/")
                    .unwrap_or(&self.user_agent)
                    .to_string(),
            ),
            "navigator.platform" | "window.navigator.platform" => {
                Some(platform_string().to_string())
            }
            "document.title" => Some(self.title.clone().unwrap_or_default()),
            "document.referrer" => Some(
                self.referer
                    .as_ref()
                    .map(|url| url.as_str().to_string())
                    .unwrap_or_default(),
            ),
            _ => {
                let url = self.page_url.as_ref()?;
                if normalized == "document.URL" {
                    return Some(url.as_str().to_string());
                }
                let member = normalized
                    .strip_prefix("window.location.")
                    .or_else(|| normalized.strip_prefix("document.location."))
                    .or_else(|| normalized.strip_prefix("top.location."))
                    .or_else(|| normalized.strip_prefix("location."))?;
                match member {
                    "href" => Some(url.as_str().to_string()),
                    "host" => Some(match url.port() {
                        Some(port) => format!("{}:{port}", url.host_str().unwrap_or_default()),
                        None => url.host_str().unwrap_or_default().to_string(),
                    }),
                    "hostname" => Some(url.host_str().unwrap_or_default().to_string()),
                    "protocol" => Some(format!("{}:", url.scheme())),
                    "pathname" => Some(url.path().to_string()),
                    "search" => Some(
                        url.query()
                            .map(|query| format!("?{query}"))
                            .unwrap_or_default(),
                    ),
                    _ => None,
                }
            }
        }
    }

    fn unknown_result(&self) -> ExternalValue {
        if self.default_empty {
            ExternalValue::String(String::new())
        } else {
            ExternalValue::Undefined
        }
    }
}

impl ExternalInterfaceProvider for DesktopExternalInterfaceProvider {
    fn call_method(
        &self,
        _context: &mut UpdateContext<'_>,
        name: &str,
        args: &[ExternalValue],
    ) -> ExternalValue {
        if let Some(value) = self.evaluate_browser_expression(name) {
            if http_log_enabled() {
                tracing::info!(
                    "ExternalInterface echoed browser value for method: {}",
                    sanitize_method_for_log(name)
                );
            }
            return ExternalValue::String(value);
        }

        if name == "eval" {
            if let [ExternalValue::String(code)] = args
                && let Some(value) = self.evaluate_browser_expression(code)
            {
                if http_log_enabled() {
                    tracing::info!("ExternalInterface echoed browser value for eval");
                }
                return ExternalValue::String(value);
            }

            tracing::warn!(
                "Trying to call eval with ExternalInterface ({} arg(s))",
                args.len()
            );
            return self.unknown_result();
        }

        tracing::warn!(
            "Trying to call unknown ExternalInterface method: {}",
            sanitize_method_for_log(name)
        );
        self.unknown_result()
    }

    fn on_callback_available(&self, name: &str) {
        if http_log_enabled() {
            tracing::info!("ExternalInterface callback registered: {name}");
        }
    }

    fn get_id(&self) -> Option<String> {
        if http_log_enabled()
            && !self
                .logged_object_id
                .swap(true, std::sync::atomic::Ordering::Relaxed)
        {
            tracing::info!(
                "ExternalInterface.objectID queried (present={})",
                self.object_id.is_some()
            );
        }
        self.object_id.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::{DesktopExternalInterfaceProvider, ExternalInterfaceProvider, ExternalValue, Url};
    use ruffle_core::PlayerBuilder;

    #[test]
    fn dummy_provider_echoes_page_url_for_location_href() {
        let page_url = Url::parse("https://example.com/page.html").unwrap();
        let provider = DesktopExternalInterfaceProvider {
            page_url: Some(page_url.clone()),
            object_id: Some("gameSwf".to_string()),
            logged_object_id: std::sync::atomic::AtomicBool::new(false),
            user_agent: "TestAgent/1.0".to_string(),
            referer: Some(Url::parse("https://referer.example/start").unwrap()),
            title: Some("Test Title".to_string()),
            default_empty: false,
        };
        let empty_provider = DesktopExternalInterfaceProvider {
            page_url: None,
            object_id: None,
            logged_object_id: std::sync::atomic::AtomicBool::new(false),
            user_agent: "TestAgent/1.0".to_string(),
            referer: None,
            title: None,
            default_empty: false,
        };
        let default_empty_provider = DesktopExternalInterfaceProvider {
            default_empty: true,
            ..DesktopExternalInterfaceProvider {
                page_url: None,
                object_id: None,
                logged_object_id: std::sync::atomic::AtomicBool::new(false),
                user_agent: "TestAgent/1.0".to_string(),
                referer: None,
                title: None,
                default_empty: false,
            }
        };
        assert_eq!(provider.get_id(), Some("gameSwf".to_string()));
        assert_eq!(empty_provider.get_id(), None);
        let player = PlayerBuilder::new().build();
        let mut player = player.lock().unwrap();
        player.mutate_with_update_context(|uc| {
            assert_eq!(
                provider.call_method(uc, "window.location.href", &[]),
                ExternalValue::String(page_url.to_string())
            );
            assert_eq!(
                provider.call_method(
                    uc,
                    "eval",
                    &[ExternalValue::String("document.location.href".to_string())]
                ),
                ExternalValue::String(page_url.to_string())
            );
            assert_eq!(
                provider.call_method(uc, "someUnknownMethod", &[]),
                ExternalValue::Undefined
            );
            // Without a page URL, location queries fall through to Undefined.
            assert_eq!(
                empty_provider.call_method(uc, "window.location.href", &[]),
                ExternalValue::Undefined
            );
            assert_eq!(
                provider.call_method(uc, "navigator.userAgent", &[]),
                ExternalValue::String("TestAgent/1.0".to_string())
            );
            assert_eq!(
                provider.call_method(
                    uc,
                    "function BrowserAgent(){return navigator.userAgent;}",
                    &[]
                ),
                ExternalValue::String("TestAgent/1.0".to_string())
            );
            assert_eq!(
                provider.call_method(
                    uc,
                    "function(){ return window.navigator.appVersion; }",
                    &[]
                ),
                ExternalValue::String("TestAgent/1.0".to_string())
            );
            assert_eq!(
                provider.call_method(
                    uc,
                    "eval",
                    &[ExternalValue::String("document.location.hostname".to_string())]
                ),
                ExternalValue::String("example.com".to_string())
            );
            assert_eq!(
                provider.call_method(uc, "window.location.protocol", &[]),
                ExternalValue::String("https:".to_string())
            );
            assert_eq!(
                provider.call_method(uc, "document.title", &[]),
                ExternalValue::String("Test Title".to_string())
            );
            assert_eq!(
                provider.call_method(uc, "document.referrer", &[]),
                ExternalValue::String("https://referer.example/start".to_string())
            );
            assert_eq!(
                default_empty_provider.call_method(uc, "someUnknownMethod", &[]),
                ExternalValue::String(String::new())
            );
        });
    }
}
