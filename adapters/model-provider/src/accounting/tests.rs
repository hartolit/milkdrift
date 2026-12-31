use super::*;
use serde_json::json;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

fn profile(billing: Value) -> TestResult<EndpointProfile> {
    let mut value: Value = serde_json::from_str(include_str!(
        "../../../../examples/local-model/openai-compatible-loopback.example.json"
    ))?;
    let fields = value.as_object_mut().ok_or("profile object absent")?;
    fields.insert("billing".to_owned(), billing);
    fields.insert("token_limits".to_owned(), json!({"type":"byte_bpe", "template_tokens_per_message":32,
        "template_tokens_per_request":64, "maximum_input_tokens":10000, "maximum_output_tokens":128,
        "output_control":"max_tokens", "source":"controlled byte-BPE/template fixture v1; all generation capped"}));
    Ok(serde_json::from_value(value)?)
}

fn wire() -> Value {
    json!({"model":"fixture", "messages":[{"role":"system","content":"context"},{"role":"user","content":"é🦀"}],
        "stream":false, "max_tokens":100})
}

fn tariff() -> Value {
    json!({"type":"text_tariff","currency":"EUR","input_micros_per_million":1,
        "cached_input_micros_per_million":2,"output_micros_per_million":3,"source":"fixture tariff v1; text tokens only"})
}

#[test]
fn request_byte_budget_matches_the_last_admissible_utf8_byte() -> TestResult {
    let profile = profile(tariff())?;
    assert_eq!(profile.request_byte_budget(2)?, 9_872);
    assert_eq!(profile.request_byte_budget(3)?, 9_840);
    assert_eq!(profile.request_byte_budget(311)?, 0);

    let mut wire = wire();
    let padding = 9_872_usize
        .checked_sub(serde_json::to_vec(&wire)?.len())
        .ok_or("fixture too large")?;
    let content = wire
        .pointer_mut("/messages/1/content")
        .ok_or("missing user content")?;
    let mut text = content.as_str().ok_or("missing text")?.to_owned();
    text.push_str(&"x".repeat(padding));
    *content = json!(text);
    let bytes = serde_json::to_vec(&wire)?;
    assert_eq!(bytes.len(), 9_872);
    assert_eq!(
        profile.prepared_envelope(&wire, &bytes)?.input_units(),
        &AdmissionBound::Bounded(10_000)
    );
    text.push('x');
    *wire
        .pointer_mut("/messages/1/content")
        .ok_or("missing user content")? = json!(text);
    assert!(
        profile
            .prepared_envelope(&wire, &serde_json::to_vec(&wire)?)
            .is_err()
    );
    Ok(())
}

#[test]
fn request_byte_budget_respects_the_body_limit_even_without_a_token_contract() -> TestResult {
    let mut config = serde_json::to_value(profile(json!({"type":"unknown"}))?)?;
    *config
        .pointer_mut("/limits/max_request_bytes")
        .ok_or("missing request limit")? = json!(1_024);
    let bounded: EndpointProfile = serde_json::from_value(config.clone())?;
    assert_eq!(bounded.request_byte_budget(2)?, 1_024);
    *config
        .get_mut("token_limits")
        .ok_or("missing token limits")? = json!({"type":"unknown"});
    let unknown: EndpointProfile = serde_json::from_value(config)?;
    assert_eq!(unknown.request_byte_budget(311)?, 1_024);
    let wire = wire();
    assert!(
        unknown
            .prepared_envelope(&wire, &serde_json::to_vec(&wire)?)?
            .input_units()
            .is_unknown()
    );
    Ok(())
}

#[test]
fn request_byte_budget_and_admission_refuse_template_overflow() -> TestResult {
    let wire = wire();
    let bytes = serde_json::to_vec(&wire)?;
    for field in ["template_tokens_per_message", "template_tokens_per_request"] {
        let mut config = serde_json::to_value(profile(tariff())?)?;
        *config
            .get_mut("token_limits")
            .and_then(|terms| terms.get_mut(field))
            .ok_or("missing overhead")? = json!(u64::MAX);
        let profile: EndpointProfile = serde_json::from_value(config)?;
        assert!(profile.request_byte_budget(2).is_err());
        assert!(profile.prepared_envelope(&wire, &bytes).is_err());
    }
    Ok(())
}

#[test]
fn whole_request_bound_includes_utf8_context_and_template_and_rejects_undermining_options()
-> TestResult {
    let profile = profile(json!({"type":"unbilled","source":"operator fixture declaration v1"}))?;
    let wire = wire();
    let bytes = serde_json::to_vec(&wire)?;
    let envelope = profile.prepared_envelope(&wire, &bytes)?;
    assert_eq!(
        envelope.input_units(),
        &AdmissionBound::Bounded(bytes.len() as u64 + 128)
    );
    assert_eq!(envelope.output_units(), &AdmissionBound::Bounded(100));
    assert_eq!(envelope.monetary_cost(), &AdmissionBound::NotApplicable);
    assert_eq!(profile.authority_cost_minor()?, None);
    for (key, value) in [
        ("n", json!(2)),
        ("max_completion_tokens", json!(1000)),
        ("tools", json!([])),
        ("reasoning_effort", json!("high")),
        ("max_tokens", json!(129)),
        ("response_format", json!({})),
    ] {
        let mut hostile = wire.clone();
        hostile
            .as_object_mut()
            .ok_or("wire object absent")?
            .insert(key.to_owned(), value);
        assert!(
            profile
                .prepared_envelope(&hostile, &serde_json::to_vec(&hostile)?)
                .is_err(),
            "{key}"
        );
    }
    let mut expanded = wire;
    *expanded
        .pointer_mut("/messages/0/content")
        .ok_or("message content absent")? = json!("evidence".repeat(2000));
    assert!(
        profile
            .prepared_envelope(&expanded, &serde_json::to_vec(&expanded)?)
            .is_err()
    );
    Ok(())
}

