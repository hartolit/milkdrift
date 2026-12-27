//! Prepare a first workflow daemon from one reviewed endpoint profile.
use std::{
    collections::BTreeSet,
    fs,
    io::Write as _,
    path::{Path, PathBuf},
};

use milkdrift_authority::{CapabilityAuthorityScopeBuilder, NetworkScope};
use milkdrift_capability::CapabilityId;
use milkdrift_daemon::{DaemonConfig, ModelProfileConfig, SecretSourceConfig};
use milkdrift_model_provider::{
    BillingTerms, EndpointProfile, ModelTokenLimits, descriptor_for_profile,
};

#[derive(clap::Args)]
pub(super) struct Arguments {
    /// Reviewed endpoint profile, including billing and token enforcement.
    #[arg(long)]
    profile: PathBuf,
    /// New daemon TOML in the directory that should own its fresh data store.
    #[arg(long)]
    output: PathBuf,
    /// Maximum minor currency units permitted per call. Defaults to zero.
    #[arg(long, default_value_t = 0)]
    max_cost_minor: u64,
}

pub(super) fn run(args: Arguments) -> Result<(), Box<dyn std::error::Error>> {
    let parent = args
        .output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()?;
    let profile_path = args.profile.canonicalize()?;
    let profile = EndpointProfile::load(&profile_path)?;
    let required = profile.execution_requirements()?;
    let ModelTokenLimits::ByteBpe {
        maximum_output_tokens,
        ..
    } = profile.token_limits()
    else {
        return Err("Supply a supported token counting and output enforcement contract.".into());
    };
    if *maximum_output_tokens < milkdrift_runtime::TASK_MODEL_OUTPUT_UNITS {
        return Err(format!("Ordinary tasks request {} output units. Choose a model profile that supports this request.", milkdrift_runtime::TASK_MODEL_OUTPUT_UNITS).into());
    }
    let cost = match profile.billing() {
        BillingTerms::Unknown => return Err("Declare the billing contract in the model profile before configuring a workflow daemon.".into()),
        BillingTerms::Unbilled { .. } => 0,
        BillingTerms::TextTariff { .. } => required.budget.cost_minor.ok_or("The profile has no enforceable per-call cost bound.")?,
    };
    if cost > args.max_cost_minor {
        return Err(format!("This profile requires a per-call allowance of {cost} minor currency units. Review its tariff and choose --max-cost-minor.").into());
    }
    let mut config: DaemonConfig =
        toml::from_str(include_str!("../../../examples/operator/daemon.toml"))?;
    if args.output.file_name() == config.data_root.file_name() {
        return Err("Choose a configuration filename distinct from the data directory.".into());
    }
    match fs::symlink_metadata(parent.join(&config.data_root)) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(err.into()),
        Ok(_) => return Err("The directory already contains a data store. Choose a fresh directory for this first daemon.".into()),
    }
    let id = CapabilityId::new(profile.identity().as_str())?;
    let descriptor = descriptor_for_profile(id.clone(), &profile)?;
    let (operation, contract) = descriptor
        .operations()
        .first_key_value()
        .ok_or("model operation missing")?;
    let scope = CapabilityAuthorityScopeBuilder::new(contract.side_effect())
        .only_capabilities(BTreeSet::from([id.clone()]))?
        .only_categories(BTreeSet::from([descriptor.category().clone()]))?
        .only_operations(BTreeSet::from([operation.clone()]))?
        .only_provider_profiles(BTreeSet::from([profile.identity().clone()]))?
        .only_localities(BTreeSet::from([descriptor.locality()]))?;
    let actor = config
        .actors
        .first_mut()
        .ok_or("operator missing from the first-daemon template")?;
    actor.authority.resources.capability = if descriptor.trust_zones().is_empty() {
        scope
    } else {
        scope.only_trust_zones(descriptor.trust_zones().clone())?
    }
    .build();
    actor.authority.resources.network =
        NetworkScope::new(required.network_profiles, required.network_destinations)?;
    for secret in &required.secrets {
        if config.secret_sources.contains_key(secret.as_str()) {
            return Err("Give the provider credential its own secret reference, separate from the daemon login.".into());
        }
        config.secret_sources.insert(
            secret.as_str().to_owned(),
            SecretSourceConfig::Environment {
                variable: "MILKDRIFT_PROVIDER_TOKEN".into(),
            },
        );
    }
    let provider_credential = !required.secrets.is_empty();
    actor.authority.resources.secrets = required.secrets;
    actor.authority.budget.cost_minor = Some(args.max_cost_minor);
    actor.authority.budget.duration_ms = actor
        .authority
        .budget
        .duration_ms
        .max(required.budget.duration_ms);
    actor.authority.budget.artifact_bytes = actor
        .authority
        .budget
        .artifact_bytes
        .max(required.budget.artifact_bytes);
    actor.authority.budget.units = actor.authority.budget.units.max(required.budget.units);
    config.adapters.model_profiles.push(ModelProfileConfig {
        capability_id: id.as_str().into(),
        profile: profile_path,
    });
    let text = toml::to_string_pretty(&config)?;
    config.validate(&parent)?;
    let mut staged = tempfile::NamedTempFile::new_in(&parent)?;
    staged.write_all(text.as_bytes())?;
    staged.as_file().sync_all()?;
    staged.persist_noclobber(&args.output)?;
    let mut stdout = std::io::stdout().lock();
    writeln!(
        stdout,
        "Wrote {:?} for model {}. Set MILKDRIFT_TOKEN to your private daemon login.",
        args.output,
        id.as_str()
    )?;
    if provider_credential {
        writeln!(
            stdout,
            "Set MILKDRIFT_PROVIDER_TOKEN to the provider credential on the daemon host."
        )?;
    }
    writeln!(
        stdout,
        "Start milkdrift-daemon --config {:?}, then submit work with milkdrift workflow start.",
        args.output
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn checks_accounting_and_publishes_only_a_fresh_configuration()
    -> Result<(), Box<dyn std::error::Error>> {
        let directory = tempfile::tempdir()?;
        let source = directory.path().join("model.json");
        let output = directory.path().join("daemon.toml");
        let setup = || {
            run(Arguments {
                profile: source.clone(),
                output: output.clone(),
                max_cost_minor: 0,
            })
        };
        let mut profile: serde_json::Value = serde_json::from_slice(include_bytes!(
            "../../../examples/local-model/openai-compatible-loopback.example.json"
        ))?;
        fs::write(&source, serde_json::to_vec(&profile)?)?;
        assert!(setup().is_err());
        assert!(!output.exists());
        *profile
            .get_mut("billing")
            .ok_or("fixture billing missing")? =
            json!({"type":"unbilled","source":"controlled fixture"});
        *profile
            .get_mut("token_limits")
            .ok_or("fixture token limits missing")? = json!({"type":"byte_bpe","maximum_input_tokens":65536,"maximum_output_tokens":4096,
            "template_tokens_per_message":64,"template_tokens_per_request":128,"output_control":"max_tokens","source":"controlled fixture"});
        let mut unsupported = profile.clone();
        unsupported
            .get_mut("features")
            .and_then(serde_json::Value::as_array_mut)
            .ok_or("fixture features missing")?
            .push(json!("files"));
        fs::write(&source, serde_json::to_vec(&unsupported)?)?;
        assert!(setup().is_err());
        assert!(!output.exists());
        fs::write(&source, serde_json::to_vec(&profile)?)?;
        fs::create_dir(directory.path().join("data"))?;
        assert!(setup().is_err());
        fs::remove_dir(directory.path().join("data"))?;
        setup()?;
        DaemonConfig::load(&output)?;
        let saved = fs::read(&output)?;
        assert!(setup().is_err());
        assert_eq!(fs::read(&output)?, saved);
        Ok(())
    }
}
