use anchor_lang::{
    prelude::Pubkey, solana_program::instruction::Instruction, AccountDeserialize, InstructionData,
    ToAccountMetas,
};
use anchor_spl::associated_token::{self, get_associated_token_address};
use borsh::BorshDeserialize;
use litesvm::LiteSVM;
use litesvm_token::{get_spl_account, spl_token::state::Account as TokenAccount};
use mpl_core::{
    types::{ExternalValidationResult, Key, OracleValidation},
    Asset, Collection,
};
use nft_staking_core::{accounts as acc, instruction as ix, state};
use solana_clock::Clock;
use solana_keypair::Keypair;
use solana_message::{Message, VersionedMessage};
use solana_signer::Signer;
use solana_transaction::versioned::VersionedTransaction;

const SOL: u64 = 1_000_000_000;
const DAY: i64 = 86_400;
const HOUR: i64 = 3_600;
// 2026-01-01 00:00:00 UTC
const T0: i64 = 1_767_225_600;
const POINTS: u32 = 100;
const FREEZE_DAYS: u8 = 2;
const BURN_BONUS: u64 = 10_000;
const CRANK_REWARD: u64 = 1_000_000;
const SYSTEM: Pubkey = anchor_lang::system_program::ID;
const TOKEN: Pubkey = anchor_spl::token::ID;
const CORE: Pubkey = mpl_core::ID;
// Core logs where a transfer was rejected (pinned mainnet binary in tests/fixtures)
const ORACLE_REJECT: &str = "lifecycle.rs:806:Reject";
const FREEZE_REJECT: &str = "freeze_delegate.rs:59:Reject";

struct Ctx {
    svm: LiteSVM,
    admin: Keypair,
    alice: Keypair,
    bob: Keypair,
    collection: Pubkey,
}

fn pda(seeds: &[&[u8]]) -> Pubkey {
    Pubkey::find_program_address(seeds, &nft_staking_core::id()).0
}

impl Ctx {
    fn update_authority(&self) -> Pubkey {
        pda(&[b"update_authority", self.collection.as_ref()])
    }
    fn config(&self) -> Pubkey {
        pda(&[b"config", self.collection.as_ref()])
    }
    fn rewards_mint(&self) -> Pubkey {
        pda(&[b"rewards", self.config().as_ref()])
    }
    fn oracle(&self) -> Pubkey {
        pda(&[b"oracle", self.collection.as_ref()])
    }
    fn vault(&self) -> Pubkey {
        pda(&[b"crank_vault", self.oracle().as_ref()])
    }

    fn set_time(&mut self, ts: i64) {
        let mut clock: Clock = self.svm.get_sysvar();
        clock.unix_timestamp = ts;
        self.svm.set_sysvar(&clock);
    }

    fn send(&mut self, ix: Instruction, signers: &[&Keypair]) -> Result<(), String> {
        let msg = Message::new_with_blockhash(
            &[ix],
            Some(&signers[0].pubkey()),
            &self.svm.latest_blockhash(),
        );
        let tx = VersionedTransaction::try_new(VersionedMessage::Legacy(msg), signers).unwrap();
        let res = self
            .svm
            .send_transaction(tx)
            .map(|_| ())
            .map_err(|e| format!("{:?} {:?}", e.err, e.meta.logs));
        self.svm.expire_blockhash();
        res
    }

    fn mint_nft(&mut self, owner: &Keypair) -> Pubkey {
        let nft = Keypair::new();
        let ix = Instruction {
            program_id: nft_staking_core::id(),
            accounts: acc::Mint {
                user: owner.pubkey(),
                nft: nft.pubkey(),
                collection: self.collection,
                update_authority: self.update_authority(),
                system_program: SYSTEM,
                mpl_core_program: CORE,
            }
            .to_account_metas(None),
            data: ix::MintNft { name: "Staker".into(), uri: "https://example.com/nft.json".into() }.data(),
        };
        self.send(ix, &[owner, &nft]).unwrap();
        nft.pubkey()
    }

