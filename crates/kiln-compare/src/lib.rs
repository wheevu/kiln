//! Kiln comparison: grouping, aggregation, deltas, and assertion gates.

mod aggregate;
mod compare;
mod gates;
mod group;
mod inference;

pub use aggregate::AggregateStats;
pub use compare::{AlignmentReport, ComparisonRow, Delta, align_campaigns};
pub use gates::{ComparisonOp, GateResult, GateSpec, evaluate_gates};
pub use group::GroupKey;
pub use inference::*;
