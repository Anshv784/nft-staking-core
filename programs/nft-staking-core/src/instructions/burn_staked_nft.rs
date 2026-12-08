use anchor_lang::prelude::*;
use anchor_spl::{token_interface::{Mint, TokenInterface, TokenAccount}, associated_token::AssociatedToken};
use mpl_core::{
    ID as MPL_CORE_ID,
    instructions::{BurnV1CpiBuilder, UpdatePluginV1CpiBuilder},
    types::{FreezeDelegate, Plugin},
};
use crate::state::*;
use crate::errors::StakingError;
use crate::utils::*;

#[derive(Accounts)]
pub struct BurnStakedNft<'info> {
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
impl<'info> BurnStakedNft<'info> {
    pub fn burn_staked_nft(&mut self, bumps: &BurnStakedNftBumps) -> Result<()> {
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
        let attribute_list = staked_attributes(&nft)?;
        let days = full_days(reward_start(&attribute_list)?, now)?;
        let earned = (days as u64)
            .checked_mul(self.config.points_per_stake as u64)
            .ok_or(StakingError::Overflow)?;
        let amount = earned.checked_add(self.config.burn_bonus).ok_or(StakingError::Overflow)?;

        bump_total_staked(&core, &collection, &user, &authority, &system, signer_seeds, false)?;

        // A frozen asset can't be burned, so thaw it first in the same instruction
        UpdatePluginV1CpiBuilder::new(&core)
            .asset(&nft)
            .collection(Some(&collection))
            .payer(&user)
            .authority(Some(&authority))
            .system_program(&system)
            .plugin(Plugin::FreezeDelegate(FreezeDelegate { frozen: false }))
            .invoke_signed(&[signer_seeds])?;

        // Our PDA is the BurnDelegate authority (added at stake time), so it burns on the owner's behalf
        BurnV1CpiBuilder::new(&core)
            .asset(&nft)
            .collection(Some(&collection))
            .payer(&user)
            .authority(Some(&authority))
            .system_program(Some(&system))
            .invoke_signed(&[signer_seeds])?;

        mint_rewards(
            &self.token_program.to_account_info(),
            &self.rewards_mint.to_account_info(),
            &self.user_rewards_ata.to_account_info(),
            &self.config.to_account_info(),
            config_seeds,
            amount,
            self.rewards_mint.decimals,
        )
    }
}
