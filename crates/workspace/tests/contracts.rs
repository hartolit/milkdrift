//! Integration evidence for durable workspace contracts and hostile input.

use milkdrift_capability::InvocationId;
use milkdrift_capability::{
    ArtifactReference as InvocationArtifactReference, InputReference, InvocationValueReference,
    MAX_DURABLE_REFERENCE_BYTES,
};
use milkdrift_workspace::{
    ArtifactId, ArtifactMetadata, ArtifactProvenance, ArtifactReference, ArtifactRetention,
    ArtifactSensitivity, CausalId, CausalReference, ContentDigest, MAX_EXTENDED_ID_BYTES,
    MAX_MEDIA_TYPE_BYTES, MediaType, RunId, ScopeReference, ValueVersion, WorkspaceBudget,
    WorkspaceError, WorkspaceUsage,
};
use proptest::prelude::*;
use serde_json::json;

#[test]
fn authenticated_foreign_causes_retain_exact_facts_and_refuse_excessive_depth()
-> Result<(), Box<dyn std::error::Error>> {
    let original = CausalReference::Invocation {
        invocation: InvocationId::new("foreign-call")?,
    };
    let mut cause = original.clone();
    for depth in 1..=4 {
        cause = CausalReference::PeerClaim {
            peer: milkdrift_capability::PeerId::new(format!("host-{depth}"))?,
            reference: Box::new(cause),
        };
        let provenance = ArtifactProvenance::new(cause.clone(), vec![original.clone()])?;
        let roundtrip: ArtifactProvenance =
            serde_json::from_slice(&serde_json::to_vec(&provenance)?)?;
        assert_eq!(roundtrip, provenance);
    }
    let excessive = CausalReference::PeerClaim {
        peer: milkdrift_capability::PeerId::new("host-5")?,
        reference: Box::new(cause),
    };
    assert!(ArtifactProvenance::new(excessive.clone(), vec![]).is_err());
    assert!(ArtifactProvenance::new(original.clone(), vec![excessive.clone()]).is_err());
    assert!(
        serde_json::from_value::<ArtifactProvenance>(json!({
            "producer": original, "causes": [excessive],
        }))
        .is_err()
    );
    Ok(())
}

fn artifact(content: &[u8]) -> Result<ArtifactMetadata, Box<dyn std::error::Error>> {
    let size = u64::try_from(content.len())?;
    let reference = ArtifactReference::new(
        ArtifactId::new("artifact/report")?,
        ContentDigest::for_bytes(content),
        MediaType::new("Application/JSON")?,
        size,
    );
    let provenance = ArtifactProvenance::new(
        CausalReference::Invocation {
            invocation: InvocationId::new("invocation-7")?,
        },
        vec![CausalReference::External {
            source: CausalId::new("import/source-1")?,
        }],
    )?;
    Ok(ArtifactMetadata::new(
        reference,
        ArtifactSensitivity::Restricted,
        ArtifactRetention::WhileReferenced,
        provenance,
    )?)
}

