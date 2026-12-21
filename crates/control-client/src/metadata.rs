//! Daemon naming uses the same authenticated client and durable public command as the GUI.
use super::{ClientError, ControlClient, encoded_path_segment};
use milkdrift_control_protocol::tasks::{IncreaseStorageRequest, StorageIncreaseReceipt};
use milkdrift_control_protocol::{DaemonMetadataDto, RenameDaemonReceipt, RenameDaemonRequest};
use reqwest::Method;

fn check_storage_receipt(
    receipt: StorageIncreaseReceipt,
    daemon_id: &str,
    key: &str,
) -> Result<StorageIncreaseReceipt, ClientError> {
    if receipt.daemon_id != daemon_id || receipt.request_id != key {
        return Err(ClientError::Transport(
            "storage approval belongs to another installation or request".to_owned(),
        ));
    }
    Ok(receipt)
}

impl ControlClient {
    /// Submit an explicit storage increase once at the named installation.
    /// Keep the exact request until the response or a receipt confirms acceptance.
    ///
    /// # Errors
    /// Refuses a different daemon pin, invalid request, denial or conflict.
    /// Transport errors can occur after acceptance.
    pub async fn increase_workflow_storage(
        &self,
        request: &IncreaseStorageRequest,
    ) -> Result<StorageIncreaseReceipt, ClientError> {
        let pinned = self.clone().with_daemon_identity(&request.daemon_id)?;
        let result = pinned
            .json_request(
                Method::POST,
                "v1/daemon/workflow-capacity",
                Some(request),
                false,
            )
            .await?;
        let receipt = check_storage_receipt(result, &request.daemon_id, &request.request_id)?;
        if receipt.delta != request.delta
            || receipt.reason != request.reason
            || request.expected_generation.checked_add(1) != Some(receipt.generation)
        {
            return Err(ClientError::Transport(
                "the storage approval does not match the submitted increase".to_owned(),
            ));
        }
        Ok(receipt)
    }

    /// Recover this actor's approval from the original daemon after a lost reply.
    /// The receipt describes the totals at acceptance. Refresh the session for current limits.
    ///
    /// # Errors
    /// Refuses a different installation, missing receipt, denied access,
    /// mismatched response or transport failure.
    pub async fn workflow_storage_receipt(
        &self,
        daemon_id: &str,
        request_id: &str,
    ) -> Result<StorageIncreaseReceipt, ClientError> {
        let receipt = self
            .clone()
            .with_daemon_identity(daemon_id)?
            .safe_get(&format!(
                "v1/daemon/workflow-capacity/requests/{}",
                encoded_path_segment(request_id)?
            ))
            .await?;
        check_storage_receipt(receipt, daemon_id, request_id)
    }

    /// Reads the current shared name, identity and this actor's rename permission.
    ///
    /// # Errors
    /// Returns transport, protocol, identity mismatch or authorization failures.
    pub async fn daemon_metadata(&self) -> Result<DaemonMetadataDto, ClientError> {
        self.safe_get("v1/daemon/metadata").await
    }

    /// Submits one exact rename without automatic retries.
    ///
    /// On a lost reply, look up the receipt or replay every field of the same request.
    /// A new request identity expresses a new mutation, not recovery.
    ///
    /// # Errors
    /// Returns validation, generation conflict, identity mismatch, authority, capacity or
    /// transport failures. A transport failure does not prove that the rename was refused.
    pub async fn rename_daemon(
        &self,
        request: &RenameDaemonRequest,
    ) -> Result<RenameDaemonReceipt, ClientError> {
        self.json_request(Method::POST, "v1/daemon/rename", Some(request), false)
            .await
    }

    /// Looks up this authenticated actor's exact accepted rename.
    ///
    /// # Errors
    /// Returns invalid identity, missing receipt, current authority or transport failures.
    pub async fn daemon_rename_receipt(
        &self,
        request_id: &str,
    ) -> Result<RenameDaemonReceipt, ClientError> {
        self.safe_get(&format!(
            "v1/daemon/rename-requests/{}",
            encoded_path_segment(request_id)?
        ))
        .await
    }
}

#[cfg(test)]
mod tests {
    use crate::{BearerCredential, ClientConfig, ControlClient};

    #[test]
    fn storage_recovery_checks_both_the_installation_and_the_key() {
        use milkdrift_control_protocol::tasks::{StorageAmountsDto, StorageIncreaseReceipt};
        let amounts = StorageAmountsDto {
            history_bytes: 4096,
            receipt_bytes: 8192,
            receipt_entries: 1,
        };
        let receipt = StorageIncreaseReceipt {
            request_id: "approval".into(),
            daemon_id: "studio".into(),
            actor: "manager".into(),
            generation: 2,
            previous: amounts.clone(),
            delta: amounts,
            limits: StorageAmountsDto {
                history_bytes: 8192,
                receipt_bytes: 16384,
                receipt_entries: 2,
            },
            reason: "more space".into(),
        };
        assert!(super::check_storage_receipt(receipt.clone(), "other", "approval").is_err());
        assert!(super::check_storage_receipt(receipt.clone(), "studio", "other").is_err());
        assert!(super::check_storage_receipt(receipt, "studio", "approval").is_ok());
    }

    #[test]
    fn a_daemon_pin_cannot_be_silently_replaced() -> Result<(), Box<dyn std::error::Error>> {
        let client = ControlClient::new(
            ClientConfig::new("http://127.0.0.1:9734/".parse()?),
            BearerCredential::new("fixture-credential")?,
        )?;
        for invalid in ["", "daemon\r\nforged: yes", "δ", &"x".repeat(257)] {
            assert!(client.clone().with_daemon_identity(invalid).is_err());
        }
        let pinned = client.with_daemon_identity("host:first")?;
        assert!(pinned.clone().with_daemon_identity("host:first").is_ok());
        assert!(pinned.with_daemon_identity("host:replacement").is_err());
        Ok(())
    }
}