    fn stake_ix(&self, user: &Keypair, nft: Pubkey) -> Instruction {
        Instruction {
            program_id: nft_staking_core::id(),
            accounts: acc::Stake {
                user: user.pubkey(),
                update_authority: self.update_authority(),
                config: self.config(),
                nft,
                collection: self.collection,
                mpl_core_program: CORE,
                system_program: SYSTEM,
            }
            .to_account_metas(None),
            data: ix::Stake {}.data(),
        }
    }

    fn reward_metas(&self, user: &Pubkey, nft: Pubkey) -> Vec<anchor_lang::prelude::AccountMeta> {
        acc::Unstake {
            user: *user,
            update_authority: self.update_authority(),
            config: self.config(),
            rewards_mint: self.rewards_mint(),
            user_rewards_ata: get_associated_token_address(user, &self.rewards_mint()),
            nft,
            collection: self.collection,
            mpl_core_program: CORE,
            system_program: SYSTEM,
            token_program: TOKEN,
            associated_token_program: associated_token::ID,
        }
        .to_account_metas(None)
    }

    fn stake(&mut self, user: &Keypair, nft: Pubkey) -> Result<(), String> {
        let ix = self.stake_ix(user, nft);
        self.send(ix, &[user])
    }

    fn unstake(&mut self, user: &Keypair, nft: Pubkey) -> Result<(), String> {
        let ix = Instruction {
            program_id: nft_staking_core::id(),
            accounts: self.reward_metas(&user.pubkey(), nft),
            data: ix::Unstake {}.data(),
        };
        self.send(ix, &[user])
    }

    fn claim(&mut self, user: &Keypair, nft: Pubkey) -> Result<(), String> {
        let ix = Instruction {
            program_id: nft_staking_core::id(),
            accounts: self.reward_metas(&user.pubkey(), nft),
            data: ix::ClaimRewards {}.data(),
        };
        self.send(ix, &[user])
    }

    fn burn(&mut self, user: &Keypair, nft: Pubkey) -> Result<(), String> {
        let ix = Instruction {
            program_id: nft_staking_core::id(),
            accounts: self.reward_metas(&user.pubkey(), nft),
            data: ix::BurnStakedNft {}.data(),
        };
        self.send(ix, &[user])
    }

    fn init_oracle(&mut self, signer: &Keypair, funding: u64) -> Result<(), String> {
        let ix = Instruction {
            program_id: nft_staking_core::id(),
            accounts: acc::InitOracle {
                admin: signer.pubkey(),
                config: self.config(),
                update_authority: self.update_authority(),
                collection: self.collection,
                oracle: self.oracle(),
                vault: self.vault(),
                mpl_core_program: CORE,
                system_program: SYSTEM,
            }
            .to_account_metas(None),
            data: ix::InitOracle {
                open_hour: 9,
                close_hour: 17,
                crank_reward: CRANK_REWARD,
                vault_funding: funding,
            }
            .data(),
        };
        self.send(ix, &[signer])
    }

    fn crank(&mut self, cranker: &Keypair) -> Result<(), String> {
        let ix = Instruction {
            program_id: nft_staking_core::id(),
            accounts: acc::CrankOracle {
                cranker: cranker.pubkey(),
                oracle: self.oracle(),
                vault: self.vault(),
                system_program: SYSTEM,
            }
            .to_account_metas(None),
            data: ix::CrankOracle {}.data(),
        };
        self.send(ix, &[cranker])
    }

    fn transfer(&mut self, owner: &Keypair, to: Pubkey, nft: Pubkey) -> Result<(), String> {
        let ix = Instruction {
            program_id: nft_staking_core::id(),
            accounts: acc::TransferNft {
                owner: owner.pubkey(),
                new_owner: to,
                nft,
                collection: self.collection,
                oracle: self.oracle(),
                mpl_core_program: CORE,
                system_program: SYSTEM,
            }
            .to_account_metas(None),
            data: ix::TransferNft {}.data(),
        };
        self.send(ix, &[owner])
    }

