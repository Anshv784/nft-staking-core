use anchor_lang::prelude::*;
use anchor_spl::token_interface::{mint_to_checked, MintToChecked};
use mpl_core::{
    accounts::{BaseAssetV1, BaseCollectionV1},
    fetch_plugin,
    instructions::UpdateCollectionPluginV1CpiBuilder,
    types::{Attribute, Attributes, Plugin, PluginType, UpdateAuthority},
};

use crate::errors::StakingError;
use crate::state::SECONDS_PER_DAY;

pub const STAKED: &str = "staked";
pub const STAKED_AT: &str = "staked_at";
pub const CLAIMED_AT: &str = "claimed_at";
pub const TOTAL_STAKED: &str = "total_staked";

// Owner is the signer, asset sits in the collection, collection is run by our PDA
pub fn verify_asset(nft: &AccountInfo, owner: &Pubkey, collection: &AccountInfo, update_authority: &Pubkey) -> Result<()> {
    let base_asset = BaseAssetV1::try_from(nft)?;
    require!(base_asset.owner == *owner, StakingError::InvalidOwner);
    require!(base_asset.update_authority == UpdateAuthority::Collection(collection.key()), StakingError::InvalidAuthority);
    let base_collection = BaseCollectionV1::try_from(collection)?;
    require!(base_collection.update_authority == *update_authority, StakingError::InvalidAuthority);
    Ok(())
}

pub fn get_attr<'a>(list: &'a [Attribute], key: &str) -> Option<&'a str> {
    list.iter().find(|a| a.key == key).map(|a| a.value.as_str())
}

pub fn set_attr(list: &mut Vec<Attribute>, key: &str, value: String) {
    match list.iter_mut().find(|a| a.key == key) {
        Some(a) => a.value = value,
        None => list.push(Attribute { key: key.to_string(), value }),
    }
}

pub fn parse_ts(list: &[Attribute], key: &str) -> Result<i64> {
    get_attr(list, key)
        .ok_or(StakingError::InvalidTimestamp)?
        .parse::<i64>()
        .map_err(|_| StakingError::InvalidTimestamp.into())
}

// Attributes of a staked NFT, or NotStaked
pub fn staked_attributes(nft: &AccountInfo) -> Result<Vec<Attribute>> {
    let (_, attrs, _) = fetch_plugin::<BaseAssetV1, Attributes>(nft, PluginType::Attributes)
        .map_err(|_| StakingError::NotStaked)?;
    require!(get_attr(&attrs.attribute_list, STAKED) == Some("true"), StakingError::NotStaked);
    Ok(attrs.attribute_list)
}

// Rewards are earned from `claimed_at` (falls back to `staked_at` for NFTs staked before claims existed)
pub fn reward_start(list: &[Attribute]) -> Result<i64> {
    match get_attr(list, CLAIMED_AT) {
        Some(_) => parse_ts(list, CLAIMED_AT),
        None => parse_ts(list, STAKED_AT),
    }
}

pub fn full_days(from: i64, now: i64) -> Result<i64> {
    let elapsed = now.checked_sub(from).ok_or(StakingError::InvalidTimestamp)?;
    require!(elapsed >= 0, StakingError::InvalidTimestamp);
    Ok(elapsed / SECONDS_PER_DAY)
}

pub fn read_total_staked(collection: &AccountInfo) -> Result<(Vec<Attribute>, u64)> {
    let (_, attrs, _) = fetch_plugin::<BaseCollectionV1, Attributes>(collection, PluginType::Attributes)
        .map_err(|_| StakingError::MissingCollectionStats)?;
    let total = get_attr(&attrs.attribute_list, TOTAL_STAKED)
        .ok_or(StakingError::MissingCollectionStats)?
        .parse::<u64>()
        .map_err(|_| StakingError::MissingCollectionStats)?;
    Ok((attrs.attribute_list, total))
}

pub fn bump_total_staked<'info>(
    mpl_core_program: &AccountInfo<'info>,
    collection: &AccountInfo<'info>,
    payer: &AccountInfo<'info>,
    update_authority: &AccountInfo<'info>,
    system_program: &AccountInfo<'info>,
    signer_seeds: &[&[u8]],
    increment: bool,
) -> Result<()> {
    let (mut list, total) = read_total_staked(collection)?;
    let total = if increment { total.checked_add(1) } else { total.checked_sub(1) }.ok_or(StakingError::Overflow)?;
    set_attr(&mut list, TOTAL_STAKED, total.to_string());

    UpdateCollectionPluginV1CpiBuilder::new(mpl_core_program)
        .collection(collection)
        .payer(payer)
        .authority(Some(update_authority))
        .system_program(system_program)
        .plugin(Plugin::Attributes(Attributes { attribute_list: list }))
        .invoke_signed(&[signer_seeds])?;
    Ok(())
}

pub fn mint_rewards<'info>(
    token_program: &AccountInfo<'info>,
    mint: &AccountInfo<'info>,
    to: &AccountInfo<'info>,
    config: &AccountInfo<'info>,
    config_seeds: &[&[u8]],
    amount: u64,
    decimals: u8,
) -> Result<()> {
    if amount == 0 {
        return Ok(());
    }
    let signer = [config_seeds];
    let cpi_ctx = CpiContext::new_with_signer(
        token_program.key(),
        MintToChecked { mint: mint.clone(), to: to.clone(), authority: config.clone() },
        &signer,
    );
    mint_to_checked(cpi_ctx, amount, decimals)
}
