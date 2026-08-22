use std::collections::BTreeMap;

/// Parse `--set key=value` overrides into a filters map.
///
/// Rejects malformed entries (missing `=`) and duplicate keys.
pub fn parse_set_overrides(sets: &[String]) -> anyhow::Result<BTreeMap<String, String>> {
    let mut filters = BTreeMap::new();
    for entry in sets {
        let eq_pos = entry
            .find('=')
            .ok_or_else(|| anyhow::anyhow!("malformed --set entry (missing '='): {entry}"))?;
        let key = &entry[..eq_pos];
        let value = &entry[eq_pos + 1..];
        if key.is_empty() {
            anyhow::bail!("malformed --set entry (empty key): {entry}");
        }
        if filters.insert(key.to_string(), value.to_string()).is_some() {
            anyhow::bail!("duplicate --set key: {key}");
        }
    }
    Ok(filters)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_single_override() {
        let filters = parse_set_overrides(&["x=5".into()]).unwrap();
        assert_eq!(filters.len(), 1);
        assert_eq!(filters["x"], "5");
    }

    #[test]
    fn parse_multiple_overrides() {
        let filters =
            parse_set_overrides(&["x=5".into(), "y=hello".into(), "flag=true".into()]).unwrap();
        assert_eq!(filters.len(), 3);
        assert_eq!(filters["x"], "5");
        assert_eq!(filters["y"], "hello");
        assert_eq!(filters["flag"], "true");
    }

    #[test]
    fn reject_missing_equals() {
        let err = parse_set_overrides(&["noequals".into()]).unwrap_err();
        assert!(err.to_string().contains("missing '='"));
    }

    #[test]
    fn reject_empty_key() {
        let err = parse_set_overrides(&["=value".into()]).unwrap_err();
        assert!(err.to_string().contains("empty key"));
    }

    #[test]
    fn reject_duplicate_key() {
        let err = parse_set_overrides(&["x=1".into(), "x=2".into()]).unwrap_err();
        assert!(err.to_string().contains("duplicate"));
    }

    #[test]
    fn empty_input() {
        let filters = parse_set_overrides(&[]).unwrap();
        assert!(filters.is_empty());
    }

    #[test]
    fn value_with_equals_sign() {
        let filters = parse_set_overrides(&["x=a=b".into()]).unwrap();
        assert_eq!(filters["x"], "a=b");
    }
}
