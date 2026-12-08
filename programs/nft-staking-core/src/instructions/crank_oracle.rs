use anchor_lang::prelude::*;
use anchor_lang::system_program::{transfer, Transfer};
use crate::state::*;

#[derive(Accounts)]
pub struct CrankOracle<'info> {
    #[account(mut)]
    pub cranker: Signer<'info>,
    #[account(
        mut,
        seeds = [b"oracle", oracle.collection.as_ref()],
        bump = oracle.bump
    )]
    pub oracle: Account<'info, Oracle>,
    #[account(
        mut,
        seeds = [b"crank_vault", oracle.key().as_ref()],
        bump = oracle.vault_bump
    )]
    pub vault: SystemAccount<'info>,
    pub system_program: Program<'info, System>,
}
impl<'info> CrankOracle<'info> {
    // Anyone can call this. The cranker is paid only when the call actually flips the state
    // and lands within CRANK_WINDOW seconds after the open/close boundary.
    pub fn crank_oracle(&mut self) -> Result<()> {
        let now = Clock::get()?.unix_timestamp;
        let target = self.oracle.result_at(now);
        if self.oracle.transfer_result() == target {
            return Ok(());
        }
        self.oracle.set_transfer(target);

        let reward = self.oracle.crank_reward;
        if reward == 0 || !self.oracle.near_boundary(now) {
            return Ok(());
        }
        // Keep the vault rent exempt (or let it drain to exactly zero)
        let left = self.vault.lamports().saturating_sub(reward);
        if self.vault.lamports() < reward || (left > 0 && left < Rent::get()?.minimum_balance(0)) {
            msg!("crank vault too low, no reward");
            return Ok(());
        }

        let oracle_key = self.oracle.key();
        let seeds: &[&[u8]] = &[b"crank_vault", oracle_key.as_ref(), &[self.oracle.vault_bump]];
        transfer(
            CpiContext::new_with_signer(
                self.system_program.key(),
                Transfer { from: self.vault.to_account_info(), to: self.cranker.to_account_info() },
                &[seeds],
            ),
            reward,
        )
    }
}
