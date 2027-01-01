//! `execution.capsule`: how and where a disposable computer is started.

use super::ConfigError;
use super::read::Section;
use crate::yaml::Value;

/// The only environment variable that may hold a Capsule's guest token.
pub const GUEST_TOKEN_ENV: &str = "ARGUS_CAPSULE_GUEST_TOKEN";

/// Settings of `execution.capsule`. They are checked further when a Capsule starts.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct CapsuleConfig {
    /// File that describes a provisioned environment.
    pub environment_definition: String,
    /// Folder of finished images.
    pub image_cache_root: String,
    /// Folder of the evidence about finished images.
    pub provisioning_evidence_root: String,
    /// `vhdx` or `qcow2`; empty means the provider's own.
    pub image_format: String,
    /// Folder of the records about running Capsules.
    pub control_root: String,
    /// `isolated` or `shared_user`.
    pub default_execution_mode: String,
    /// Modes that a run may use.
    pub allowed_execution_modes: Vec<String>,
    /// Whether the model may ask for another mode.
    pub allow_llm_mode_change: bool,
    /// Whether a person may connect to a Capsule kept after a failure.
    pub failure_allow_reconnect: bool,
    /// Whether the model may.
    pub failure_allow_llm_reconnect: bool,
    /// `hyperv`, `libvirt` or `auto`.
    pub provider: String,
    /// `windows`, `linux` or `auto`.
    pub guest_os: String,
    /// Disk image to start from.
    pub image: String,
    /// Hyper-V switch.
    pub switch_name: String,
    /// Folder of the temporary disks.
    pub vm_root: String,
    /// Memory; `None` leaves it to the environment definition.
    pub memory_mb: Option<i64>,
    /// Processors; `None` leaves it to the environment definition.
    pub cpu_count: Option<i64>,
    /// Port of the agent in the guest.
    pub guest_port: i64,
    /// Reference to a stored guest token.
    pub guest_token_ref: String,
    /// How input reaches the guest's programs.
    pub guest_input_mode: String,
    /// Fixed address of the guest.
    pub guest_address: String,
    /// Longest wait for the guest to start.
    pub boot_timeout_seconds: f64,
    /// Longest wait for one answer of the agent.
    pub agent_timeout_seconds: f64,
    /// Whether an external switch is accepted.
    pub allow_external_switch: bool,
    /// Whether a Capsule is kept after a failed run.
    pub retain_on_failure: bool,
    /// `https` or `http`.
    pub guest_transport: String,
    /// Certificate that the guest has to show.
    pub guest_ca_cert: String,
    /// Whether `http` is accepted.
    pub allow_insecure_http: bool,
    /// Whether the first token is replaced by one for the session.
    pub rotate_session_token: bool,
    /// `host_only` or `allowlist`.
    pub network_mode: String,
    /// Networks that an `allowlist` Capsule may reach.
    pub egress_allowlist: Vec<String>,
    /// Whether the guest may ask for an address.
    pub allow_dhcp: bool,
    /// Whether copying files into the guest is switched off.
    pub disable_guest_file_copy: bool,
    /// libvirt connection.
    pub libvirt_uri: String,
    /// Private network for the guests.
    pub libvirt_network_cidr: String,
    /// Processor type; empty means the host's.
    pub libvirt_arch: String,
    /// Machine type.
    pub libvirt_machine: String,
    /// Group that may read the prepared disks.
    pub libvirt_qemu_group: String,
}

impl CapsuleConfig {
    pub(super) fn read(section: &Section<'_>) -> Result<Self, ConfigError> {
        let text = |key| section.text_or(key, "");
        if section.text_or("guest_token_env", GUEST_TOKEN_ENV) != GUEST_TOKEN_ENV {
            return Err(ConfigError::invalid(format!(
                "execution.capsule.guest_token_env cannot select arbitrary host environment \
                 variables; only {GUEST_TOKEN_ENV} is allowed"
            )));
        }
        let egress_allowlist = match section.given("egress_allowlist") {
            None => Vec::new(),
            Some(Value::Seq(items)) => items
                .iter()
                .map(|item| crate::python::strip(&item.to_text()).to_owned())
                .collect(),
            Some(_) => {
                return Err(ConfigError::invalid(
                    "execution.capsule.egress_allowlist must be a list of CIDRs".to_owned(),
                ));
            }
        };
        let allowed_execution_modes = match section.get("allowed_execution_modes") {
            None => vec!["isolated".to_owned()],
            Some(modes) => execution_modes(modes)?,
        };
        Ok(Self {
            environment_definition: text("environment_definition"),
            image_cache_root: text("image_cache_root"),
            provisioning_evidence_root: text("provisioning_evidence_root"),
            image_format: text("image_format"),
            control_root: text("control_root"),
            default_execution_mode: section.text_or("default_execution_mode", "isolated"),
            allowed_execution_modes,
            allow_llm_mode_change: section.flag("allow_llm_mode_change", false)?,
            failure_allow_reconnect: section.flag("failure_allow_reconnect", true)?,
            failure_allow_llm_reconnect: section.flag("failure_allow_llm_reconnect", false)?,
            provider: section.text_or("provider", "hyperv"),
            guest_os: section.text_or("guest_os", "auto"),
            image: text("image"),
            switch_name: text("switch_name"),
            vm_root: text("vm_root"),
            memory_mb: section.optional_whole("memory_mb")?,
            cpu_count: section.optional_whole("cpu_count")?,
            guest_port: section.whole_or("guest_port", 8765)?,
            guest_token_ref: text("guest_token_ref"),
            guest_input_mode: section.text_or("guest_input_mode", "physical"),
            guest_address: text("guest_address"),
            boot_timeout_seconds: section.number_or("boot_timeout_seconds", 120.0)?,
            agent_timeout_seconds: section.number_or("agent_timeout_seconds", 60.0)?,
            allow_external_switch: section.flag("allow_external_switch", false)?,
            retain_on_failure: section.flag("retain_on_failure", false)?,
            guest_transport: section.text_or("guest_transport", "https"),
            guest_ca_cert: text("guest_ca_cert"),
            allow_insecure_http: section.flag("allow_insecure_http", false)?,
            rotate_session_token: section.flag("rotate_session_token", true)?,
            network_mode: section.text_or("network_mode", "host_only"),
            egress_allowlist,
            allow_dhcp: section.flag("allow_dhcp", true)?,
            disable_guest_file_copy: section.flag("disable_guest_file_copy", true)?,
            libvirt_uri: section.text_or("libvirt_uri", "qemu:///system"),
            libvirt_network_cidr: text("libvirt_network_cidr"),
            libvirt_arch: text("libvirt_arch"),
            libvirt_machine: text("libvirt_machine"),
            libvirt_qemu_group: text("libvirt_qemu_group"),
        })
    }
}

fn execution_modes(value: &Value) -> Result<Vec<String>, ConfigError> {
    let modes = match value {
        Value::Seq(modes) if !modes.is_empty() => modes
            .iter()
            .map(|mode| {
                mode.as_str()
                    .filter(|mode| matches!(*mode, "isolated" | "shared_user"))
                    .map(str::to_owned)
            })
            .collect(),
        _ => None,
    };
    modes.ok_or_else(|| {
        ConfigError::invalid(
            "execution.capsule.allowed_execution_modes must list supported modes".to_owned(),
        )
    })
}
