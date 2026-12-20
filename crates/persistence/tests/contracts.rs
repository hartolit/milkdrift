//! Contracts retained by task persistence and independent host boundaries.
use milkdrift_persistence::{
    ArtifactPublicationId, ArtifactStore, BoundedDetail, NativePathClaimStore, PageSize,
    WorkflowInputBinding, WorkflowInputPosition, WorkflowStore,
};

#[test]
fn supplied_values_preserve_absence_and_check_names_and_captured_bytes()
-> Result<(), Box<dyn std::error::Error>> {
    use milkdrift_blueprint::{MAX_WORKFLOW_INPUT_NAME_BYTES, TaskInputValue};
    let mut binding = WorkflowInputBinding {
        name: "é".repeat(MAX_WORKFLOW_INPUT_NAME_BYTES / 2),
        value: TaskInputValue::Absent,
    };
    binding.validate()?;
    let bytes = serde_json::to_vec(&binding)?;
    assert_eq!(
        serde_json::from_slice::<WorkflowInputBinding>(&bytes)?,
        binding
    );
    binding.name.push('x');
    assert!(binding.validate().is_err());
    binding.name.clear();
    assert!(binding.validate().is_err());
    binding.name = "brief".into();
    binding.value = TaskInputValue::TextFile {
        name: "brief.txt".into(),
        text: "changed".into(),
        digest: "wrong".into(),
        source_artifact: None,
    };
    assert!(binding.validate().is_err());
    // Missing cutover evidence cannot default to a known acceptance.
    assert!(
        serde_json::from_str::<WorkflowInputPosition>(r#"{"generation":1,"ordinal":0}"#).is_err()
    );
    Ok(())
}
#[test]
fn identity_text_and_page_bounds_are_enforced() {
    assert!(ArtifactPublicationId::new("").is_err());
    assert!(ArtifactPublicationId::new("unsafe identity").is_err());
    assert!(ArtifactPublicationId::new("x".repeat(193)).is_err());
    assert!(BoundedDetail::new("contains\ncontrol").is_err());
    assert!(BoundedDetail::new("é".repeat(2_048)).is_ok());
    assert!(BoundedDetail::new("é".repeat(2_049)).is_err());
    assert!(PageSize::new(0).is_err());
    assert!(PageSize::new(1_001).is_err());
}
#[test]
fn persistence_ports_are_object_safe() {
    fn ports(_: &dyn WorkflowStore, _: &dyn ArtifactStore, _: &dyn NativePathClaimStore) {}
    let _ = ports;
}
