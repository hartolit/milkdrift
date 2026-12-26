//! A retention preview is an observation. Only a separate, explicit decision
//! changes when this installation may collect settled task detail.
use super::{ClientError, ControlClient, encoded_path_segment};
use milkdrift_control_protocol::tasks::{
    RetentionPreviewDto, RetentionPreviewRequest, RetentionReceipt, SetRetentionRequest,
};
use reqwest::Method;

impl ControlClient {
    /// Sample eligible and protected detail without changing retention.
    /// Keep the returned proof private. It binds the operator, installation,
    /// policy generation and period. The sampled tasks can change.
    ///
    /// # Errors
    /// Reports an invalid pin, denied access, invalid period, mismatched
    /// preview, protocol failure or transport failure.
    pub async fn preview_workflow_retention(
        &self,
        request: &RetentionPreviewRequest,
    ) -> Result<RetentionPreviewDto, ClientError> {
        let preview: RetentionPreviewDto = self
            .clone()
            .with_daemon_identity(&request.daemon_id)?
            .json_request(
                Method::POST,
                "v1/daemon/workflow-retention/preview",
                Some(request),
                true,
            )
            .await?;
        if preview.daemon_id != request.daemon_id
            || preview.period_seconds != request.period_seconds
            || preview.preview.trim().is_empty()
        {
            return Err(ClientError::Transport(
                "the retention preview does not confirm the requested installation and period"
                    .into(),
            ));
        }
        Ok(preview)
    }

    /// Submit the approved policy once. Retain the complete request including
    /// its proof until acceptance is confirmed. After a lost reply, look up
    /// the receipt or replay this same request as the original operator.
    ///
    /// # Errors
    /// Reports identity, validation, authority, conflict, capacity, protocol or
    /// transport failures. A missing or mismatched reply can follow acceptance.
    pub async fn set_workflow_retention(
        &self,
        request: &SetRetentionRequest,
    ) -> Result<RetentionReceipt, ClientError> {
        let receipt = self
            .clone()
            .with_daemon_identity(&request.daemon_id)?
            .json_request(
                Method::POST,
                "v1/daemon/workflow-retention",
                Some(request),
                false,
            )
            .await?;
        let receipt = checked_receipt(receipt, &request.daemon_id, &request.request_id)?;
        if request.expected_generation.checked_add(1) != Some(receipt.generation)
            || receipt.period_seconds != request.period_seconds
            || receipt.reason != request.reason
        {
            return Err(ClientError::Transport(
                "the retention receipt does not match the submitted decision".into(),
            ));
        }
        Ok(receipt)
    }

    /// Recover this operator's original decision under current authority.
    /// Use a fresh session to see today's policy after subsequent changes.
    ///
    /// # Errors
    /// Reports a missing receipt, denied access, mismatched installation or
    /// request identity, protocol failure or transport failure.
    pub async fn workflow_retention_receipt(
        &self,
        daemon_id: &str,
        request_id: &str,
    ) -> Result<RetentionReceipt, ClientError> {
        let receipt = self
            .clone()
            .with_daemon_identity(daemon_id)?
            .safe_get(&format!(
                "v1/daemon/workflow-retention/requests/{}",
                encoded_path_segment(request_id)?
            ))
            .await?;
        checked_receipt(receipt, daemon_id, request_id)
    }
}

fn checked_receipt(
    receipt: RetentionReceipt,
    daemon_id: &str,
    request_id: &str,
) -> Result<RetentionReceipt, ClientError> {
    if receipt.daemon_id != daemon_id || receipt.request_id != request_id {
        return Err(ClientError::Transport(
            "retention receipt belongs to another installation or request".into(),
        ));
    }
    Ok(receipt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BearerCredential, ClientConfig};

    #[tokio::test]
    async fn retention_never_replaces_an_existing_daemon_pin()
    -> Result<(), Box<dyn std::error::Error>> {
        let client = ControlClient::new(
            ClientConfig::new("http://127.0.0.1:9734/".parse()?),
            BearerCredential::new("fixture-credential")?,
        )?
        .with_daemon_identity("host:studio")?;
        let preview = RetentionPreviewRequest {
            daemon_id: "host:other".into(),
            period_seconds: None,
        };
        let change = SetRetentionRequest {
            request_id: "policy".into(),
            daemon_id: preview.daemon_id.clone(),
            expected_generation: 1,
            period_seconds: None,
            reason: "stop collection".into(),
            preview: "proof".into(),
        };
        for error in [
            client.preview_workflow_retention(&preview).await.err(),
            client.set_workflow_retention(&change).await.err(),
            client
                .workflow_retention_receipt(&change.daemon_id, &change.request_id)
                .await
                .err(),
        ] {
            assert!(matches!(error, Some(ClientError::Configuration(_))));
        }
        Ok(())
    }
}
