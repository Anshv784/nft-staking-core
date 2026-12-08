use anchor_lang::error_code;

#[error_code]
pub enum StakingError {
    #[msg("NFT owner key mismatch")]
    InvalidOwner,
    #[msg("Invalid update authority")]
    InvalidAuthority,
    #[msg("NFT already staked")]
    AlreadyStaked,
    #[msg("NFT not staked")]
    NotStaked,
    #[msg("Invalid timestamp value")]
    InvalidTimestamp,
    #[msg("NFT freeze period not elapsed")]
    FreezePeriodNotElapsed,
    #[msg("Overflow")]
    Overflow,
    #[msg("No full day of rewards to claim yet")]
    NothingToClaim,
    #[msg("Collection has no total_staked attribute")]
    MissingCollectionStats,
    #[msg("Only the config admin can do this")]
    Unauthorized,
    #[msg("Open hour must be before close hour, both within 0..=24")]
    InvalidHours,
}
