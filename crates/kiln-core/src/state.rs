//! Campaign and run lifecycle state types.

use serde::{Deserialize, Serialize};

use crate::id::{ExperimentId, RunId, RunPlanId};

/// High-level campaign lifecycle state.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum CampaignState {
    /// Campaign plan has been built.
    Planned,
    /// Build phase: executing the build command.
    Building,
    /// Build complete, ready to execute runs.
    Ready,
    /// Running phase: executing measured runs.
    Running,
    /// Campaign blocked (e.g. machine unavailable).
    Blocked,
    /// Campaign failed.
    Failed,
    /// Campaign completed successfully.
    Complete,
}

/// Run-level lifecycle state.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    /// Run plan has been created.
    Planned,
    /// Run is executing setup commands.
    SettingUp,
    /// Run is executing warmup iterations.
    WarmingUp,
    /// Run is executing the measured command.
    Running,
    /// Run is capturing results.
    Capturing,
    /// Run is executing teardown commands.
    TearingDown,
    /// Run completed successfully.
    Complete,
    /// Run failed.
    Failed,
    /// Run exceeded its timeout.
    TimedOut,
    /// Run process crashed.
    Crashed,
    /// Run was interrupted (e.g., SIGINT).
    Interrupted,
}

/// Live campaign status with counters.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CampaignStatus {
    pub experiment_id: ExperimentId,
    pub state: CampaignState,
    pub total_runs: usize,
    pub completed_runs: usize,
    pub failed_runs: usize,
}

/// Live run status with process metadata.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RunStatus {
    pub run_id: RunId,
    pub run_plan_id: RunPlanId,
    pub experiment_id: ExperimentId,
    pub state: RunState,
    pub stage: Option<String>,
    pub process_id: Option<u32>,
    pub process_group_id: Option<i32>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn campaign_state_roundtrips() {
        let states = vec![
            CampaignState::Planned,
            CampaignState::Building,
            CampaignState::Ready,
            CampaignState::Running,
            CampaignState::Blocked,
            CampaignState::Failed,
            CampaignState::Complete,
        ];
        for s in states {
            let json = serde_json::to_string(&s).unwrap();
            let parsed: CampaignState = serde_json::from_str(&json).unwrap();
            assert_eq!(s, parsed);
        }
    }

    #[test]
    fn run_state_roundtrips() {
        let states = vec![
            RunState::Planned,
            RunState::SettingUp,
            RunState::WarmingUp,
            RunState::Running,
            RunState::Capturing,
            RunState::TearingDown,
            RunState::Complete,
            RunState::Failed,
            RunState::TimedOut,
            RunState::Crashed,
            RunState::Interrupted,
        ];
        for s in states {
            let json = serde_json::to_string(&s).unwrap();
            let parsed: RunState = serde_json::from_str(&json).unwrap();
            assert_eq!(s, parsed);
        }
    }

    #[test]
    fn campaign_status_roundtrip() {
        let status = CampaignStatus {
            experiment_id: ExperimentId::new(),
            state: CampaignState::Running,
            total_runs: 10,
            completed_runs: 3,
            failed_runs: 1,
        };
        let json = serde_json::to_string(&status).unwrap();
        let parsed: CampaignStatus = serde_json::from_str(&json).unwrap();
        assert_eq!(status, parsed);
    }

    #[test]
    fn run_status_roundtrip() {
        let status = RunStatus {
            run_id: RunId::new(),
            run_plan_id: RunPlanId::new(),
            experiment_id: ExperimentId::new(),
            state: RunState::Running,
            stage: Some("measured".to_string()),
            process_id: Some(12345),
            process_group_id: Some(12300),
        };
        let json = serde_json::to_string(&status).unwrap();
        let parsed: RunStatus = serde_json::from_str(&json).unwrap();
        assert_eq!(status, parsed);
    }

    #[test]
    fn run_status_without_process_group() {
        let status = RunStatus {
            run_id: RunId::new(),
            run_plan_id: RunPlanId::new(),
            experiment_id: ExperimentId::new(),
            state: RunState::Planned,
            stage: None,
            process_id: None,
            process_group_id: None,
        };
        let json = serde_json::to_string(&status).unwrap();
        let parsed: RunStatus = serde_json::from_str(&json).unwrap();
        assert_eq!(status, parsed);
        assert!(parsed.process_group_id.is_none());
    }

    #[test]
    fn campaign_state_json_names() {
        assert_eq!(
            serde_json::to_string(&CampaignState::Planned).unwrap(),
            "\"planned\""
        );
        assert_eq!(
            serde_json::to_string(&CampaignState::Blocked).unwrap(),
            "\"blocked\""
        );
    }

    #[test]
    fn run_state_json_names() {
        assert_eq!(
            serde_json::to_string(&RunState::SettingUp).unwrap(),
            "\"setting_up\""
        );
        assert_eq!(
            serde_json::to_string(&RunState::WarmingUp).unwrap(),
            "\"warming_up\""
        );
        assert_eq!(
            serde_json::to_string(&RunState::TearingDown).unwrap(),
            "\"tearing_down\""
        );
    }
}