#[test]
fn artifacts_have_exact_content_facts_and_default_deny_export()
-> Result<(), Box<dyn std::error::Error>> {
    let content = br#"{"result":42}"#;
    let metadata = artifact(content)?;
    assert!(metadata.verifies(content));
    assert!(!metadata.verifies(br#"{"result":41}"#));
    assert_eq!(
        metadata.reference().media_type().as_str(),
        "application/json"
    );
    assert!(!metadata.sensitivity().permits_unauthorized_export());

    let mut wire = serde_json::to_value(&metadata)?;
    let object = wire
        .as_object_mut()
        .ok_or("metadata must encode as an object")?;
    object.remove("sensitivity");
    let defaulted: ArtifactMetadata = serde_json::from_value(wire)?;
    assert_eq!(defaulted.sensitivity(), ArtifactSensitivity::Restricted);

    let upper_digest = json!({
        "artifact": "artifact/report",
        "digest": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "media_type": "application/json",
        "size_bytes": 1
    });
    assert!(serde_json::from_value::<ArtifactReference>(upper_digest).is_err());
    assert!(MediaType::new("text/plain; charset=utf-8").is_err());
    assert!(MediaType::new("*/json").is_err());
    Ok(())
}

#[test]
fn provenance_is_bounded_unique_and_not_directly_self_referential()
-> Result<(), Box<dyn std::error::Error>> {
    let metadata = artifact(b"hello")?;
    let cause = CausalReference::External {
        source: CausalId::new("source")?,
    };
    assert!(ArtifactProvenance::new(cause.clone(), vec![cause.clone(), cause]).is_err());

    let self_reference = metadata.reference().clone();
    let self_provenance = ArtifactProvenance::new(
        CausalReference::Artifact {
            reference: self_reference.clone(),
        },
        Vec::new(),
    )?;
    assert!(
        ArtifactMetadata::new(
            self_reference,
            ArtifactSensitivity::Public,
            ArtifactRetention::Indefinite,
            self_provenance,
        )
        .is_err()
    );

    let causes: Vec<_> = (0..129)
        .map(|index| {
            Ok(CausalReference::External {
                source: CausalId::new(format!("source-{index}"))?,
            })
        })
        .collect::<Result<_, WorkspaceError>>()?;
    assert!(
        ArtifactProvenance::new(
            CausalReference::External {
                source: CausalId::new("producer")?,
            },
            causes,
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn budgets_apply_artifact_limits_without_wrapping() -> Result<(), Box<dyn std::error::Error>> {
    let artifact = artifact(b"12345")?;
    let budget = WorkspaceBudget::new(1, 5, 5)?;
    let after = budget.admit_artifact(&WorkspaceUsage::EMPTY, &artifact)?;
    assert_eq!(after.artifacts(), 1);
    assert_eq!(after.artifact_bytes(), 5);
    assert!(budget.admit_artifact(&after, &artifact).is_err());
    assert!(
        WorkspaceBudget::new(2, 4, 10)?
            .admit_artifact(&WorkspaceUsage::EMPTY, &artifact)
            .is_err()
    );
    assert!(WorkspaceBudget::new(1, 6, 5).is_err());
    let maximum = WorkspaceBudget::new(u64::MAX, u64::MAX, u64::MAX)?;
    assert!(matches!(
        maximum.admit_artifact(&WorkspaceUsage::new(u64::MAX, 0), &artifact),
        Err(WorkspaceError::AccountingOverflow("artifact count"))
    ));
    assert!(matches!(
        maximum.admit_artifact(&WorkspaceUsage::new(0, u64::MAX), &artifact),
        Err(WorkspaceError::AccountingOverflow("artifact bytes"))
    ));
    Ok(())
}

#[test]
fn supported_accounting_envelopes_preserve_exact_bytes() -> Result<(), Box<dyn std::error::Error>> {
    let budget_bytes = r#"{"max_value_versions":7,"max_inline_bytes_per_value":64,"max_total_inline_bytes":100,"max_artifacts":4,"max_bytes_per_artifact":5,"max_total_artifact_bytes":20}"#;
    let usage_bytes = r#"{"value_versions":2,"inline_bytes":3,"artifacts":4,"artifact_bytes":5}"#;
    let budget: WorkspaceBudget = serde_json::from_str(budget_bytes)?;
    let usage: WorkspaceUsage = serde_json::from_str(usage_bytes)?;
    budget.validate_usage(&usage)?;
    assert_eq!(serde_json::to_string(&budget)?, budget_bytes);
    assert_eq!(serde_json::to_string(&usage)?, usage_bytes);
    assert!(usage.covers(WorkspaceUsage::EMPTY));
    assert!(!WorkspaceUsage::new(4, 5).covers(usage));
    assert_eq!(
        serde_json::to_value(WorkspaceBudget::new(4, 5, 20)?)?,
        json!({
            "max_value_versions":0, "max_inline_bytes_per_value":0, "max_total_inline_bytes":0,
            "max_artifacts":4, "max_bytes_per_artifact":5, "max_total_artifact_bytes":20,
        })
    );
    let invalid = budget_bytes.replace(
        "\"max_inline_bytes_per_value\":64",
        "\"max_inline_bytes_per_value\":101",
    );
    assert!(serde_json::from_str::<WorkspaceBudget>(&invalid).is_err());
    Ok(())
}

#[test]
fn unknown_fields_and_oversized_identities_do_not_deserialize()
-> Result<(), Box<dyn std::error::Error>> {
    let unknown_scope_field = json!({
        "run": "run-1",
        "scope": "root",
        "surprise": true
    });
    assert!(serde_json::from_value::<ScopeReference>(unknown_scope_field).is_err());
    assert!(RunId::new("x".repeat(129)).is_err());
    assert!(ValueVersion::new(0).is_err());
    Ok(())
}

#[test]
fn maximum_artifact_references_fit_capability_inputs() -> Result<(), Box<dyn std::error::Error>> {
    let media_type = format!("a/{}", "b".repeat(MAX_MEDIA_TYPE_BYTES - 2));
    let artifact = ArtifactReference::new(
        ArtifactId::new("a".repeat(MAX_EXTENDED_ID_BYTES))?,
        ContentDigest::for_bytes(b"maximum-reference"),
        MediaType::new(&media_type)?,
        u64::MAX,
    );
    let encoded = serde_json::to_string(&artifact)?;
    assert!(encoded.len() <= MAX_DURABLE_REFERENCE_BYTES);
    InputReference::new(
        "artifact",
        InvocationValueReference::Artifact {
            reference: InvocationArtifactReference::new(
                artifact.artifact().as_str(),
                artifact.digest().to_hex(),
                Some(media_type),
                Some(artifact.size_bytes()),
            )?,
        },
    )?;
    Ok(())
}

proptest! {
    #[test]
    fn arbitrary_identity_text_never_bypasses_validation(text in ".{0,300}") {
        if let Ok(identity) = RunId::new(text) {
            prop_assert!(!identity.as_str().is_empty());
            prop_assert!(identity.as_str().len() <= 128);
            prop_assert!(identity.as_str().is_ascii());
            prop_assert!(identity.as_str().as_bytes().first().is_some_and(u8::is_ascii_alphanumeric));
        }
    }

    #[test]
    fn digest_wire_form_round_trips(bytes in proptest::collection::vec(any::<u8>(), 0..4096)) {
        let digest = ContentDigest::for_bytes(&bytes);
        let text = digest.to_string();
        prop_assert_eq!(text.len(), 64);
        prop_assert_eq!(ContentDigest::from_hex(&text)?, digest);
    }
}