#[test]
fn explicit_reasoning_none_preserves_the_frozen_total_generation_bound() -> TestResult {
    let profile = profile(json!({"type":"unbilled","source":"operator fixture declaration v1"}))?;
    let mut wire = wire();
    wire.as_object_mut()
        .ok_or("wire object absent")?
        .insert("reasoning_effort".to_owned(), json!("none"));
    let bytes = serde_json::to_vec(&wire)?;
    let envelope = profile.prepared_envelope(&wire, &bytes)?;
    assert_eq!(
        envelope.input_units(),
        &AdmissionBound::Bounded(bytes.len() as u64 + 128)
    );
    assert_eq!(envelope.output_units(), &AdmissionBound::Bounded(100));
    for invalid in [
        json!("low"),
        json!("high"),
        json!("disabled"),
        json!(0),
        json!(null),
    ] {
        *wire
            .get_mut("reasoning_effort")
            .ok_or("reasoning effort absent")? = invalid;
        assert!(
            profile
                .prepared_envelope(&wire, &serde_json::to_vec(&wire)?)
                .is_err()
        );
    }
    Ok(())
}

#[test]
fn tariff_uses_exact_currency_conservative_rounding_and_checked_arithmetic() -> TestResult {
    let profile = profile(tariff())?;
    let wire = wire();
    let envelope = profile.prepared_envelope(&wire, &serde_json::to_vec(&wire)?)?;
    let bound = envelope.monetary_cost().bounded().ok_or("cost missing")?;
    assert_eq!(bound.currency(), "EUR");
    assert_eq!(bound.maximum_micros(), 1);
    assert_eq!(profile.authority_cost_minor()?, Some(1));
    assert_eq!(charge(&[(1, 1), (1, 1)])?, 1);
    assert_eq!(charge(&[(1_000_000, 1)])?, 1);
    assert_eq!(charge(&[(1_000_001, 1)])?, 2);
    assert!(charge(&[(u64::MAX, u64::MAX)]).is_err());
    assert!(charge(&[(u64::MAX, u64::MAX), (u64::MAX, u64::MAX)]).is_err());
    Ok(())
}

#[test]
fn unbilled_and_calculated_usage_keep_provider_evidence_distinct_and_conflicts_unsettled()
-> TestResult {
    let local = profile(json!({"type":"unbilled","source":"operator fixture v1"}))?;
    let billed = profile(tariff())?;
    let response = |usage| {
        ModelResponse::new(
            "done".to_owned(),
            None,
            vec![],
            milkdrift_model::FinishReason::Stop,
            usage,
            std::collections::BTreeMap::new(),
        )
    };
    let usage = Usage {
        input_units: Some(100),
        output_units: Some(10),
        cached_input_units: Some(20),
        cost_micros: None,
        currency: None,
    };
    assert_eq!(local.accounted_usage(&response(usage.clone())?)?, usage);
    let observed = response(usage.clone())?;
    let accounted = billed.accounted_usage(&observed)?;
    assert_eq!(accounted.cost_micros, Some(1));
    assert_eq!(accounted.currency.as_deref(), Some("EUR"));
    assert_eq!(observed.usage().cost_micros, None);
    for (cost, currency) in [(Some(1), Some("USD")), (Some(2), Some("EUR"))] {
        let mut conflict = usage.clone();
        conflict.cost_micros = cost;
        conflict.currency = currency.map(str::to_owned);
        assert!(
            billed
                .accounted_usage(&response(conflict.clone())?)
                .is_err()
        );
        assert!(local.accounted_usage(&response(conflict)?).is_err());
    }
    let mut missing = usage;
    missing.cached_input_units = None;
    assert!(billed.accounted_usage(&response(missing)?).is_err());
    Ok(())
}

#[test]
fn old_missing_and_invalid_contracts_never_become_unbilled() -> TestResult {
    let original = serde_json::to_value(profile(json!({"type":"unknown"}))?)?;
    for (key, value) in [
        ("schema_version", json!(1)),
        ("billing", json!(null)),
        ("billing", json!({"type":"unbilled","source":""})),
        ("billing", json!({"type":"text_tariff","currency":"USD"})),
    ] {
        let mut invalid = original.clone();
        invalid
            .as_object_mut()
            .ok_or("profile object absent")?
            .insert(key.to_owned(), value);
        assert!(EndpointProfile::from_json(&serde_json::to_vec(&invalid)?).is_err());
    }
    let unknown: EndpointProfile = serde_json::from_value(original)?;
    assert_eq!(unknown.authority_cost_minor()?, None);
    let wire = wire();
    assert!(
        unknown
            .prepared_envelope(&wire, &serde_json::to_vec(&wire)?)?
            .monetary_cost()
            .is_unknown()
    );
    Ok(())
}