    fn asset(&self, nft: Pubkey) -> Box<Asset> {
        Asset::from_bytes(&self.svm.get_account(&nft).unwrap().data).unwrap()
    }

    fn collection_state(&self) -> Box<Collection> {
        Collection::from_bytes(&self.svm.get_account(&self.collection).unwrap().data).unwrap()
    }

    fn attr(&self, nft: Pubkey, key: &str) -> Option<String> {
        let asset = self.asset(nft);
        let attrs = asset.plugin_list.attributes?;
        attrs.attributes.attribute_list.into_iter().find(|a| a.key == key).map(|a| a.value)
    }

    fn frozen(&self, nft: Pubkey) -> bool {
        self.asset(nft).plugin_list.freeze_delegate.map(|f| f.freeze_delegate.frozen).unwrap_or(false)
    }

    fn total_staked(&self) -> u64 {
        self.collection_state()
            .plugin_list
            .attributes
            .unwrap()
            .attributes
            .attribute_list
            .into_iter()
            .find(|a| a.key == "total_staked")
            .unwrap()
            .value
            .parse()
            .unwrap()
    }

    fn rewards(&self, user: &Pubkey) -> u64 {
        let ata = get_associated_token_address(user, &self.rewards_mint());
        match self.svm.get_account(&ata) {
            Some(_) => get_spl_account::<TokenAccount>(&self.svm, &ata).unwrap().amount,
            None => 0,
        }
    }

    fn oracle_state(&self) -> state::Oracle {
        let data = self.svm.get_account(&self.oracle()).unwrap().data;
        state::Oracle::try_deserialize(&mut data.as_slice()).unwrap()
    }

    // What Core itself sees: OracleValidation read at offset 8
    fn core_transfer_result(&self) -> ExternalValidationResult {
        let data = self.svm.get_account(&self.oracle()).unwrap().data;
        match OracleValidation::deserialize(&mut &data[8..]).unwrap() {
            OracleValidation::V1 { transfer, .. } => transfer,
            OracleValidation::Uninitialized => panic!("oracle not initialized"),
        }
    }
}

fn setup() -> Ctx {
    let mut svm = LiteSVM::new();
    let program = include_bytes!(concat!(
        env!("CARGO_TARGET_TMPDIR"),
        "/../deploy/nft_staking_core.so"
    ));
    svm.add_program(nft_staking_core::id(), program).unwrap();
    svm.add_program(CORE, include_bytes!("fixtures/mpl_core.so")).unwrap();

    let admin = Keypair::new();
    let alice = Keypair::new();
    let bob = Keypair::new();
    for k in [&admin, &alice, &bob] {
        svm.airdrop(&k.pubkey(), 100 * SOL).unwrap();
    }

    let collection = Keypair::new();
    let mut ctx = Ctx { svm, admin, alice, bob, collection: collection.pubkey() };
    ctx.set_time(T0);

    let admin = ctx.admin.insecure_clone();
    let ix = Instruction {
        program_id: nft_staking_core::id(),
        accounts: acc::CreateCollection {
            payer: admin.pubkey(),
            collection: collection.pubkey(),
            update_authority: ctx.update_authority(),
            system_program: SYSTEM,
            mpl_core_program: CORE,
        }
        .to_account_metas(None),
        data: ix::CreateCollection { name: "Stakers".into(), uri: "https://example.com/c.json".into() }.data(),
    };
    ctx.send(ix, &[&admin, &collection]).unwrap();

    let ix = Instruction {
        program_id: nft_staking_core::id(),
        accounts: acc::InitConfig {
            admin: admin.pubkey(),
            collection: collection.pubkey(),
            update_authority: ctx.update_authority(),
            config: ctx.config(),
            rewards_mint: ctx.rewards_mint(),
            system_program: SYSTEM,
            token_program: TOKEN,
        }
        .to_account_metas(None),
        data: ix::InitializeConfig { points_per_stake: POINTS, freeze_period: FREEZE_DAYS, burn_bonus: BURN_BONUS }.data(),
    };
    ctx.send(ix, &[&admin]).unwrap();
    ctx
}

