use std::sync::Arc;
use std::time::Duration;

use else_wire::provider_access::{List, ProviderAccess, Save, SetSwitch, Test, Tested};
use else_wire::settings::{DefaultsEnvelope, ProfileChoice};
use reqwest::Method;

use super::{Client, ClientError};

/// A connection test runs the provider's CLI against the gateway, which
/// can take as long as one short model request.
const TEST_TIMEOUT: Duration = Duration::from_secs(120);

impl Client {
    pub async fn provider_access(self: Arc<Self>) -> Result<Vec<ProviderAccess>, ClientError> {
        self.call::<List>(Method::GET, "/v1/settings/provider-access".into(), None)
            .await
            .map(|list| list.providers)
    }

    pub async fn save_provider_access(
        self: Arc<Self>,
        provider: String,
        save: Save,
    ) -> Result<ProviderAccess, ClientError> {
        self.call(
            Method::PUT,
            format!("/v1/settings/provider-access/{provider}"),
            Some(serde_json::json!(save)),
        )
        .await
    }

    pub async fn switch_provider(
        self: Arc<Self>,
        provider: String,
        switch: SetSwitch,
    ) -> Result<ProviderAccess, ClientError> {
        self.call(
            Method::PUT,
            format!("/v1/settings/provider-access/{provider}/switch"),
            Some(serde_json::json!(switch)),
        )
        .await
    }

    /// Make `choice` the provider and model of bots without their own.
    pub async fn set_defaults(
        self: Arc<Self>,
        choice: ProfileChoice,
    ) -> Result<Option<ProfileChoice>, ClientError> {
        self.call::<DefaultsEnvelope>(
            Method::PUT,
            "/v1/settings/defaults".into(),
            Some(serde_json::json!(choice)),
        )
        .await
        .map(|saved| saved.defaults)
    }

    pub async fn test_provider_access(
        self: Arc<Self>,
        provider: String,
        test: Test,
    ) -> Result<Tested, ClientError> {
        let this = self.clone();
        self.run(async move {
            let request = this
                .request(
                    Method::POST,
                    &format!("/v1/settings/provider-access/{provider}/test"),
                )
                .timeout(TEST_TIMEOUT)
                .json(&test);
            this.send_json::<Tested>(request).await
        })
        .await
    }
}
