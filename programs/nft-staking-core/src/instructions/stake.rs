use anchor_lang::prelude::*;
use mpl_core::{
    ID as MPL_CORE_ID,
    accounts::BaseAssetV1,
    fetch_plugin,
    instructions::{AddPluginV1CpiBuilder, UpdatePluginV1CpiBuilder},
    types::{Attributes, BurnDelegate, FreezeDelegate, Plugin, PluginAuthority, PluginType},
};
use crate::state::Config;
use crate::errors::StakingError;
use crate::utils::*;

#[derive(Accounts)]
pub struct Stake<'info> {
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
}
impl<'info> Stake<'info> {
    pub fn stake(&mut self, bumps: &StakeBumps) -> Result<()> {
        let nft = self.nft.to_account_info();
        let collection = self.collection.to_account_info();
        let core = self.mpl_core_program.to_account_info();
        let user = self.user.to_account_info();
        let authority = self.update_authority.to_account_info();
        let system = self.system_program.to_account_info();

        verify_asset(&nft, &self.user.key(), &collection, &self.update_authority.key())?;

        let collection_key = self.collection.key();
        let signer_seeds: &[&[u8]] = &[b"update_authority", collection_key.as_ref(), &[bumps.update_authority]];

        let now = Clock::get()?.unix_timestamp.to_string();

        // Staking state lives on the asset: staked, staked_at (freeze period) and claimed_at (rewards)
        match fetch_plugin::<BaseAssetV1, Attributes>(&nft, PluginType::Attributes) {
            Err(_) => {
                let mut attribute_list = Vec::new();
                set_attr(&mut attribute_list, STAKED, "true".to_string());
                set_attr(&mut attribute_list, STAKED_AT, now.clone());
                set_attr(&mut attribute_list, CLAIMED_AT, now);
                AddPluginV1CpiBuilder::new(&core)
                    .asset(&nft)
                    .collection(Some(&collection))
                    .payer(&user)
                    .authority(Some(&authority))
                    .system_program(&system)
                    .plugin(Plugin::Attributes(Attributes { attribute_list }))
                    .init_authority(PluginAuthority::UpdateAuthority)
                    .invoke_signed(&[signer_seeds])?;
            }
            Ok((_, fetched, _)) => {
                let mut attribute_list = fetched.attribute_list;
                require!(get_attr(&attribute_list, STAKED) != Some("true"), StakingError::AlreadyStaked);
                set_attr(&mut attribute_list, STAKED, "true".to_string());
                set_attr(&mut attribute_list, STAKED_AT, now.clone());
                set_attr(&mut attribute_list, CLAIMED_AT, now);
                UpdatePluginV1CpiBuilder::new(&core)
                    .asset(&nft)
                    .collection(Some(&collection))
                    .payer(&user)
                    .authority(Some(&authority))
                    .system_program(&system)
                    .plugin(Plugin::Attributes(Attributes { attribute_list }))
                    .invoke_signed(&[signer_seeds])?;
            }
        }

        // Freeze the NFT (FreezeDelegate stays on the asset after a previous unstake)
        match fetch_plugin::<BaseAssetV1, FreezeDelegate>(&nft, PluginType::FreezeDelegate) {
            Err(_) => {
                AddPluginV1CpiBuilder::new(&core)
                    .asset(&nft)
                    .collection(Some(&collection))
                    .payer(&user)
                    .authority(Some(&user))
                    .system_program(&system)
                    .plugin(Plugin::FreezeDelegate(FreezeDelegate { frozen: true }))
                    .init_authority(PluginAuthority::UpdateAuthority)
                    .invoke()?;
            }
            Ok(_) => {
                UpdatePluginV1CpiBuilder::new(&core)
                    .asset(&nft)
                    .collection(Some(&collection))
                    .payer(&user)
                    .authority(Some(&authority))
                    .system_program(&system)
                    .plugin(Plugin::FreezeDelegate(FreezeDelegate { frozen: true }))
                    .invoke_signed(&[signer_seeds])?;
            }
        }

        // The owner hands burn rights to our PDA, so burn_staked_nft can burn a staked NFT
        if fetch_plugin::<BaseAssetV1, BurnDelegate>(&nft, PluginType::BurnDelegate).is_err() {
            AddPluginV1CpiBuilder::new(&core)
                .asset(&nft)
                .collection(Some(&collection))
                .payer(&user)
                .authority(Some(&user))
                .system_program(&system)
                .plugin(Plugin::BurnDelegate(BurnDelegate {}))
                .init_authority(PluginAuthority::UpdateAuthority)
                .invoke()?;
        }

        bump_total_staked(&core, &collection, &user, &authority, &system, signer_seeds, true)
    }
}