fn expect_err(res: Result<(), String>, needle: &str) {
    let err = res.expect_err("expected the transaction to fail");
    assert!(err.contains(needle), "expected `{needle}` in: {err}");
}

// ---------- Task 1.3: collection stats ----------

#[test]
fn collection_starts_with_total_staked_zero() {
    let ctx = setup();
    assert_eq!(ctx.total_staked(), 0);
    let attrs = ctx.collection_state().plugin_list.attributes.unwrap();
    // only the collection's update authority (our PDA) can change it
    assert_eq!(attrs.base.authority.authority_type, mpl_core::AuthorityType::UpdateAuthority);
    assert_eq!(ctx.collection_state().base.update_authority, ctx.update_authority());
}

#[test]
fn total_staked_tracks_stake_unstake_and_burn() {
    let mut ctx = setup();
    let (alice, bob) = (ctx.alice.insecure_clone(), ctx.bob.insecure_clone());
    let a1 = ctx.mint_nft(&alice);
    let a2 = ctx.mint_nft(&alice);
    let b1 = ctx.mint_nft(&bob);

    ctx.stake(&alice, a1).unwrap();
    ctx.stake(&alice, a2).unwrap();
    ctx.stake(&bob, b1).unwrap();
    assert_eq!(ctx.total_staked(), 3);

    ctx.set_time(T0 + 3 * DAY);
    ctx.unstake(&alice, a1).unwrap();
    assert_eq!(ctx.total_staked(), 2);
    ctx.burn(&bob, b1).unwrap();
    assert_eq!(ctx.total_staked(), 1);
    ctx.stake(&alice, a1).unwrap();
    assert_eq!(ctx.total_staked(), 2);
}

#[test]
fn failed_stake_does_not_change_total() {
    let mut ctx = setup();
    let alice = ctx.alice.insecure_clone();
    let nft = ctx.mint_nft(&alice);
    ctx.stake(&alice, nft).unwrap();
    expect_err(ctx.stake(&alice, nft), "AlreadyStaked");
    assert_eq!(ctx.total_staked(), 1);
}

// ---------- stake ----------

#[test]
fn stake_freezes_and_delegates_burn_to_pda() {
    let mut ctx = setup();
    let alice = ctx.alice.insecure_clone();
    let nft = ctx.mint_nft(&alice);
    ctx.stake(&alice, nft).unwrap();

    let asset = ctx.asset(nft);
    assert!(ctx.frozen(nft));
    let burn = asset.plugin_list.burn_delegate.expect("burn delegate added on stake");
    // UpdateAuthority resolves to the collection's update authority, our PDA
    assert_eq!(burn.base.authority.authority_type, mpl_core::AuthorityType::UpdateAuthority);
    assert_eq!(ctx.attr(nft, "staked").as_deref(), Some("true"));
    assert_eq!(ctx.attr(nft, "staked_at"), Some(T0.to_string()));
    assert_eq!(ctx.attr(nft, "claimed_at"), Some(T0.to_string()));
}

#[test]
fn cannot_stake_someone_elses_nft() {
    let mut ctx = setup();
    let (alice, bob) = (ctx.alice.insecure_clone(), ctx.bob.insecure_clone());
    let nft = ctx.mint_nft(&alice);
    expect_err(ctx.stake(&bob, nft), "InvalidOwner");
}

// ---------- Task 1.1: claim_rewards ----------

