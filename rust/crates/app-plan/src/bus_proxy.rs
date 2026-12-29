use crate::types::{
    BusActivationRule, BusBackendAddress, BusClientBroadcastSignalRule, BusInboundRule,
    BusMethodRule, BusNamePattern, BusNameSelector, BusPathPattern, BusProxyPlan,
};
use std::collections::BTreeSet;

pub(super) struct BusProxyValidator;

impl BusProxyValidator {
    pub(super) fn validate(proxy: &BusProxyPlan) -> Result<(), String> {
        if proxy.backends.is_empty() {
            return Err("bus proxy needs at least one backend".to_owned());
        }
        let mut backend_names = BTreeSet::new();
        for backend in &proxy.backends {
            if !Self::valid_backend_name(&backend.name)
                || !backend_names.insert(backend.name.as_str())
            {
                return Err("bus proxy backend names are invalid or duplicated".to_owned());
            }
            if let BusBackendAddress::Unix { address } = &backend.address {
                let path = address
                    .strip_prefix("unix:path=")
                    .ok_or_else(|| "bus backend address must use unix:path".to_owned())?;
                if !Self::canonical_absolute_path(path) {
                    return Err("bus backend address path is invalid".to_owned());
                }
            }
        }
        if !backend_names.contains(proxy.default_backend.as_str()) {
            return Err("bus proxy default backend does not exist".to_owned());
        }
        let mut referenced_backends = BTreeSet::from([proxy.default_backend.as_str()]);
        for route in &proxy.routes {
            Self::validate_name_pattern(&route.name)?;
            if !backend_names.contains(route.backend.as_str()) {
                return Err("bus proxy route references an unknown backend".to_owned());
            }
            referenced_backends.insert(route.backend.as_str());
        }
        for alias in &proxy.aliases {
            if !backend_names.contains(alias.backend.as_str())
                || !Self::valid_bus_name(&alias.source)
                || !Self::valid_bus_name(&alias.visible)
            {
                return Err("bus proxy alias has an invalid name or backend".to_owned());
            }
            referenced_backends.insert(alias.backend.as_str());
        }
        if proxy
            .backends
            .iter()
            .any(|backend| !referenced_backends.contains(backend.name.as_str()))
        {
            return Err("bus proxy backend is not referenced by routing policy".to_owned());
        }
        for pattern in &proxy.deny {
            Self::validate_name_pattern(pattern)?;
        }
        for selector in proxy.policy.see.iter().chain(&proxy.policy.talk) {
            Self::validate_name_selector(selector)?;
        }
        for rules in [
            &proxy.policy.activation.start,
            &proxy.policy.activation.list,
        ] {
            let mut seen = BTreeSet::new();
            for rule in rules {
                let (base, backend) = match rule {
                    BusActivationRule::Exact { base, backend }
                    | BusActivationRule::Namespace { base, backend } => (base, backend),
                };
                if !Self::valid_bus_name(base) || !backend_names.contains(backend.as_str()) {
                    return Err("bus activation rule has an invalid name or backend".to_owned());
                }
                if !seen.insert(rule) {
                    return Err("duplicate bus activation rule".to_owned());
                }
            }
        }
        for pattern in &proxy.policy.own {
            Self::validate_name_pattern(pattern)?;
        }
        for rule in proxy
            .policy
            .client_calls
            .iter()
            .chain(&proxy.policy.backend_broadcast_signals)
        {
            Self::validate_method_rule(rule)?;
        }
        for rule in &proxy.policy.client_broadcast_signals {
            Self::validate_client_broadcast_signal_rule(rule)?;
        }
        for rule in proxy
            .policy
            .backend_callbacks
            .iter()
            .chain(&proxy.policy.backend_unicast_signals)
        {
            Self::validate_inbound_rule(rule)?;
        }
        Ok(())
    }

    fn validate_name_pattern(pattern: &BusNamePattern) -> Result<(), String> {
        Self::validate_pattern(&pattern.kind, &pattern.base)
    }

