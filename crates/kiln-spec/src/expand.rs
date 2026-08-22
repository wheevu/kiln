//! Deterministic matrix expansion with filter support.

use kiln_core::{ParameterValue, Parameters};
use std::collections::BTreeMap;

/// Deterministically expand matrix dimensions into parameter sets.
///
/// - Dimensions are iterated in lexical (BTreeMap) order.
/// - Values within each dimension appear in source order.
/// - The product of all dimension sizes gives the number of parameter sets.
/// - An empty matrix produces a single empty parameter set.
pub fn expand_matrix(matrix: &BTreeMap<String, Vec<ParameterValue>>) -> Vec<Parameters> {
    if matrix.is_empty() {
        return vec![Parameters::new()];
    }

    let mut rows: Vec<Parameters> = vec![Parameters::new()];

    for (dim_name, values) in matrix {
        let mut new_rows = Vec::new();
        for row in rows {
            for value in values {
                let mut extended = row.clone();
                extended.insert(dim_name.clone(), value.clone());
                new_rows.push(extended);
            }
        }
        rows = new_rows;
    }

    rows
}

/// Apply --set-style filters. Each filter key must be a declared dimension
/// name, and each filter value must appear in that dimension's values.
pub fn apply_filters(
    rows: Vec<Parameters>,
    filters: &BTreeMap<String, String>,
    matrix: &BTreeMap<String, Vec<ParameterValue>>,
) -> Result<Vec<Parameters>, crate::error::SpecError> {
    if filters.is_empty() {
        return Ok(rows);
    }

    for key in filters.keys() {
        if !matrix.contains_key(key) {
            return Err(crate::error::SpecError::UnknownDimension(key.clone()));
        }
    }

    for (dim, filter_val) in filters {
        let values = matrix.get(dim).unwrap();
        let found = values.iter().any(|v| v.to_shell_string() == *filter_val);
        if !found {
            return Err(crate::error::SpecError::UnknownFilterValue {
                dimension: dim.clone(),
                value: filter_val.clone(),
            });
        }
    }

    let filtered = rows
        .into_iter()
        .filter(|row| {
            filters.iter().all(|(dim, expected)| {
                row.get(dim)
                    .map(|v| v.to_shell_string() == *expected)
                    .unwrap_or(false)
            })
        })
        .collect();

    Ok(filtered)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_matrix_yields_one_empty_set() {
        let matrix = BTreeMap::new();
        let rows = expand_matrix(&matrix);
        assert_eq!(rows.len(), 1);
        assert!(rows[0].is_empty());
    }

    #[test]
    fn single_dimension() {
        let mut matrix = BTreeMap::new();
        matrix.insert(
            "x".into(),
            vec![
                ParameterValue::Integer(1),
                ParameterValue::Integer(2),
                ParameterValue::Integer(3),
            ],
        );
        let rows = expand_matrix(&matrix);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0]["x"], ParameterValue::Integer(1));
        assert_eq!(rows[1]["x"], ParameterValue::Integer(2));
        assert_eq!(rows[2]["x"], ParameterValue::Integer(3));
    }

    #[test]
    fn two_dimensions_product() {
        let mut matrix = BTreeMap::new();
        matrix.insert(
            "a".into(),
            vec![
                ParameterValue::String("x".into()),
                ParameterValue::String("y".into()),
            ],
        );
        matrix.insert(
            "b".into(),
            vec![
                ParameterValue::Integer(1),
                ParameterValue::Integer(2),
                ParameterValue::Integer(3),
            ],
        );
        let rows = expand_matrix(&matrix);
        assert_eq!(rows.len(), 6);
        // Lexical order: "a" first, then "b" varies fastest (repetition innermost)
        assert_eq!(rows[0]["a"], ParameterValue::String("x".into()));
        assert_eq!(rows[0]["b"], ParameterValue::Integer(1));
        assert_eq!(rows[1]["a"], ParameterValue::String("x".into()));
        assert_eq!(rows[1]["b"], ParameterValue::Integer(2));
        assert_eq!(rows[2]["a"], ParameterValue::String("x".into()));
        assert_eq!(rows[2]["b"], ParameterValue::Integer(3));
        assert_eq!(rows[3]["a"], ParameterValue::String("y".into()));
        assert_eq!(rows[3]["b"], ParameterValue::Integer(1));
    }

    #[test]
    fn filter_unknown_dimension() {
        let mut matrix = BTreeMap::new();
        matrix.insert("x".into(), vec![ParameterValue::Integer(1)]);
        let rows = expand_matrix(&matrix);
        let mut filters = BTreeMap::new();
        filters.insert("unknown".into(), "1".into());
        let result = apply_filters(rows, &filters, &matrix);
        assert!(result.is_err());
    }

    #[test]
    fn filter_unknown_value() {
        let mut matrix = BTreeMap::new();
        matrix.insert(
            "x".into(),
            vec![ParameterValue::Integer(1), ParameterValue::Integer(2)],
        );
        let rows = expand_matrix(&matrix);
        let mut filters = BTreeMap::new();
        filters.insert("x".into(), "99".into());
        let result = apply_filters(rows, &filters, &matrix);
        assert!(result.is_err());
    }

    #[test]
    fn filter_selects_subset() {
        let mut matrix = BTreeMap::new();
        matrix.insert(
            "x".into(),
            vec![
                ParameterValue::String("a".into()),
                ParameterValue::String("b".into()),
            ],
        );
        matrix.insert(
            "y".into(),
            vec![ParameterValue::Integer(1), ParameterValue::Integer(2)],
        );
        let rows = expand_matrix(&matrix);
        assert_eq!(rows.len(), 4);
        let mut filters = BTreeMap::new();
        filters.insert("x".into(), "a".into());
        let filtered = apply_filters(rows, &filters, &matrix).unwrap();
        assert_eq!(filtered.len(), 2);
        for row in &filtered {
            assert_eq!(row["x"], ParameterValue::String("a".into()));
        }
    }
}
