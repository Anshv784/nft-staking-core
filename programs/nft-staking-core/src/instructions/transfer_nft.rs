use anchor_lang::prelude::*;
use mpl_core::{ID as MPL_CORE_ID, instructions::TransferV1CpiBuilder};
use crate::state::Oracle;

#[derive(Accounts)]
pub struct TransferNft<'info> {
    #[account(mut)]
    pub owner: Signer<'info>,
    /// CHECK: any wallet can receive
    pub new_owner: UncheckedAccount<'info>,
    /// CHECK: NFT account will be checked by the mpl core program
    #[account(mut)]
    pub nft: UncheckedAccount<'info>,
    /// CHECK: Collection account will be checked by the mpl core program
    pub collection: UncheckedAccount<'info>,
    #[account(
        seeds = [b"oracle", collection.key().as_ref()],
        bump = oracle.bump
    )]
    pub oracle: Account<'info, Oracle>,
    /// CHECK: This is the ID of the Metaplex Core program
    #[account(address = MPL_CORE_ID)]
    pub mpl_core_program: UncheckedAccount<'info>,
    pub system_program: Program<'info, System>,
}
impl<'info> TransferNft<'info> {
    pub fn transfer_nft(&mut self) -> Result<()> {
        // Core runs the collection's Oracle check on Transfer, so the oracle goes in as a remaining account
        TransferV1CpiBuilder::new(&self.mpl_core_program.to_account_info())
            .asset(&self.nft.to_account_info())
            .collection(Some(&self.collection.to_account_info()))
            .payer(&self.owner.to_account_info())
            .authority(Some(&self.owner.to_account_info()))
            .new_owner(&self.new_owner.to_account_info())
            .system_program(Some(&self.system_program.to_account_info()))
            .add_remaining_account(&self.oracle.to_account_info(), false, false)
            .invoke()?;
        Ok(())
    }
}