#[test]
fn claim_mints_whole_days_and_keeps_nft_frozen() {
    let mut ctx = setup();
    let alice = ctx.alice.insecure_clone();
    let nft = ctx.mint_nft(&alice);
    ctx.stake(&alice, nft).unwrap();

    ctx.set_time(T0 + 2 * DAY + 12 * HOUR);
    ctx.claim(&alice, nft).unwrap();

    assert_eq!(ctx.rewards(&alice.pubkey()), 2 * POINTS as u64);
    assert!(ctx.frozen(nft));
    assert_eq!(ctx.attr(nft, "staked").as_deref(), Some("true"));
    assert_eq!(ctx.attr(nft, "staked_at"), Some(T0.to_string()));
    // the half day is not lost: claimed_at only moves by whole days
    assert_eq!(ctx.attr(nft, "claimed_at"), Some((T0 + 2 * DAY).to_string()));
    assert_eq!(ctx.total_staked(), 1);
}

#[test]
fn claim_twice_counts_the_carried_over_part_day() {
    let mut ctx = setup();
    let alice = ctx.alice.insecure_clone();
    let nft = ctx.mint_nft(&alice);
    ctx.stake(&alice, nft).unwrap();

    ctx.set_time(T0 + 2 * DAY + 12 * HOUR);
    ctx.claim(&alice, nft).unwrap();
    ctx.set_time(T0 + 3 * DAY + 1);
    ctx.claim(&alice, nft).unwrap();
    assert_eq!(ctx.rewards(&alice.pubkey()), 3 * POINTS as u64);
}

#[test]
fn claim_before_a_full_day_fails() {
    let mut ctx = setup();
    let alice = ctx.alice.insecure_clone();
    let nft = ctx.mint_nft(&alice);
    ctx.stake(&alice, nft).unwrap();
    ctx.set_time(T0 + DAY - 1);
    expect_err(ctx.claim(&alice, nft), "NothingToClaim");
}

#[test]
fn claim_needs_owner_and_staked_nft() {
    let mut ctx = setup();
    let (alice, bob) = (ctx.alice.insecure_clone(), ctx.bob.insecure_clone());
    let nft = ctx.mint_nft(&alice);
    ctx.set_time(T0 + 5 * DAY);
    expect_err(ctx.claim(&alice, nft), "NotStaked");
    ctx.stake(&alice, nft).unwrap();
    ctx.set_time(T0 + 7 * DAY);
    expect_err(ctx.claim(&bob, nft), "InvalidOwner");
}

#[test]
fn unstake_after_claim_pays_only_unclaimed_days() {
    let mut ctx = setup();
    let alice = ctx.alice.insecure_clone();
    let nft = ctx.mint_nft(&alice);
    ctx.stake(&alice, nft).unwrap();

    ctx.set_time(T0 + 2 * DAY);
    ctx.claim(&alice, nft).unwrap();
    ctx.set_time(T0 + 5 * DAY);
    ctx.unstake(&alice, nft).unwrap();

    assert_eq!(ctx.rewards(&alice.pubkey()), 5 * POINTS as u64);
    assert!(!ctx.frozen(nft));
    assert_eq!(ctx.attr(nft, "staked").as_deref(), Some("false"));
}

#[test]
fn claim_does_not_reset_the_freeze_period() {
    let mut ctx = setup();
    let alice = ctx.alice.insecure_clone();
    let nft = ctx.mint_nft(&alice);
    ctx.stake(&alice, nft).unwrap();
    ctx.set_time(T0 + DAY);
    ctx.claim(&alice, nft).unwrap();
    expect_err(ctx.unstake(&alice, nft), "FreezePeriodNotElapsed");
    ctx.set_time(T0 + 2 * DAY);
    ctx.unstake(&alice, nft).unwrap();
}

// ---------- Task 1.2: burn_staked_nft ----------

#[test]
fn burn_pays_pending_plus_bonus_and_destroys_nft() {
    let mut ctx = setup();
    let alice = ctx.alice.insecure_clone();
    let nft = ctx.mint_nft(&alice);
    ctx.stake(&alice, nft).unwrap();
    let size_before = ctx.collection_state().base.current_size;

    ctx.set_time(T0 + 3 * DAY);
    ctx.burn(&alice, nft).unwrap();

    assert_eq!(ctx.rewards(&alice.pubkey()), 3 * POINTS as u64 + BURN_BONUS);
    // Core leaves a 1-byte Uninitialized tombstone
    assert_eq!(ctx.svm.get_account(&nft).unwrap().data, vec![Key::Uninitialized as u8]);
    assert_eq!(ctx.collection_state().base.current_size, size_before - 1);
    assert_eq!(ctx.total_staked(), 0);
}

