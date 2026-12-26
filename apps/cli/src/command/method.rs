use crate::{
    error::CliError,
    method_args::{MethodArgs, MethodCommand},
    session::CliSession,
};
use milkdrift_control_protocol::{
    MAX_DOCUMENT_BYTES,
    methods::{MethodCommandDto, MethodCommandRequest},
};
pub(super) async fn execute(session: &CliSession, args: &MethodArgs) -> Result<(), CliError> {
    let client = session.client();
    let command = match &args.command {
        MethodCommand::List => return session.output("method.list", &client.methods().await?),
        MethodCommand::Show { method } => {
            return session.output("method.show", &client.method(method).await?);
        }
        MethodCommand::Uses { workflow, method } => {
            return session.output(
                "method.uses",
                &client
                    .method_uses(workflow.as_deref(), method.as_deref())
                    .await?,
            );
        }
        MethodCommand::Receipt { request } => {
            return session.output("method.receipt", &client.method_receipt(request).await?);
        }
        MethodCommand::Preview { file } => {
            let value = session
                .read_json(file, MAX_DOCUMENT_BYTES, "method selection")
                .await?;
            let selection =
                serde_json::from_value(value).map_err(|e| CliError::Invalid(e.to_string()))?;
            return session.output("method.preview", &client.preview_method(&selection).await?);
        }
        MethodCommand::Submit { file } => {
            let value = session
                .read_json(file, MAX_DOCUMENT_BYTES, "method command")
                .await?;
            serde_json::from_value(value).map_err(|e| CliError::Invalid(e.to_string()))?
        }
        MethodCommand::Activate {
            use_id,
            expected_version,
        } => MethodCommandDto::Activate {
            use_id: use_id.clone(),
            expected_version: *expected_version,
        },
        MethodCommand::Withdraw {
            use_id,
            expected_version,
        } => MethodCommandDto::Withdraw {
            use_id: use_id.clone(),
            expected_version: *expected_version,
        },
    };
    let request_id = if let MethodCommandDto::Activate { use_id, .. } = &command {
        use_id.clone()
    } else {
        session
            .cli()
            .command_id
            .clone()
            .ok_or_else(|| CliError::Internal("missing command identity".into()))?
    };
    session.output(
        "method.command",
        &client
            .method_command(&MethodCommandRequest {
                request_id,
                command,
            })
            .await?,
    )
}
