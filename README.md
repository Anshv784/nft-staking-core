# nft staking core

Turbin3 Q4 builders assignment, week 5 (Metaplex). Built on top of Andreia's [Core NFT staking example](https://github.com/AndreiaCanadas/nft-staking-core). Staking state still lives on the asset (Attributes plugin) and the asset is locked with FreezeDelegate. I added everything in `challenge.md`: Task 1 (claim, burn-to-earn, collection stats) and the optional Task 2 (Oracle transfer hours).

Moved to Anchor 1.1.2 and mpl-core 0.12.1. Tests are in Rust with LiteSVM, and they run against the real Metaplex Core program dumped from mainnet (`tests/fixtures/mpl_core.so`), so every plugin call goes through actual Core code.

```
anchor build
cargo test
```

![26 tests passing](tests.png)

## what's on each NFT

Attributes plugin (authority = collection update authority, our PDA):

- `staked`: `"true"` / `"false"`
- `staked_at`: when it was staked. The freeze period counts from here.
- `claimed_at`: rewards are earned from here. This is new. Claims move it forward, and they never touch `staked_at`, so claiming can't shorten the freeze period.

Plus two owner-managed plugins, both added at stake time with the authority set to `UpdateAuthority` (our PDA):

- `FreezeDelegate`: frozen while staked
- `BurnDelegate`: lets the program burn the NFT for `burn_staked_nft`

## task 1

**claim_rewards**
Pays `full days since claimed_at * points_per_stake` to the user's ATA and leaves the NFT staked and frozen. `claimed_at` only moves forward by whole days, so if you claim at 2.5 days you get 2 days now and the half day keeps counting. Fails with `NothingToClaim` before one full day.

**burn_staked_nft**
For a staked NFT only, called by the owner. Mints the unclaimed days plus `config.burn_bonus` in one go, then burns the NFT. The burn is signed by our PDA as the BurnDelegate. A frozen asset can't be burned (FreezeDelegate rejects it), so it thaws and burns in the same instruction. Core leaves a 1-byte tombstone and the collection's `current_size` goes down by one.

**total_staked on the collection**
`create_collection` now creates the collection with an Attributes plugin `total_staked = "0"`, owned by the update-authority PDA. `stake` adds 1. `unstake` and `burn_staked_nft` subtract 1. If anything else in the instruction fails, the whole tx reverts, so the counter can't drift.

`unstake` now pays only the days not claimed yet, and resets `claimed_at` too. `initialize_config` takes a third argument `burn_bonus` and stores the `admin`.

## task 2: transfers only 9:00-17:00 UTC

**Oracle account**, a PDA with seeds `["oracle", collection]`. Its first field is the validation state, laid out exactly like `mpl_core::types::OracleValidation`, so Core reads it at offset 8 (`ValidationResultsOffset::Anchor`, right after the Anchor discriminator). A test decodes the bytes with the real mpl-core type to check this. It also stores the open/close hours, the crank reward and the bumps.

**init_oracle(open_hour, close_hour, crank_reward, vault_funding)** (admin only)
Creates the oracle, sets the transfer state from the current clock, and funds the crank vault (`["crank_vault", oracle]`). Then it adds the Oracle adapter to the collection with `AddCollectionExternalPluginAdapterV1`: `Transfer` is the only lifecycle check, and the only capability is reject (flags = 4). Because it's on the collection, it covers every NFT in it.

**crank_oracle** (anyone)
Reads the clock. Inside the hours it sets Transfer to `Pass`, outside it sets `Rejected`. It uses Pass and not Approved because the plugin can only reject. The caller gets `crank_reward` lamports from the vault only if:

1. the call actually changes the state, and
2. it lands within 5 minutes after 9:00 or 17:00.

So you can't farm it. A second call at the same boundary changes nothing and pays nothing. A late call still fixes the state but earns nothing. An empty vault still lets the state update. The vault is never left below rent-exempt.

**transfer_nft**
The owner signs. It calls Core `TransferV1` with the oracle PDA added as a remaining account, so Core can read it. Off hours it fails inside Core's lifecycle check (`lifecycle.rs: Reject`). A staked NFT also can't move during open hours, because FreezeDelegate rejects it first.

Staking, claiming, unstaking and burning all still work off hours, because the oracle only checks Transfer.

## PDAs

| account | seeds |
|---|---|
| update authority | `["update_authority", collection]` |
| config | `["config", collection]` |
| rewards mint | `["rewards", config]` |
| oracle | `["oracle", collection]` |
| crank vault | `["crank_vault", oracle]` |

## tests

26 tests in `programs/nft-staking-core/tests/staking.rs`. The clock is moved with `set_sysvar` to fake days passing and hours of the day.

- collection starts at `total_staked = 0`. The count follows stakes, unstakes, burns and re-stakes across two users, and a failed stake doesn't change it
- stake freezes the NFT and adds the BurnDelegate. You can't stake someone else's NFT
- claim at 2.5 days pays 2 days and the NFT stays frozen. A second claim counts the leftover half day. Claiming before 1 day fails. Claiming needs the owner and a staked NFT
- a claim doesn't reset the freeze period. Unstake after a claim pays only the unclaimed days
- burn pays the pending days plus the bonus, the asset is gone and `current_size` drops. Burning after a claim pays only the unclaimed days. Burn is rejected for unstaked NFTs and non-owners
- the oracle sits on the collection with Transfer + reject only. Its starting state is correct both in hours and after hours. Only the admin can init it
- transfer works at 12:00, is rejected by the oracle after the 17:00 crank, and works again after the 9:00 crank the next day
- a staked NFT can't be transferred even in hours. Staking, claiming, unstaking and burning work off hours
- a crank at the boundary pays exactly once. A crank 5 minutes late flips the state with no pay. A crank with an empty vault still updates the state
- unit checks for the hour and boundary window math