#[test]
fn burn_after_claim_only_adds_unclaimed_days() {
    let mut ctx = setup();
    let alice = ctx.alice.insecure_clone();
    let nft = ctx.mint_nft(&alice);
    ctx.stake(&alice, nft).unwrap();
    ctx.set_time(T0 + 2 * DAY);
    ctx.claim(&alice, nft).unwrap();
    ctx.set_time(T0 + 2 * DAY + 5 * HOUR);
    ctx.burn(&alice, nft).unwrap();
    assert_eq!(ctx.rewards(&alice.pubkey()), 2 * POINTS as u64 + BURN_BONUS);
}

#[test]
fn burn_rejects_unstaked_and_non_owner() {
    let mut ctx = setup();
    let (alice, bob) = (ctx.alice.insecure_clone(), ctx.bob.insecure_clone());
    let nft = ctx.mint_nft(&alice);
    expect_err(ctx.burn(&alice, nft), "NotStaked");
    ctx.stake(&alice, nft).unwrap();
    expect_err(ctx.burn(&bob, nft), "InvalidOwner");

    // after unstaking the NFT is no longer burnable through the program
    ctx.set_time(T0 + 2 * DAY);
    ctx.unstake(&alice, nft).unwrap();
    expect_err(ctx.burn(&alice, nft), "NotStaked");
}

// ---------- unstake / restake ----------

#[test]
fn unstake_before_freeze_period_fails() {
    let mut ctx = setup();
    let alice = ctx.alice.insecure_clone();
    let nft = ctx.mint_nft(&alice);
    ctx.stake(&alice, nft).unwrap();
    ctx.set_time(T0 + DAY);
    expect_err(ctx.unstake(&alice, nft), "FreezePeriodNotElapsed");
}

#[test]
fn restake_reuses_plugins() {
    let mut ctx = setup();
    let alice = ctx.alice.insecure_clone();
    let nft = ctx.mint_nft(&alice);
    ctx.stake(&alice, nft).unwrap();
    ctx.set_time(T0 + 2 * DAY);
    ctx.unstake(&alice, nft).unwrap();
    ctx.set_time(T0 + 3 * DAY);
    ctx.stake(&alice, nft).unwrap();
    assert!(ctx.frozen(nft));
    assert_eq!(ctx.attr(nft, "claimed_at"), Some((T0 + 3 * DAY).to_string()));
    ctx.set_time(T0 + 4 * DAY);
    ctx.claim(&alice, nft).unwrap();
    assert_eq!(ctx.rewards(&alice.pubkey()), 3 * POINTS as u64);
}

// ---------- Task 2: oracle ----------

#[test]
fn oracle_is_attached_to_collection_for_transfer_reject_only() {
    let mut ctx = setup();
    let admin = ctx.admin.insecure_clone();
    ctx.set_time(T0 + 10 * HOUR);
    ctx.init_oracle(&admin, 10 * CRANK_REWARD).unwrap();

    let oracles = ctx.collection_state().external_plugin_adapter_list.oracles;
    assert_eq!(oracles.len(), 1);
    assert_eq!(oracles[0].base_address, ctx.oracle());
    assert_eq!(oracles[0].results_offset, mpl_core::types::ValidationResultsOffset::Anchor);

    // lifecycle checks live in the external plugin registry: Transfer only, reject only
    let data = ctx.svm.get_account(&ctx.collection).unwrap().data;
    let header = ctx.collection_state().plugin_header.unwrap();
    let registry = mpl_core::PluginRegistryV1Safe::from_bytes(&data[header.plugin_registry_offset as usize..]).unwrap();
    let checks = registry.external_registry[0].lifecycle_checks.clone().unwrap();
    assert_eq!(checks.len(), 1);
    assert_eq!(checks[0].0, mpl_core::types::HookableLifecycleEvent::Transfer as u8);
    assert_eq!(checks[0].1.flags, 4);

    // 10:00 UTC is inside 9-17, so the first state is Pass, and Core decodes it at offset 8
    assert_eq!(ctx.core_transfer_result(), ExternalValidationResult::Pass);
    assert_eq!(ctx.svm.get_balance(&ctx.vault()).unwrap(), 10 * CRANK_REWARD);
}

