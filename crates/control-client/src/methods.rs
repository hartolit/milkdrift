//! Method requests carry source identities and review decisions. The daemon expands them.
use super::{ClientError, ControlClient, encoded_path_segment};
use milkdrift_control_protocol::methods::{
    MethodCommandRequest, MethodDto, MethodPageDto, MethodPreviewDto, MethodReceiptDto,
    MethodSelectionDto, MethodUsesDto,
};
use reqwest::Method;
impl ControlClient {
    /// List this daemon's bounded method library.
    /// # Errors
    /// Returns authorization, transport and protocol failures.
    pub async fn methods(&self) -> Result<MethodPageDto, ClientError> {
        self.safe_get("v1/methods").await
    }
    /// Read one current source and the generation needed to change it.
    /// # Errors
    /// Returns missing source, authorization, transport and protocol failures.
    pub async fn method(&self, id: &str) -> Result<MethodDto, ClientError> {
        self.safe_get(&format!("v1/methods/{}", encoded_path_segment(id)?))
            .await
    }
    /// Inspect waiting uses for exactly one workflow or source, including nested calls.
    /// # Errors
    /// Returns scope, filter, transport and protocol failures.
    pub async fn method_uses(
        &self,
        workflow: Option<&str>,
        method: Option<&str>,
    ) -> Result<MethodUsesDto, ClientError> {
        let (key, value) = match (workflow, method) {
            (Some(id), None) => ("workflow_id", id),
            (None, Some(id)) => ("method_id", id),
            _ => {
                return Err(ClientError::Configuration(
                    "Choose one workflow or method.".into(),
                ));
            }
        };
        let mut url = self.url("v1/method-uses")?;
        url.query_pairs_mut().append_pair(key, value);
        self.safe_get(&format!(
            "v1/method-uses?{}",
            url.query().unwrap_or_default()
        ))
        .await
    }
    /// Review current tasks and effective choices without queuing a use.
    /// # Errors
    /// Returns resolution, authorization, transport and protocol failures.
    pub async fn preview_method(
        &self,
        selection: &MethodSelectionDto,
    ) -> Result<MethodPreviewDto, ClientError> {
        self.json_request(Method::POST, "v1/method-preview", Some(selection), false)
            .await
    }
    /// Submit once. Activation uses the queued use identity as its request key.
    /// # Errors
    /// Returns stale review, validation, authority, capacity or transport failures.
    pub async fn method_command(
        &self,
        request: &MethodCommandRequest,
    ) -> Result<MethodReceiptDto, ClientError> {
        self.json_request(Method::POST, "v1/method-commands", Some(request), false)
            .await
    }
    /// Find a previous acceptance, independent of changes to the shared source.
    /// # Errors
    /// Returns missing receipt, authorization, transport and protocol failures.
    pub async fn method_receipt(&self, key: &str) -> Result<MethodReceiptDto, ClientError> {
        self.safe_get(&format!(
            "v1/method-receipts/{}",
            encoded_path_segment(key)?
        ))
        .await
    }
}
