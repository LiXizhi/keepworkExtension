use super::error;

pub(super) fn private_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    name.starts_with('.')
        || name.len() > 180
        || name.chars().any(|c| c.is_control())
        || [
            "id_rsa",
            "id_ed25519",
            "authorized_keys",
            "known_hosts",
            "credentials",
            "auth.json",
        ]
        .contains(&lower.as_str())
        || [".pem", ".key", ".p12", ".pfx"]
            .iter()
            .any(|suffix| lower.ends_with(suffix))
}

pub(super) fn parts(path: &str) -> Result<Vec<&str>, String> {
    if path.len() > 1024 || path.contains(['\\', ':', '%', '\0']) || path.starts_with('/') {
        return Err(error());
    }
    if path.is_empty() {
        return Ok(vec![]);
    }
    let parts: Vec<_> = path.split('/').collect();
    if parts.len() > 24
        || parts
            .iter()
            .any(|part| part.is_empty() || *part == "." || *part == ".." || private_name(part))
    {
        return Err(error());
    }
    Ok(parts)
}