#[test]
fn only_admin_can_init_oracle() {
    let mut ctx = setup();
    let bob = ctx.bob.insecure_clone();
    expect_err(ctx.init_oracle(&bob, 0), "Unauthorized");
}

#[test]
fn transfer_works_in_hours_and_is_rejected_outside() {
    let mut ctx = setup();
    let (admin, alice, bob) = (ctx.admin.insecure_clone(), ctx.alice.insecure_clone(), ctx.bob.insecure_clone());
    let nft = ctx.mint_nft(&alice);
    ctx.set_time(T0 + 12 * HOUR);
    ctx.init_oracle(&admin, 10 * CRANK_REWARD).unwrap();

    ctx.transfer(&alice, bob.pubkey(), nft).unwrap();
    assert_eq!(ctx.asset(nft).base.owner, bob.pubkey());

    ctx.set_time(T0 + 17 * HOUR + 60);
    ctx.crank(&admin).unwrap();
    assert_eq!(ctx.core_transfer_result(), ExternalValidationResult::Rejected);
    expect_err(ctx.transfer(&bob, alice.pubkey(), nft), ORACLE_REJECT);
    assert_eq!(ctx.asset(nft).base.owner, bob.pubkey());

    // next morning
    ctx.set_time(T0 + DAY + 9 * HOUR + 10);
    ctx.crank(&admin).unwrap();
    ctx.transfer(&bob, alice.pubkey(), nft).unwrap();
    assert_eq!(ctx.asset(nft).base.owner, alice.pubkey());
}

#[test]
fn oracle_starts_rejected_when_created_after_hours() {
    let mut ctx = setup();
    let (admin, alice, bob) = (ctx.admin.insecure_clone(), ctx.alice.insecure_clone(), ctx.bob.insecure_clone());
    let nft = ctx.mint_nft(&alice);
    ctx.set_time(T0 + 20 * HOUR);
    ctx.init_oracle(&admin, 0).unwrap();
    assert_eq!(ctx.core_transfer_result(), ExternalValidationResult::Rejected);
    expect_err(ctx.transfer(&alice, bob.pubkey(), nft), ORACLE_REJECT);
}

#[test]
fn staked_nft_cannot_transfer_even_in_hours() {
    let mut ctx = setup();
    let (admin, alice, bob) = (ctx.admin.insecure_clone(), ctx.alice.insecure_clone(), ctx.bob.insecure_clone());
    let nft = ctx.mint_nft(&alice);
    ctx.set_time(T0 + 12 * HOUR);
    ctx.init_oracle(&admin, 0).unwrap();
    ctx.stake(&alice, nft).unwrap();
    expect_err(ctx.transfer(&alice, bob.pubkey(), nft), FREEZE_REJECT);
}

#[test]
fn staking_still_works_outside_transfer_hours() {
    let mut ctx = setup();
    let (admin, alice) = (ctx.admin.insecure_clone(), ctx.alice.insecure_clone());
    let nft = ctx.mint_nft(&alice);
    ctx.set_time(T0 + 22 * HOUR);
    ctx.init_oracle(&admin, 0).unwrap();
    ctx.stake(&alice, nft).unwrap();
    ctx.set_time(T0 + 2 * DAY + 22 * HOUR);
    ctx.claim(&alice, nft).unwrap();
    ctx.unstake(&alice, nft).unwrap();
    let n2 = ctx.mint_nft(&alice);
    ctx.stake(&alice, n2).unwrap();
    ctx.set_time(T0 + 3 * DAY + 22 * HOUR);
    ctx.burn(&alice, n2).unwrap();
}