    fn validate_name_selector(selector: &BusNameSelector) -> Result<(), String> {
        match selector {
            BusNameSelector::Exact { base } => Self::validate_pattern("exact", base),
            BusNameSelector::Namespace { base } => Self::validate_pattern("namespace", base),
            BusNameSelector::PidId { base } => Self::validate_pattern("pid_id", base),
            BusNameSelector::Unique {} => Ok(()),
        }
    }

    fn validate_pattern(kind: &str, base: &str) -> Result<(), String> {
        if !matches!(kind, "exact" | "namespace" | "pid_id") || !Self::valid_bus_name(base) {
            return Err("bus proxy contains an invalid name pattern".to_owned());
        }
        Ok(())
    }

    fn validate_method_rule(rule: &BusMethodRule) -> Result<(), String> {
        Self::validate_name_selector(&rule.name)?;
        if rule
            .interface
            .as_deref()
            .is_some_and(|interface| !Self::valid_dotted_identifier(interface))
            || rule
                .member
                .as_deref()
                .is_some_and(|member| !Self::valid_identifier(member))
        {
            return Err("bus proxy contains an invalid interface or method".to_owned());
        }
        if let Some(path) = &rule.path {
            Self::validate_path_pattern(path)?;
        }
        Ok(())
    }

    fn validate_inbound_rule(rule: &BusInboundRule) -> Result<(), String> {
        Self::validate_name_selector(&rule.sender)?;
        Self::validate_name_selector(&rule.destination)?;
        if !Self::valid_dotted_identifier(&rule.interface) || !Self::valid_identifier(&rule.member)
        {
            return Err("bus proxy contains an invalid inbound interface or method".to_owned());
        }
        if let Some(path) = &rule.path {
            Self::validate_path_pattern(path)?;
        }
        Ok(())
    }

    fn validate_client_broadcast_signal_rule(
        rule: &BusClientBroadcastSignalRule,
    ) -> Result<(), String> {
        if !Self::valid_dotted_identifier(&rule.interface) || !Self::valid_identifier(&rule.member)
        {
            return Err("bus proxy contains an invalid client broadcast signal".to_owned());
        }
        if let Some(path) = &rule.path {
            Self::validate_path_pattern(path)?;
        }
        Ok(())
    }

    fn validate_path_pattern(pattern: &BusPathPattern) -> Result<(), String> {
        if !matches!(pattern.kind.as_str(), "exact" | "namespace")
            || !Self::valid_object_path(&pattern.value)
        {
            return Err("bus proxy contains an invalid object path pattern".to_owned());
        }
        Ok(())
    }

    fn valid_backend_name(value: &str) -> bool {
        let mut bytes = value.bytes();
        value.len() <= 63
            && matches!(bytes.next(), Some(first) if first.is_ascii_alphabetic())
            && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
    }

    fn valid_bus_name(value: &str) -> bool {
        value.len() <= 255
            && value.split('.').count() >= 2
            && value.split('.').all(|component| {
                let mut bytes = component.bytes();
                matches!(bytes.next(), Some(first) if first.is_ascii_alphabetic() || first == b'_')
                    && bytes
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
            })
    }

    fn valid_dotted_identifier(value: &str) -> bool {
        value.len() <= 255
            && value.split('.').count() >= 2
            && value.split('.').all(Self::valid_identifier)
    }

    fn valid_identifier(value: &str) -> bool {
        let mut bytes = value.bytes();
        value.len() <= 255
            && matches!(bytes.next(), Some(first) if first.is_ascii_alphabetic() || first == b'_')
            && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    }

    fn valid_object_path(value: &str) -> bool {
        value == "/"
            || (value.starts_with('/')
                && !value.ends_with('/')
                && value[1..].split('/').all(|component| {
                    !component.is_empty()
                        && component
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
                }))
    }

    fn canonical_absolute_path(value: &str) -> bool {
        value.starts_with('/')
            && !value.contains('\0')
            && !value.chars().any(char::is_control)
            && (value == "/"
                || value[1..].split('/').all(|component| {
                    !component.is_empty() && component != "." && component != ".."
                }))
    }
}
