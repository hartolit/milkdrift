//! Regenerate the standalone client's transport types from their Rust owner.
use milkdrift_control_protocol::methods::{
    MethodCallDto, MethodCommandDto, MethodCommandRequest, MethodDto, MethodExportDto,
    MethodOriginDto, MethodPageDto, MethodParameterDto, MethodPreviewDto, MethodQueuedDto,
    MethodReceiptDto, MethodSelectionDto, MethodSummaryDto, MethodTemplateDto, MethodUsesDto,
};
use milkdrift_control_protocol::projects::{
    ProjectCommandDto, ProjectCommandRequest, ProjectDirectoryDto, ProjectDirectoryPageDto,
    ProjectDto, ProjectEnvironmentChoiceDto, ProjectEnvironmentDto, ProjectEnvironmentPageDto,
    ProjectPageDto, ProjectReceiptDto, ProjectSettingsDto, ProjectToolAssistantDto,
};
use milkdrift_control_protocol::task_execution::{
    TaskExecutionDto, TaskProjectAccessDto, TaskProjectBindingDto, TaskProjectFolderDto,
};
use milkdrift_control_protocol::tasks::{
    AdditionalImpactsDto, AssessmentDecisionDto, AssessmentDto, ChangeWorkflowRequest,
    CheckApprovalDto, CreateWorkflowRequest, DependencyPredicateDto, DirectionDto,
    DirectionEvidenceDto, DirectionImpactDto, DirectionPreviewDto, DirectionPreviewRequest,
    FrozenInputDto, FrozenTaskDto, HostCapacityDto, IncreaseStorageRequest, InputBinding,
    InputValue, ModelAdmissionDto, NewTaskDto, PathAccess, PeerRecoveryDto, ProtectedCheckDto,
    RecentAcceptanceDto, RetentionPreviewDto, RetentionPreviewRequest, RetentionReceipt,
    ReviewedChangeDto, SetRetentionRequest, StorageAmountsDto, StorageCapacityDto,
    StorageIncreaseReceipt, TaskActionPolicyDto, TaskBindingRedirectDto, TaskCapability,
    TaskCapabilityAuthoringDto, TaskChangeDto, TaskDefinitionDto, TaskFilesystemRootDto,
    TaskInputSlotDto, TaskOutputDeclarationDto, TaskOutputPortDto, TaskPublishedOutputDto,
    TaskReadDto, TaskResultDto, TaskSessionDto, TaskStateDto, TaskSummaryDto, TaskSuppliedInputDto,
    TaskToolDto, TaskUploadReceipt, TaskUploadRequest, WorkflowAccountDto, WorkflowCapacityDto,
    WorkflowDecisionDto, WorkflowGrantDto, WorkflowLimitsDto, WorkflowLoadDto,
    WorkflowOperationDto, WorkflowPageDto, WorkflowPauseDto, WorkflowReadDto, WorkflowReceipt,
    WorkflowReceiptQuery, WorkflowRenewalDto, WorkflowRenewalReceiptDto, WorkflowReviewDto,
    WorkflowSearchMatchDto, WorkflowSummaryDto, WorkflowWaitsDto,
};
use milkdrift_control_protocol::{DaemonMetadataDto, RenameDaemonReceipt, RenameDaemonRequest};
use ts_rs::TS;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let config = ts_rs::Config::default();
    let declarations = [
        MethodParameterDto::decl(&config),
        MethodCallDto::decl(&config),
        MethodExportDto::decl(&config),
        MethodTemplateDto::decl(&config),
        MethodSummaryDto::decl(&config),
        MethodPageDto::decl(&config),
        MethodDto::decl(&config),
        MethodSelectionDto::decl(&config),
        MethodQueuedDto::decl(&config),
        MethodUsesDto::decl(&config),
        MethodPreviewDto::decl(&config),
        MethodCommandDto::decl(&config),
        MethodCommandRequest::decl(&config),
        MethodReceiptDto::decl(&config),
        MethodOriginDto::decl(&config),
        ProjectEnvironmentDto::decl(&config),
        ProjectToolAssistantDto::decl(&config),
        ProjectSettingsDto::decl(&config),
        ProjectDto::decl(&config),
        ProjectPageDto::decl(&config),
        ProjectDirectoryDto::decl(&config),
        ProjectDirectoryPageDto::decl(&config),
        ProjectEnvironmentChoiceDto::decl(&config),
        ProjectEnvironmentPageDto::decl(&config),
        ProjectCommandDto::decl(&config),
        ProjectCommandRequest::decl(&config),
        ProjectReceiptDto::decl(&config),
        TaskExecutionDto::decl(&config),
        TaskProjectBindingDto::decl(&config),
        TaskProjectFolderDto::decl(&config),
        TaskProjectAccessDto::decl(&config),
        milkdrift_control_protocol::projects::ProjectPreviewRequest::decl(&config),
        AdditionalImpactsDto::decl(&config),
        WorkflowOperationDto::decl(&config),
        WorkflowDecisionDto::decl(&config),
        ProtectedCheckDto::decl(&config),
        DependencyPredicateDto::decl(&config),
        DirectionPreviewRequest::decl(&config),
        DirectionImpactDto::decl(&config),
        DirectionEvidenceDto::decl(&config),
        DirectionPreviewDto::decl(&config),
        CheckApprovalDto::decl(&config),
        ReviewedChangeDto::decl(&config),
        DirectionDto::decl(&config),
        RecentAcceptanceDto::decl(&config),
        AssessmentDecisionDto::decl(&config),
        AssessmentDto::decl(&config),
        WorkflowReviewDto::decl(&config),
        InputValue::decl(&config),
        InputBinding::decl(&config),
        TaskCapability::decl(&config),
        TaskInputSlotDto::decl(&config),
        TaskOutputPortDto::decl(&config),
        TaskCapabilityAuthoringDto::decl(&config),
        TaskFilesystemRootDto::decl(&config),
        TaskPublishedOutputDto::decl(&config),
        TaskSuppliedInputDto::decl(&config),
        PathAccess::decl(&config),
        TaskOutputDeclarationDto::decl(&config),
        TaskBindingRedirectDto::decl(&config),
        TaskActionPolicyDto::decl(&config),
        TaskToolDto::decl(&config),
        TaskDefinitionDto::decl(&config),
        NewTaskDto::decl(&config),
        WorkflowLimitsDto::decl(&config),
        WorkflowAccountDto::decl(&config),
        WorkflowGrantDto::decl(&config),
        WorkflowRenewalDto::decl(&config),
        WorkflowRenewalReceiptDto::decl(&config),
        CreateWorkflowRequest::decl(&config),
        TaskChangeDto::decl(&config),
        ChangeWorkflowRequest::decl(&config),
        WorkflowReceipt::decl(&config),
        WorkflowReceiptQuery::decl(&config),
        TaskStateDto::decl(&config),
        milkdrift_control_protocol::tasks::ProjectWorkerDto::decl(&config),
        TaskResultDto::decl(&config),
        FrozenInputDto::decl(&config),
        FrozenTaskDto::decl(&config),
        PeerRecoveryDto::decl(&config),
        TaskReadDto::decl(&config),
        TaskSummaryDto::decl(&config),
        WorkflowSearchMatchDto::decl(&config),
        WorkflowSummaryDto::decl(&config),
        ModelAdmissionDto::decl(&config),
        WorkflowPauseDto::decl(&config),
        WorkflowLoadDto::decl(&config),
        WorkflowWaitsDto::decl(&config),
        WorkflowCapacityDto::decl(&config),
        StorageCapacityDto::decl(&config),
        StorageAmountsDto::decl(&config),
        IncreaseStorageRequest::decl(&config),
        StorageIncreaseReceipt::decl(&config),
        RetentionPreviewRequest::decl(&config),
        RetentionPreviewDto::decl(&config),
        SetRetentionRequest::decl(&config),
        RetentionReceipt::decl(&config),
        HostCapacityDto::decl(&config),
        WorkflowReadDto::decl(&config),
        WorkflowPageDto::decl(&config),
        TaskSessionDto::decl(&config),
        DaemonMetadataDto::decl(&config),
        RenameDaemonRequest::decl(&config),
        RenameDaemonReceipt::decl(&config),
        TaskUploadRequest::decl(&config),
        TaskUploadReceipt::decl(&config),
    ];
    let mut output = String::from(
        "// Generated by cargo run -p milkdrift-control-protocol --example export_web --features web-codegen.\n// Edit the owning Rust DTOs, then regenerate.\n",
    );
    output.push_str(&format!(
        "export const PROTOCOL = {{ major: {}, minor: {} }} as const;\n",
        milkdrift_control_protocol::ProtocolVersion::CURRENT.major,
        milkdrift_control_protocol::ProtocolVersion::CURRENT.minor
    ));
    for declaration in declarations {
        output.push_str("export ");
        output.push_str(&declaration);
        output.push('\n');
    }
    output.push_str("\nexport function decodeResponse<T>(body: unknown): T {\n  if (typeof body !== 'object' || body === null) throw new Error('Invalid daemon response');\n  const envelope = body as { protocol?: { major?: number; minor?: number }; value?: unknown };\n  if (envelope.protocol?.major !== PROTOCOL.major || envelope.protocol?.minor !== PROTOCOL.minor) {\n    const received = envelope.protocol;\n    const version = Number.isSafeInteger(received?.major) && Number.isSafeInteger(received?.minor) ? `Daemon ${received?.major}.${received?.minor}.` : 'Unknown daemon version.';\n    throw new Error(`Incompatible daemon protocol. ${version} This tab requires ${PROTOCOL.major}.${PROTOCOL.minor}. Reload the app before reconnecting. If this persists, check that the app and daemon versions match.`);\n  }\n  if (!('value' in envelope)) throw new Error('Invalid daemon response. Missing value.');\n  return envelope.value as T;\n}\n");
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../apps/web/src/lib/protocol.generated.ts");
    std::fs::create_dir_all(path.parent().ok_or("generated output has no parent")?)?;
    let normalized = output
        .lines()
        .map(str::trim_end)
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(path, format!("{normalized}\n"))?;
    Ok(())
}