#[test]
fn crank_at_boundary_pays_once() {
    let mut ctx = setup();
    let (admin, bob) = (ctx.admin.insecure_clone(), ctx.bob.insecure_clone());
    ctx.set_time(T0 + 8 * HOUR);
    ctx.init_oracle(&admin, 10 * CRANK_REWARD).unwrap();
    assert_eq!(ctx.oracle_state().transfer_result(), state::ValidationResult::Rejected);

    ctx.set_time(T0 + 9 * HOUR + 30);
    let before = ctx.svm.get_balance(&bob.pubkey()).unwrap();
    ctx.crank(&bob).unwrap();
    let after = ctx.svm.get_balance(&bob.pubkey()).unwrap();
    assert_eq!(after, before + CRANK_REWARD - 5_000);
    assert_eq!(ctx.core_transfer_result(), ExternalValidationResult::Pass);

    // same state, nothing to flip: just pays the fee
    ctx.set_time(T0 + 9 * HOUR + 60);
    ctx.crank(&bob).unwrap();
    assert_eq!(ctx.svm.get_balance(&bob.pubkey()).unwrap(), after - 5_000);
    assert_eq!(ctx.svm.get_balance(&ctx.vault()).unwrap(), 9 * CRANK_REWARD);
}

#[test]
fn late_crank_flips_state_but_earns_nothing() {
    let mut ctx = setup();
    let (admin, bob) = (ctx.admin.insecure_clone(), ctx.bob.insecure_clone());
    ctx.set_time(T0 + 12 * HOUR);
    ctx.init_oracle(&admin, 10 * CRANK_REWARD).unwrap();

    // 17:05:00 is just outside the 5 minute window
    ctx.set_time(T0 + 17 * HOUR + 300);
    let before = ctx.svm.get_balance(&bob.pubkey()).unwrap();
    ctx.crank(&bob).unwrap();
    assert_eq!(ctx.svm.get_balance(&bob.pubkey()).unwrap(), before - 5_000);
    assert_eq!(ctx.core_transfer_result(), ExternalValidationResult::Rejected);
    assert_eq!(ctx.svm.get_balance(&ctx.vault()).unwrap(), 10 * CRANK_REWARD);
}

#[test]
fn crank_with_empty_vault_still_updates() {
    let mut ctx = setup();
    let (admin, bob) = (ctx.admin.insecure_clone(), ctx.bob.insecure_clone());
    ctx.set_time(T0 + 12 * HOUR);
    ctx.init_oracle(&admin, 0).unwrap();
    ctx.set_time(T0 + 17 * HOUR);
    ctx.crank(&bob).unwrap();
    assert_eq!(ctx.core_transfer_result(), ExternalValidationResult::Rejected);
}

#[test]
fn boundary_window_math() {
    let mut o = state::Oracle {
        validation: state::OracleValidation::Uninitialized,
        collection: Pubkey::default(),
        open_hour: 9,
        close_hour: 17,
        crank_reward: 0,
        bump: 0,
        vault_bump: 0,
    };
    assert!(!o.is_open(T0 + 9 * HOUR - 1));
    assert!(o.is_open(T0 + 9 * HOUR));
    assert!(o.is_open(T0 + 17 * HOUR - 1));
    assert!(!o.is_open(T0 + 17 * HOUR));
    assert!(o.near_boundary(T0 + 9 * HOUR));
    assert!(o.near_boundary(T0 + 17 * HOUR + 299));
    assert!(!o.near_boundary(T0 + 17 * HOUR + 300));
    assert!(!o.near_boundary(T0 + 9 * HOUR - 1));
    o.close_hour = 24;
    assert!(o.near_boundary(T0 + DAY + 10));
    assert!(o.is_open(T0 + 23 * HOUR));
}
