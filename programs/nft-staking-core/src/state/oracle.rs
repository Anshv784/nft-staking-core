use anchor_lang::prelude::*;

// Same borsh layout as mpl_core::types::ExternalValidationResult
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, PartialEq, Eq, Debug, InitSpace)]
pub enum ValidationResult {
    Approved,
    Rejected,
    Pass,
}

// Same borsh layout as mpl_core::types::OracleValidation
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, PartialEq, Eq, Debug, InitSpace)]
pub enum OracleValidation {
    Uninitialized,
    V1 {
        create: ValidationResult,
        transfer: ValidationResult,
        burn: ValidationResult,
        update: ValidationResult,
    },
}

// Core reads `validation` at offset 8 (ValidationResultsOffset::Anchor), so it must stay the first field
#[account]
#[derive(InitSpace)]
pub struct Oracle {
    pub validation: OracleValidation,
    pub collection: Pubkey,
    pub open_hour: u8,
    pub close_hour: u8,
    pub crank_reward: u64,
    pub bump: u8,
    pub vault_bump: u8,
}

pub const SECONDS_PER_HOUR: i64 = 3600;
pub const SECONDS_PER_DAY: i64 = 86400;
pub const CRANK_WINDOW: i64 = 300;

impl Oracle {
    pub fn transfer_result(&self) -> ValidationResult {
        match self.validation {
            OracleValidation::V1 { transfer, .. } => transfer,
            OracleValidation::Uninitialized => ValidationResult::Pass,
        }
    }

    pub fn is_open(&self, now: i64) -> bool {
        let hour = now.rem_euclid(SECONDS_PER_DAY) / SECONDS_PER_HOUR;
        hour >= self.open_hour as i64 && hour < self.close_hour as i64
    }

    pub fn result_at(&self, now: i64) -> ValidationResult {
        if self.is_open(now) {
            ValidationResult::Pass
        } else {
            ValidationResult::Rejected
        }
    }

    pub fn set_transfer(&mut self, transfer: ValidationResult) {
        self.validation = OracleValidation::V1 {
            create: ValidationResult::Pass,
            transfer,
            burn: ValidationResult::Pass,
            update: ValidationResult::Pass,
        };
    }

    // True within CRANK_WINDOW seconds after the open or close boundary
    pub fn near_boundary(&self, now: i64) -> bool {
        let sec = now.rem_euclid(SECONDS_PER_DAY);
        [self.open_hour, self.close_hour].iter().any(|h| {
            let boundary = (*h as i64 * SECONDS_PER_HOUR).rem_euclid(SECONDS_PER_DAY);
            (sec - boundary).rem_euclid(SECONDS_PER_DAY) < CRANK_WINDOW
        })
    }
}
