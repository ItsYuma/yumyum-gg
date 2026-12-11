use async_trait::async_trait;
use yumyum_core::{TftComp, TftDataProvider};

/// Ready-but-empty TFT meta provider.
///
/// The GPUI shell can already switch between League and TFT. Comp data plugs in
/// later without changing the trait or leaving a dead match arm in the app.
pub struct StubTftProvider;

impl StubTftProvider {
    pub fn new() -> Self {
        Self
    }
}

impl Default for StubTftProvider {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl TftDataProvider for StubTftProvider {
    fn name(&self) -> &'static str {
        "tft-stub"
    }

    async fn fetch_meta_comps(&self) -> anyhow::Result<Vec<TftComp>> {
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yumyum_core::TftDataProvider;

    #[tokio::test]
    async fn stub_returns_an_empty_ready_comp_list() {
        let comps = StubTftProvider::new().fetch_meta_comps().await.unwrap();
        assert!(comps.is_empty());
        assert_eq!(StubTftProvider::new().name(), "tft-stub");
    }
}
