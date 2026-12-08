use anchor_lang::prelude::*;
use anchor_lang::system_program::{transfer, Transfer};
use mpl_core::{
    ID as MPL_CORE_ID,
    instructions::AddCollectionExternalPluginAdapterV1CpiBuilder,
    types::{ExternalCheckResult, ExternalPluginAdapterInitInfo, HookableLifecycleEvent, OracleInitInfo, ValidationResultsOffset},
};
use crate::state::*;
use crate::errors::StakingError;

// ExternalCheckResult bits: 1 = listen, 2 = approve, 4 = reject
const CAN_REJECT: u32 = 4;

#[derive(Accounts)]
pub struct InitOracle<'info> {
    #[account(mut)]
    pub admin: Signer<'info>,
    #[account(
        seeds = [b"config", collection.key().as_ref()],
        bump = config.config_bump,
        has_one = admin @ StakingError::Unauthorized,
    )]
    pub config: Account<'info, Config>,
    /// CHECK: PDA Update authority
    #[account(
        seeds = [b"update_authority", collection.key().as_ref()],
        bump
    )]
    pub update_authority: UncheckedAccount<'info>,
    /// CHECK: Collection account will be checked by the mpl core program
    #[account(mut)]
    pub collection: UncheckedAccount<'info>,
    #[account(
        init,
        payer = admin,
        space = 8 + Oracle::INIT_SPACE,
        seeds = [b"oracle", collection.key().as_ref()],
        bump
    )]
    pub oracle: Account<'info, Oracle>,
    #[account(
        mut,
        seeds = [b"crank_vault", oracle.key().as_ref()],
        bump
    )]
    pub vault: SystemAccount<'info>,
    /// CHECK: This is the ID of the Metaplex Core program
    #[account(address = MPL_CORE_ID)]
    pub mpl_core_program: UncheckedAccount<'info>,
    pub system_program: Program<'info, System>,
}
impl<'info> InitOracle<'info> {
    pub fn init_oracle(&mut self, open_hour: u8, close_hour: u8, crank_reward: u64, vault_funding: u64, bumps: &InitOracleBumps) -> Result<()> {
        require!(open_hour < close_hour && close_hour <= 24, StakingError::InvalidHours);

        self.oracle.set_inner(Oracle {
            validation: OracleValidation::Uninitialized,
            collection: self.collection.key(),
            open_hour,
            close_hour,
            crank_reward,
            bump: bumps.oracle,
            vault_bump: bumps.vault,
        });
        let now = Clock::get()?.unix_timestamp;
        let result = self.oracle.result_at(now);
        self.oracle.set_transfer(result);

        if vault_funding > 0 {
            transfer(
                CpiContext::new(
                    self.system_program.key(),
                    Transfer { from: self.admin.to_account_info(), to: self.vault.to_account_info() },
                ),
                vault_funding,
            )?;
        }

        // Oracle adapter on the collection: it applies to every asset, checks Transfer only and can only reject
        let collection_key = self.collection.key();
        let signer_seeds: &[&[u8]] = &[b"update_authority", collection_key.as_ref(), &[bumps.update_authority]];
        AddCollectionExternalPluginAdapterV1CpiBuilder::new(&self.mpl_core_program.to_account_info())
            .collection(&self.collection.to_account_info())
            .payer(&self.admin.to_account_info())
            .authority(Some(&self.update_authority.to_account_info()))
            .system_program(&self.system_program.to_account_info())
            .init_info(ExternalPluginAdapterInitInfo::Oracle(OracleInitInfo {
                base_address: self.oracle.key(),
                init_plugin_authority: None,
                lifecycle_checks: vec![(HookableLifecycleEvent::Transfer, ExternalCheckResult { flags: CAN_REJECT })],
                base_address_config: None,
                results_offset: Some(ValidationResultsOffset::Anchor),
            }))
            .invoke_signed(&[signer_seeds])?;

        Ok(())
    }
}
