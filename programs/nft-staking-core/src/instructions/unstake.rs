use anchor_lang::prelude::*;
use anchor_spl::{token_interface::{Mint, TokenInterface, TokenAccount}, associated_token::AssociatedToken};
use mpl_core::{
    ID as MPL_CORE_ID,
    instructions::{UpdatePluginV1CpiBuilder},
    types::{Attributes, FreezeDelegate, Plugin},
};
use crate::state::*;
use crate::errors::StakingError;
use crate::utils::*;

#[derive(Accounts)]
pub struct Unstake<'info> {
    #[account(mut)]
    pub user: Signer<'info>,
    /// CHECK: PDA Update authority
    #[account(
        seeds = [b"update_authority", collection.key().as_ref()],
        bump
    )]
    pub update_authority: UncheckedAccount<'info>,
    #[account(
        seeds = [b"config", collection.key().as_ref()],
        bump = config.config_bump
    )]
    pub config: Account<'info, Config>,
    #[account(
        mut, 
        seeds = [b"rewards", config.key().as_ref()],
        bump = config.rewards_bump
    )]
    pub rewards_mint: InterfaceAccount<'info, Mint>,
    #[account(
        init_if_needed,
        payer = user,
        associated_token::mint = rewards_mint,
        associated_token::authority = user,
        associated_token::token_program = token_program,
    )]
    pub user_rewards_ata: InterfaceAccount<'info, TokenAccount>,
    /// CHECK: NFT account will be checked by the mpl core program
    #[account(mut)]
    pub nft: UncheckedAccount<'info>,
    /// CHECK: Collection account will be checked by the mpl core program
    #[account(mut)]
    pub collection: UncheckedAccount<'info>,
    /// CHECK: This is the ID of the Metaplex Core program
    #[account(address = MPL_CORE_ID)]
    pub mpl_core_program: UncheckedAccount<'info>,
    pub system_program: Program<'info, System>,
    pub token_program: Interface<'info, TokenInterface>,
    pub associated_token_program: Program<'info, AssociatedToken>,
}
impl<'info> Unstake<'info> {
    pub fn unstake(&mut self, bumps: &UnstakeBumps) -> Result<()> {
        let nft = self.nft.to_account_info();
        let collection = self.collection.to_account_info();
        let core = self.mpl_core_program.to_account_info();
        let user = self.user.to_account_info();
        let authority = self.update_authority.to_account_info();
        let system = self.system_program.to_account_info();

        verify_asset(&nft, &self.user.key(), &collection, &self.update_authority.key())?;

        let collection_key = self.collection.key();
        let signer_seeds: &[&[u8]] = &[b"update_authority", collection_key.as_ref(), &[bumps.update_authority]];
        let config_seeds: &[&[u8]] = &[b"config", collection_key.as_ref(), &[self.config.config_bump]];

        let now = Clock::get()?.unix_timestamp;
        let mut attribute_list = staked_attributes(&nft)?;
        let days = full_days(reward_start(&attribute_list)?, now)?;
        let earned = (days as u64)
            .checked_mul(self.config.points_per_stake as u64)
            .ok_or(StakingError::Overflow)?;

        // The freeze period counts from staked_at, claims don't reset it
        let staked_days = full_days(parse_ts(&attribute_list, STAKED_AT)?, now)?;
        require!(staked_days > 0, StakingError::FreezePeriodNotElapsed);
        require!(staked_days >= self.config.freeze_period as i64, StakingError::FreezePeriodNotElapsed);

        set_attr(&mut attribute_list, STAKED, "false".to_string());
        set_attr(&mut attribute_list, STAKED_AT, "0".to_string());
        set_attr(&mut attribute_list, CLAIMED_AT, "0".to_string());
        UpdatePluginV1CpiBuilder::new(&core)
            .asset(&nft)
            .collection(Some(&collection))
            .payer(&user)
            .authority(Some(&authority))
            .system_program(&system)
            .plugin(Plugin::Attributes(Attributes { attribute_list }))
            .invoke_signed(&[signer_seeds])?;

        // Thaw the asset, FreezeDelegate stays on it with frozen = false
        UpdatePluginV1CpiBuilder::new(&core)
            .asset(&nft)
            .collection(Some(&collection))
            .payer(&user)
            .authority(Some(&authority))
            .system_program(&system)
            .plugin(Plugin::FreezeDelegate(FreezeDelegate { frozen: false }))
            .invoke_signed(&[signer_seeds])?;

        bump_total_staked(&core, &collection, &user, &authority, &system, signer_seeds, false)?;

        mint_rewards(
            &self.token_program.to_account_info(),
            &self.rewards_mint.to_account_info(),
            &self.user_rewards_ata.to_account_info(),
            &self.config.to_account_info(),
            config_seeds,
            earned,
            self.rewards_mint.decimals,
        )
    }
}
