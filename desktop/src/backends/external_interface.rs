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

fn is_location_href(code: &str) -> bool {
    matches!(
        code,
        "document.location.href" | "window.location.href" | "top.location.href"
    )
}

impl ExternalInterfaceProvider for DesktopExternalInterfaceProvider {
    fn call_method(
        &self,
        _context: &mut UpdateContext<'_>,
        name: &str,
        args: &[ExternalValue],
    ) -> ExternalValue {
        // Accept a bare location name as well as e.g. "window.location.href.toString".
        let location_name = name.strip_suffix(".toString").unwrap_or(name);
        if let Some(ref url) = self.page_url
            && is_location_href(location_name)
        {
            if http_log_enabled() {
                tracing::info!("ExternalInterface echoed page_url for method: {name}");
            }
            return url.to_string().into();
        }

        if name == "eval" {
            if let Some(ref url) = self.page_url
                && let [ExternalValue::String(code)] = args
                && is_location_href(code.strip_suffix(".toString").unwrap_or(code))
            {
                if http_log_enabled() {
                    tracing::info!("ExternalInterface echoed page_url for method: {name}");
                }
                return ExternalValue::String(url.to_string());
            }

            tracing::warn!("Trying to call eval with ExternalInterface: {args:?}");
            return ExternalValue::Undefined;
        }

        tracing::warn!("Trying to call unknown ExternalInterface method: {name}");
        ExternalValue::Undefined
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
        };
        let empty_provider = DesktopExternalInterfaceProvider {
            page_url: None,
            object_id: None,
            logged_object_id: std::sync::atomic::AtomicBool::new(false),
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
        });
    }
}
