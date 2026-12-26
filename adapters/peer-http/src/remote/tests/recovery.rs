use super::*;
use milkdrift_capability::{InputReference, InvocationValueReference};
use milkdrift_workspace::{
    ArtifactId, ArtifactMetadata, ArtifactProvenance, ArtifactReference, ArtifactRetention,
    ArtifactSensitivity, CausalId, CausalReference, ContentDigest, MediaType,
};

struct NoBindingOwner;

impl AdapterReporter for NoBindingOwner {
    fn invocation(&self, _event: InvocationEvent) -> Result<(), AdapterError> {
        Err(AdapterError::external_failure("unexpected report"))
    }

    fn heartbeat(&self) -> Result<(), AdapterError> {
        Err(AdapterError::external_failure(
            "unexpected staging or submission",
        ))
    }
}

#[test]
fn failed_handoff_forbids_staging_even_a_prepared_input() -> Result<(), Box<dyn std::error::Error>>
{
    let fixture = remote_case(ConformanceScenario::Lifecycle)?;
    let bytes = b"private input".to_vec();
    let metadata = ArtifactMetadata::new(
        ArtifactReference::new(
            ArtifactId::new("prepared-source")?,
            ContentDigest::for_bytes(&bytes),
            MediaType::new("text/plain")?,
            bytes.len() as u64,
        ),
        ArtifactSensitivity::Restricted,
        ArtifactRetention::WhileReferenced,
        ArtifactProvenance::new(
            CausalReference::External {
                source: CausalId::new("prepared-input")?,
            },
            Vec::new(),
        )?,
    )?;
    let request = InvocationRequest::new(
        fixture.request.invocation().clone(),
        fixture.request.capability().clone(),
        fixture.request.operation().clone(),
        fixture.request.provider_profile().cloned(),
        None,
        vec![InputReference::new(
            "source",
            InvocationValueReference::Artifact {
                reference: milkdrift_capability::ArtifactReference::new(
                    metadata.reference().artifact().as_str(),
                    metadata.reference().digest().to_hex(),
                    Some("text/plain".to_owned()),
                    Some(bytes.len() as u64),
                )?,
            },
        )?],
        BTreeMap::new(),
    )?;
    let selection =
        ResolvedCapabilitySnapshot::from_descriptor(&fixture.descriptor, request.operation())?;
    let invocation = AdapterInvocation::with_context(&selection, &request, &fixture.context);
    fixture.adapter.start()?;
    let error = fixture
        .adapter
        .execute_prepared(
            &invocation,
            &NoBindingOwner,
            vec![inputs::PreparedInput { metadata, bytes }],
        )
        .err()
        .ok_or("unacknowledged input entered")?;
    assert!(error.summary().contains("binding"), "{error}");
    Ok(())
}
